//! Daily page owns presentation; account-bound archives and playback stay in services.
mod view;
use crate::{
    account::AccountView,
    client::Client,
    latest_request::LatestRequest,
    navigation::Navigate,
    paged_list::PagedList,
    selection::{Selection, TrackRef},
};
use gpui_kit::*;
use std::sync::Arc;
use sumi_app::application::ncm::daily::{DailyRecommendations, DailyRequest};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DailyIdentity {
    user_id: Option<u64>,
    revision: u64,
}

#[derive(Clone, Debug)]
struct DailySnapshot {
    identity: DailyIdentity,
    data: Arc<DailyRecommendations>,
}

impl DailySnapshot {
    fn is_current_data(&self, identity: DailyIdentity, data: &Arc<DailyRecommendations>) -> bool {
        self.identity == identity && Arc::ptr_eq(&self.data, data)
    }

    fn is_current(&self, view: &DailyView) -> bool {
        view.data
            .as_ref()
            .is_some_and(|data| self.is_current_data(view.identity, data))
    }
}

pub struct DailyView {
    client: Arc<Client>,
    account: Entity<AccountView>,
    identity: DailyIdentity,
    active: bool,
    data: Option<Arc<DailyRecommendations>>,
    error: Option<crate::i18n::Message>,
    loading: bool,
    lane: LatestRequest<DailyRequest>,
    request: Option<Task<()>>,
    action: Option<Task<()>>,
    selection: Selection<sumi_app::TrackId>,
    scroll: PagedList,
    picker: Entity<crate::playlist_picker::PlaylistPicker>,
    _account: Subscription,
    _updates: Task<()>,
    _downloads: Subscription,
}
impl EventEmitter<Navigate> for DailyView {}
probe_content!(DailyView, |view| (
    view.loading,
    view.error.is_some(),
    view.data
        .as_ref()
        .is_some_and(|data| !data.tracks.is_empty()),
));
impl DailyView {
    pub fn new(
        client: Arc<Client>,
        account: Entity<AccountView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&account, |this, _, _: &crate::account::Changed, cx| {
            this.sync_account(cx);
        });
        let updates = client
            .updates
            .subscribe(crate::updates::COVERS | crate::updates::TRACK | crate::updates::LIKES);
        let task = crate::updates::observe(updates, cx, |this, cx| {
            if this.active {
                cx.notify();
            }
        });
        let picker =
            cx.new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx));
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            client,
            account,
            identity: DailyIdentity {
                user_id: None,
                revision: 0,
            },
            active: false,
            data: None,
            error: None,
            loading: false,
            lane: Default::default(),
            request: None,
            action: None,
            selection: Default::default(),
            scroll: Default::default(),
            picker,
            _account: subscription,
            _updates: task,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.sync_account(cx);
        if active {
            if !self.loading {
                self.load(None, false, cx);
            }
        } else {
            self.lane.invalidate();
            self.loading = false;
            self.data = None;
            self.selection.exit();
        }
    }
    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let account = self.account.read(cx);
        let identity = DailyIdentity {
            user_id: account.active_user_id(),
            revision: account.revision(),
        };
        if identity != self.identity {
            self.identity = identity;
            self.lane.invalidate();
            self.data = None;
            self.error = None;
            self.loading = false;
            self.selection.exit();
            if self.active {
                self.load(None, false, cx);
            }
            cx.notify();
        }
    }
    fn load(&mut self, day: Option<String>, refresh: bool, cx: &mut Context<Self>) {
        let Some(user_id) = self.identity.user_id else {
            return;
        };
        self.lane.replace(DailyRequest {
            user_id,
            account_revision: self.identity.revision,
            day,
            refresh,
        });
        self.loading = true;
        self.error = None;
        self.selection.exit();
        self.pump(cx);
        cx.notify();
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let Some((generation, request)) = self.lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { app.ncm().daily_recommendations(request)?.result().await });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                this.sync_account(cx);
                if this.lane.finish(generation) {
                    this.loading = false;
                    match result {
                        Ok(data) => {
                            this.data = Some(Arc::new(data));
                            this.error = None;
                            this.scroll.reset();
                        }
                        Err(error) => this.error = Some(crate::i18n::error(&error)),
                    }
                    cx.notify();
                }
                this.pump(cx);
            });
        }));
    }
    fn ids(&self, selected: bool) -> Vec<TrackRef> {
        self.data
            .iter()
            .flat_map(|d| &d.tracks)
            .filter_map(|entry| entry.id.track())
            .filter(|id| !selected || self.selection.contains(*id))
            .map(TrackRef::Online)
            .collect()
    }
    fn snapshot(&self) -> Option<DailySnapshot> {
        Some(DailySnapshot {
            identity: self.identity,
            data: self.data.as_ref()?.clone(),
        })
    }
    fn play(
        &mut self,
        action: sumi_app::application::ncm::queue::QueueAction,
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        if self.action.is_some() {
            return;
        }
        let tracks: Vec<_> = self
            .data
            .iter()
            .flat_map(|d| &d.tracks)
            .filter(|e| !selected || e.id.track().is_some_and(|id| self.selection.contains(id)))
            .cloned()
            .collect();
        self.submit(tracks, action, cx);
    }
    fn submit(
        &mut self,
        tracks: Vec<sumi_app::application::ncm::browse::Entry>,
        action: sumi_app::application::ncm::queue::QueueAction,
        cx: &mut Context<Self>,
    ) {
        if self.action.is_some() {
            return;
        }
        let Some(snapshot) = self.snapshot() else {
            return;
        };
        let Some(user) = snapshot.identity.user_id else {
            return;
        };
        if tracks.is_empty() {
            return;
        }
        let client = self.client.clone();
        let revision = snapshot.identity.revision;
        self.action = crate::online_playback::queue_task(
            client,
            tracks,
            Some((Some(user), revision)),
            action,
            cx,
            move |this, result, cx| {
                this.action = None;
                if snapshot.is_current(this) {
                    match result {
                        Ok(Some(())) => this.selection.exit(),
                        Ok(None) => {}
                        Err(e) => crate::feedback::show(crate::i18n::error(&e), true, cx),
                    }
                }
                cx.notify();
            },
        );
    }
    fn batch_action(
        &mut self,
        action: crate::batch_toolbar::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::batch_toolbar::Action;
        use sumi_app::application::ncm::queue::QueueAction;
        match action {
            Action::SelectAll | Action::Invert => {
                let keys = self
                    .data
                    .iter()
                    .flat_map(|d| &d.tracks)
                    .filter_map(|e| e.id.track());
                if action == Action::SelectAll {
                    self.selection.toggle_all(keys);
                } else {
                    self.selection.invert(keys);
                }
            }
            Action::EnqueueNext => self.play(QueueAction::BatchNext, true, cx),
            Action::AddToPlaylist => {
                let ids = self.ids(true);
                self.picker.update(cx, |picker, cx| {
                    picker.open(ids, self.identity.user_id, window, cx)
                });
            }
            Action::Exit => self.selection.exit(),
            Action::Download => {
                let tracks = self
                    .data
                    .iter()
                    .flat_map(|d| &d.tracks)
                    .filter(|entry| {
                        entry
                            .id
                            .track()
                            .is_some_and(|id| self.selection.contains(id))
                    })
                    .filter_map(crate::downloads::track)
                    .collect();
                crate::downloads::enqueue(tracks, None, cx);
            }
            Action::Delete | Action::RemoveLibrary | Action::RemovePlaylist | Action::EditTags => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{DailyIdentity, DailySnapshot};
    use sumi_app::application::ncm::daily::DailyRecommendations;

    #[test]
    fn daily_snapshot_requires_the_same_account_revision_and_day() {
        let identity = DailyIdentity {
            user_id: Some(42),
            revision: 7,
        };
        let data = Arc::new(DailyRecommendations {
            today: "2026-11-24".into(),
            day: "2026-11-24".into(),
            days: Vec::new(),
            tracks: Vec::new(),
        });
        let snapshot = DailySnapshot {
            identity,
            data: data.clone(),
        };

        assert!(snapshot.is_current_data(identity, &data));
        assert!(!snapshot.is_current_data(
            DailyIdentity {
                revision: 8,
                ..identity
            },
            &data
        ));
        assert!(!snapshot.is_current_data(
            DailyIdentity {
                user_id: Some(43),
                ..identity
            },
            &data
        ));
        let refreshed_data = Arc::new(DailyRecommendations {
            today: "2026-11-24".into(),
            day: "2026-11-24".into(),
            days: Vec::new(),
            tracks: Vec::new(),
        });
        assert!(!snapshot.is_current_data(identity, &refreshed_data));
    }
}

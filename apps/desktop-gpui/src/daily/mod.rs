//! Daily page owns presentation; account-bound archives and playback stay in services.
mod view;
use crate::{
    account::AccountView,
    latest_request::LatestRequest,
    navigation::Navigate,
    paged_list::PagedList,
    selection::{Selection, TrackRef},
    service_adapter::Client,
};
use gpui_kit::*;
use std::sync::Arc;
use sumi_application::application::ncm::daily::{DailyRecommendations, DailyRequest};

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

struct PlaybackAction {
    _task: Task<()>,
    play_all: bool,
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
    action: Option<PlaybackAction>,
    selection: Selection<sumi_application::TrackId>,
    scroll: PagedList,
    heading: Entity<view::Heading>,
    current_row: Option<usize>,
    likes_revision: u64,
    picker: Option<Entity<crate::playlist_picker::PlaylistPicker>>,
    _account: Subscription,
    _updates: Task<()>,
    _covers: Task<()>,
    _downloads: Subscription,
}
impl EventEmitter<Navigate> for DailyView {}

impl DailyView {
    fn add_to_playlist(
        &mut self,
        ids: Vec<crate::selection::TrackRef>,
        user: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = self.picker.get_or_insert_with(|| {
            cx.new(|cx| {
                crate::playlist_picker::PlaylistPicker::new(self.client.clone(), window, cx)
            })
        });
        picker.update(cx, |picker, cx| picker.open(ids, user, window, cx));
        cx.notify();
    }

    pub fn new(client: Arc<Client>, account: Entity<AccountView>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&account, |this, _, _: &crate::account::Changed, cx| {
            this.sync_account(cx);
        });
        let updates = client
            .updates
            .subscribe(crate::updates::TRACK | crate::updates::LIKES);
        let task = crate::updates::observe(updates, cx, |this, cx| {
            let likes_revision = this.client.online_likes.snapshot().revision;
            let likes_changed = this.likes_revision != likes_revision;
            this.likes_revision = likes_revision;
            if this.active && (this.sync_current_row() || likes_changed && this.has_tracks()) {
                cx.notify();
            }
        });
        let covers = client.updates.subscribe(crate::updates::COVERS);
        let covers = crate::updates::observe(covers, cx, |this, cx| {
            if this.active && this.has_tracks() {
                cx.notify();
            }
        });
        let owner = cx.entity().downgrade();
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |this, _, cx| {
                if this.active && this.has_tracks() {
                    cx.notify();
                }
            }),
            likes_revision: client.online_likes.snapshot().revision,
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
            heading: cx.new(|_| view::Heading::new(owner)),
            current_row: None,
            picker: None,
            _account: subscription,
            _updates: task,
            _covers: covers,
        }
    }

    fn has_tracks(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|data| !data.tracks.is_empty())
    }

    fn sync_current_row(&mut self) -> bool {
        let next = self.data.as_ref().and_then(|data| {
            let current = self.client.state.snapshot().playback.track_id?;
            data.tracks.iter().position(|track| track.id == current)
        });
        std::mem::replace(&mut self.current_row, next) != next
    }

    fn notify_heading(&self, cx: &mut Context<Self>) {
        self.heading.update(cx, |_, cx| cx.notify());
        cx.notify();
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
            self.current_row = None;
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
            self.current_row = None;
            self.error = None;
            self.loading = false;
            self.selection.exit();
            if self.active {
                self.load(None, false, cx);
            }
            self.notify_heading(cx);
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
        self.notify_heading(cx);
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
                            this.sync_current_row();
                            this.error = None;
                            this.scroll.reset();
                        }
                        Err(error) => this.error = Some(crate::i18n::error(&error)),
                    }
                    this.notify_heading(cx);
                }
                this.pump(cx);
            });
        }));
    }
    fn ids(&self, selected: bool) -> Vec<TrackRef> {
        self.data
            .iter()
            .flat_map(|d| &d.tracks)
            .map(|entry| entry.id)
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
        action: sumi_application::application::queue::QueueAction,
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
            .filter(|track| !selected || self.selection.contains(track.id))
            .cloned()
            .collect();
        self.submit(tracks, action, false, cx);
    }

    fn play_all(&mut self, cx: &mut Context<Self>) {
        if let Some(data) = &self.data {
            self.submit(
                data.tracks.clone(),
                crate::online_playback::QueueAction::Play(0),
                true,
                cx,
            );
        }
    }
    fn play_row(
        &mut self,
        row: usize,
        id: sumi_application::TrackId,
        scope: crate::preferences::PlayScope,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = &self.data else { return };
        if data.tracks.get(row).is_none_or(|track| track.id != id) {
            return;
        }
        let tracks = scope.select(row, data.tracks.len(), |index| data.tracks[index].clone());
        self.submit(tracks, scope.action(row), false, cx);
    }

    fn submit(
        &mut self,
        tracks: Vec<sumi_application::application::catalog::CatalogTrack>,
        action: sumi_application::application::queue::QueueAction,
        play_all: bool,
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
        let selection_epoch = self.selection.active.then_some(self.selection.epoch);
        let task = crate::online_playback::queue_task(
            client,
            tracks,
            Some((Some(user), revision)),
            action,
            cx,
            move |this, result, cx| {
                this.action = None;
                if snapshot.is_current(this) {
                    match result {
                        Ok(Some(())) => {
                            if let Some(epoch) = selection_epoch {
                                this.selection.complete(epoch);
                            }
                        }
                        Ok(None) => {}
                        Err(e) => crate::feedback::show(crate::i18n::error(&e), true, cx),
                    }
                }
                if this.active {
                    if play_all {
                        this.notify_heading(cx);
                    } else if selection_epoch.is_some() || this.selection.active {
                        cx.notify();
                    }
                }
            },
        );
        self.action = task.map(|task| PlaybackAction {
            _task: task,
            play_all,
        });
        if play_all {
            self.notify_heading(cx);
        } else if self.selection.active {
            cx.notify();
        }
    }
    fn batch_action(
        &mut self,
        action: crate::batch_toolbar::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::batch_toolbar::Action;
        use sumi_application::application::queue::QueueAction;
        match action {
            Action::SelectAll | Action::Invert => {
                let keys = self
                    .data
                    .iter()
                    .flat_map(|d| &d.tracks)
                    .map(|track| track.id);
                if action == Action::SelectAll {
                    self.selection.toggle_all(keys);
                } else {
                    self.selection.invert(keys);
                }
            }
            Action::EnqueueNext => self.play(QueueAction::BatchNext, true, cx),
            Action::AddToPlaylist => {
                let ids = self.ids(true);
                self.add_to_playlist(ids, self.identity.user_id, window, cx);
            }
            Action::Exit => self.selection.exit(),
            Action::Download => {
                let tracks = self
                    .data
                    .iter()
                    .flat_map(|d| &d.tracks)
                    .filter(|track| self.selection.contains(track.id))
                    .map(crate::downloads::track)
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
    use sumi_application::application::ncm::daily::DailyRecommendations;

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

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

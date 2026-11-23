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
use lyne_app::application::ncm::daily::{DailyRecommendations, DailyRequest};
use std::sync::Arc;

pub struct DailyView {
    client: Arc<Client>,
    account: Entity<AccountView>,
    identity: (Option<u64>, u64),
    active: bool,
    data: Option<DailyRecommendations>,
    error: Option<crate::i18n::Message>,
    loading: bool,
    lane: LatestRequest<DailyRequest>,
    request: Option<Task<()>>,
    action: Option<Task<()>>,
    selection: Selection<lyne_app::TrackId>,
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
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if this.active {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let picker =
            cx.new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx));
        Self {
            _downloads: cx.observe(&crate::downloads::owner(cx), |_, _, cx| cx.notify()),
            client,
            account,
            identity: (None, 0),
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
        let identity = (account.active_user_id(), account.revision());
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
        let Some(user_id) = self.identity.0 else {
            return;
        };
        self.lane.replace(DailyRequest {
            user_id,
            account_revision: self.identity.1,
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
                            this.data = Some(data);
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
    fn play(
        &mut self,
        action: lyne_app::application::ncm::queue::QueueAction,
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
        tracks: Vec<lyne_app::application::ncm::browse::Entry>,
        action: lyne_app::application::ncm::queue::QueueAction,
        cx: &mut Context<Self>,
    ) {
        if self.action.is_some() {
            return;
        }
        let Some(user) = self.identity.0 else {
            return;
        };
        self.client.begin_online_preparation();
        if tracks.is_empty() {
            return;
        }
        let app = self.client.services.clone();
        let revision = self.identity.1;
        let day = self.data.as_ref().map(|d| d.day.clone());
        let work = cx.background_executor().spawn(async move {
            app.ncm()
                .queue_tracks(Some(user), revision, tracks, action)?
                .result()
                .await
        });
        self.action = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.action = None;
                if this.identity == (Some(user), revision)
                    && this.data.as_ref().map(|d| &d.day) == day.as_ref()
                {
                    match result {
                        Ok(()) => this.selection.exit(),
                        Err(e) => crate::feedback::show(crate::i18n::error(&e), true, cx),
                    }
                }
                cx.notify();
            });
        }));
    }
    fn batch_action(
        &mut self,
        action: crate::batch_toolbar::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::batch_toolbar::Action;
        use lyne_app::application::ncm::queue::QueueAction;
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
                    picker.open(ids, self.identity.0, window, cx)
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

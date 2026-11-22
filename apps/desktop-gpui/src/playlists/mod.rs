pub mod data;
pub mod editor;
pub mod layout;
mod view;
use crate::{
    account::AccountView, client::Client, latest_request::LatestRequest, navigation::Navigate,
};
use gpui_kit::*;
use std::sync::Arc;

pub struct PlaylistSidebar {
    client: Arc<Client>,
    account: Entity<AccountView>,
    creator: Entity<crate::playlist_picker::PlaylistPicker>,
    online: bool,
    user: Option<u64>,
    groups: data::Groups,
    layout: layout::Layout,
    lane: LatestRequest<Option<u64>>,
    task: Option<Task<()>>,
    error: Option<crate::i18n::Message>,
    /// Set while a rendered row is still waiting for its thumbnail, so cover
    /// completions for other pages do not rebuild the sidebar.
    awaiting_cover: std::cell::Cell<bool>,
    cover_releases: u64,
    _subscriptions: Vec<Subscription>,
    _updates: Task<()>,
    _covers: Task<()>,
}
impl EventEmitter<Navigate> for PlaylistSidebar {}
impl PlaylistSidebar {
    pub fn new(
        client: Arc<Client>,
        account: Entity<AccountView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let online = cx
            .global::<crate::preferences::Preferences>()
            .online_playlists;
        let user = account.read(cx).active_user_id();
        let creator =
            cx.new(|cx| crate::playlist_picker::PlaylistPicker::new(client.clone(), window, cx));
        let subscriptions = vec![
            cx.subscribe(
                &account,
                |this, account, _: &crate::account::Changed, cx| {
                    let user = account.read(cx).active_user_id();
                    if user != this.user {
                        this.user = user;
                        if this.online {
                            this.groups = data::Groups::default();
                            this.refresh(cx);
                        }
                    }
                },
            ),
            cx.subscribe(&creator, |this, _, event: &Navigate, cx| {
                this.online = matches!(event.0, crate::navigation::Route::Online(_));
                crate::preferences::change(cx, |p| p.online_playlists = this.online);
                this.refresh(cx);
                cx.emit(Navigate(event.0.clone()));
            }),
        ];
        let updates = client.updates.subscribe(crate::updates::PLAYLISTS);
        let updates_task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let covers = client.updates.subscribe(crate::updates::COVERS);
        let cover_task = cx.spawn(async move |this, cx| {
            while covers.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if cx
                            .global::<crate::preferences::Preferences>()
                            .sidebar_playlist_cover
                            && this.cover_refresh_due()
                        {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            client,
            account,
            creator,
            online,
            user,
            groups: data::Groups::default(),
            awaiting_cover: std::cell::Cell::new(false),
            cover_releases: 0,
            layout: layout::Layout::default(),
            lane: LatestRequest::default(),
            task: None,
            error: None,
            _subscriptions: subscriptions,
            _updates: updates_task,
            _covers: cover_task,
        }
    }
    /// A cover update matters here only when a row is still waiting for its
    /// thumbnail, or when thumbnails already painted may have been retired.
    fn cover_refresh_due(&mut self) -> bool {
        let (releases, pending) = self.client.covers.retirement();
        let retired = pending || releases != self.cover_releases;
        self.cover_releases = releases;
        self.awaiting_cover.replace(false) || retired
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.layout.invalidate();
        self.lane.invalidate();
        self.error = None;
        if self.online && self.user.is_none() {
            self.groups = data::Groups::default();
        } else {
            self.lane.replace(self.user.filter(|_| self.online));
            self.pump(cx);
        }
        cx.notify();
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, user)) = self.lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            data::list(&app, user)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.lane.finish(generation) {
                    match result {
                        Ok(groups) => this.groups = groups,
                        Err(error) => this.error = Some(error),
                    }
                    this.layout.invalidate();
                    cx.notify();
                }
                this.pump(cx);
            });
        }));
    }
    fn source(&mut self, online: bool, cx: &mut Context<Self>) {
        if self.online == online {
            return;
        }
        self.online = online;
        self.groups = data::Groups::default();
        crate::preferences::change(cx, |p| p.online_playlists = online);
        self.refresh(cx);
    }
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.account.read(cx).active_user_id();
        let online = self.online;
        self.creator
            .update(cx, |view, cx| view.create(online, user, window, cx));
    }
}
impl Render for PlaylistSidebar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().absolute().child(self.creator.clone())
    }
}

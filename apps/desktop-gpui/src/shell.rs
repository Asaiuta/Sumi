use crate::{
    assets::icon,
    client::Client,
    collections::CollectionsView,
    controls::{standard, tint},
    library::LibraryView,
    navigation::{History, Navigate, Route},
    theme::*,
};
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::sync::Arc;
mod header;
pub(crate) mod recognition;
mod sidebar;
pub use header::WindowHeader;
use sidebar::Sidebar;

pub struct Shell {
    client: Arc<Client>,
    home: Entity<crate::home::HomeView>,
    statistics: Entity<crate::statistics::StatisticsView>,
    recent: Entity<crate::recent::RecentView>,
    liked: Entity<crate::liked::LikedView>,
    daily: Entity<crate::daily::DailyView>,
    favorites: Entity<crate::favorites::FavoritesView>,
    cloud: Entity<crate::cloud::CloudView>,
    downloads: Entity<crate::downloads::DownloadsView>,
    media_sources: Entity<crate::media_sources::MediaSourcesView>,
    online: Entity<crate::online::OnlineView>,
    search: Entity<crate::search::SearchView>,
    recognition: Entity<recognition::RecognitionDialog>,
    settings: Entity<crate::settings::SettingsView>,
    account: Entity<crate::account::AccountView>,
    library: Entity<LibraryView>,
    collections: Entity<CollectionsView>,
    playlists: Entity<crate::playlists::PlaylistSidebar>,
    history: History,
    displayed_route: Route,
    leaving_route: bool,
    sidebar: Entity<Sidebar>,
    _navigation: Vec<Subscription>,
    _preferences: Subscription,
}

impl Shell {
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_state(
        &self,
        route: Option<crate::native_probe::ProbeRoute>,
        cx: &App,
    ) -> serde_json::Value {
        let account = self.account.read(cx);
        let (login, menu) = account.probe_surfaces();
        use crate::native_probe::content_state;
        let content = match &self.displayed_route {
            Route::Daily => Some(content_state(self.daily.read(cx))),
            Route::Favorites => Some(content_state(self.favorites.read(cx))),
            Route::Downloads => Some(content_state(self.downloads.read(cx))),
            Route::Recent => Some(content_state(self.recent.read(cx))),
            Route::Artists | Route::Albums => Some(content_state(self.collections.read(cx))),
            Route::Library
            | Route::Folders
            | Route::Artist(_)
            | Route::ArtistAlbums(_)
            | Route::Album(_)
            | Route::Playlist(_) => Some(content_state(self.library.read(cx))),
            Route::Search(..) => Some(content_state(self.search.read(cx))),
            Route::Online(_) => Some(content_state(self.online.read(cx))),
            Route::Liked => Some(content_state(self.liked.read(cx))),
            Route::Cloud => Some(content_state(self.cloud.read(cx))),
            _ => None,
        };
        serde_json::json!({
            "route": format!("{:?}", self.displayed_route),
            "route_matches": route.is_none_or(|route| self.displayed_route == Route::from(route))
                && !self.leaving_route,
            "account_id": account.active_user_id(),
            "login_dialog": login,
            "account_menu": menu,
            "cloud_upload_dialog": self.cloud.read(cx).probe_upload_open(),
            "liked_online": self.liked.read(cx).probe_online(),
            "content": content,
            "settings_open": self.settings.read(cx).probe_category().is_some(),
        })
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_views(
        &self,
    ) -> (
        Entity<crate::account::AccountView>,
        Entity<crate::cloud::CloudView>,
        Entity<crate::liked::LikedView>,
    ) {
        (self.account.clone(), self.cloud.clone(), self.liked.clone())
    }

    pub fn open_search(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |search, cx| search.open(window, cx));
    }
    pub fn open_recognition(&self, window: &mut Window, cx: &mut App) {
        self.recognition
            .update(cx, |dialog, cx| dialog.open(window, cx));
    }
    pub(crate) fn recognition_dialog(&self) -> Entity<recognition::RecognitionDialog> {
        self.recognition.clone()
    }
    pub fn open_external_lyrics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, cx| settings.open_category(4, window, cx));
        cx.notify();
    }
    pub fn new(
        client: Arc<Client>,
        settings: Entity<crate::settings::SettingsView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::downloads::init(client.clone(), cx);
        let home = cx.new(|cx| crate::home::HomeView::new(client.clone(), cx));
        let statistics = cx.new(|cx| crate::statistics::StatisticsView::new(client.clone(), cx));
        let library = cx.new(|cx| LibraryView::new(client.clone(), window, cx));
        let collections = cx.new(|cx| CollectionsView::new(client.clone(), cx));
        let search = cx.new(|cx| crate::search::SearchView::new(client.clone(), window, cx));
        let recognition = cx.new(|cx| recognition::RecognitionDialog::new(client.clone(), cx));
        let recent = cx.new(|cx| crate::recent::RecentView::new(client.clone(), window, cx));
        let account = cx.new(|cx| crate::account::AccountView::new(client.clone(), window, cx));
        crate::recommendations::init(client.clone(), account.clone(), cx);
        let downloads =
            cx.new(|cx| crate::downloads::DownloadsView::new(client.clone(), window, cx));
        let playlists = cx.new(|cx| {
            crate::playlists::PlaylistSidebar::new(client.clone(), account.clone(), window, cx)
        });
        let liked =
            cx.new(|cx| crate::liked::LikedView::new(client.clone(), account.clone(), window, cx));
        let daily =
            cx.new(|cx| crate::daily::DailyView::new(client.clone(), account.clone(), window, cx));
        let favorites =
            cx.new(|cx| crate::favorites::FavoritesView::new(client.clone(), account.clone(), cx));
        let cloud =
            cx.new(|cx| crate::cloud::CloudView::new(client.clone(), account.clone(), window, cx));
        let online = cx.new(|cx| crate::online::OnlineView::new(client.clone(), window, cx));
        let sources = settings.read(cx).sources.clone();
        let media_sources = cx.new(|cx| crate::media_sources::MediaSourcesView::new(sources, cx));
        let sidebar = cx.new(|cx| Sidebar::new(playlists.clone(), window, cx));
        let navigation = vec![
            cx.subscribe_in(&daily, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
            cx.subscribe_in(&sidebar, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
            cx.subscribe_in(
                &media_sources,
                window,
                |this, _, _: &crate::media_sources::view::OpenSettings, window, cx| {
                    this.settings
                        .update(cx, |settings, cx| settings.open_category(8, window, cx));
                },
            ),
            cx.subscribe_in(
                &playlists,
                window,
                |this, _, event: &Navigate, window, cx| this.navigate(event.0.clone(), window, cx),
            ),
            cx.subscribe_in(&cloud, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
            cx.subscribe_in(
                &favorites,
                window,
                |this, _, event: &Navigate, window, cx| this.navigate(event.0.clone(), window, cx),
            ),
            cx.subscribe_in(&liked, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
            cx.subscribe_in(
                &statistics,
                window,
                |this, _, event: &Navigate, window, cx| this.navigate(event.0.clone(), window, cx),
            ),
            cx.subscribe(&account, |_, _, _: &crate::account::Changed, cx| {
                cx.notify();
            }),
            cx.subscribe_in(
                &account,
                window,
                |this, _, event: &crate::account::OpenCollection, window, cx| {
                    this.favorites
                        .update(cx, |view, cx| view.select(event.0, cx));
                    this.navigate(Route::Favorites, window, cx);
                },
            ),
            cx.subscribe_in(&home, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
            cx.subscribe_in(&online, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
            cx.subscribe_in(&search, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
            cx.subscribe_in(
                &recognition,
                window,
                |this, _, event: &Navigate, window, cx| this.navigate(event.0.clone(), window, cx),
            ),
            cx.subscribe_in(
                &collections,
                window,
                |this, _, event: &Navigate, window, cx| this.navigate(event.0.clone(), window, cx),
            ),
            cx.subscribe_in(&library, window, |this, _, event: &Navigate, window, cx| {
                this.navigate(event.0.clone(), window, cx)
            }),
        ];
        Self {
            client,
            home,
            statistics,
            recent,
            liked,
            daily,
            favorites,
            cloud,
            downloads,
            media_sources,
            online,
            search,
            recognition,
            settings,
            account,
            library,
            collections,
            playlists,
            history: History::default(),
            displayed_route: Route::default(),
            leaving_route: false,
            sidebar,
            _navigation: navigation,
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Shell,
                cx,
                |this, cx| {
                    this.invalidate_routes(cx);
                    cx.notify();
                },
            ),
        }
    }
    fn invalidate_routes(&self, cx: &mut Context<Self>) {
        self.home.update(cx, |_, cx| cx.notify());
        self.statistics.update(cx, |_, cx| cx.notify());
        self.recent.update(cx, |_, cx| cx.notify());
        self.liked.update(cx, |_, cx| cx.notify());
        self.daily.update(cx, |_, cx| cx.notify());
        self.favorites.update(cx, |_, cx| cx.notify());
        self.cloud.update(cx, |_, cx| cx.notify());
        self.downloads.update(cx, |_, cx| cx.notify());
        self.media_sources.update(cx, |_, cx| cx.notify());
        self.online.update(cx, |_, cx| cx.notify());
        self.collections.update(cx, |_, cx| cx.notify());
        self.library.update(cx, |_, cx| cx.notify());
    }
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = self.history.current.clone();
        *self = Self::new(self.client.clone(), self.settings.clone(), window, cx);
        self.history.current = route;
        self.commit_route(window, cx);
        self.client.send(crate::client::Command::Library);
        self.client.send(crate::client::Command::Refresh);
    }
    pub(super) fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.push(route) {
            self.apply_route(window, cx);
        }
    }
    fn apply_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.select(self.history.current.clone(), cx)
        });
        self.leaving_route = self.displayed_route != self.history.current;
        if cx.reduce_motion() || !cx.global::<crate::preferences::Preferences>().route_fade {
            self.commit_route(window, cx);
        }
        cx.notify();
    }
    fn commit_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = self.history.current.clone();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.select(route.clone(), cx));
        self.displayed_route = route.clone();
        self.leaving_route = false;
        self.home
            .update(cx, |home, cx| home.activate(route == Route::Home, cx));
        self.statistics
            .update(cx, |view, cx| view.activate(route == Route::Statistics, cx));
        self.recent
            .update(cx, |view, cx| view.activate(route == Route::Recent, cx));
        self.daily
            .update(cx, |view, cx| view.activate(route == Route::Daily, cx));
        self.liked
            .update(cx, |view, cx| view.activate(route == Route::Liked, cx));
        self.favorites
            .update(cx, |view, cx| view.activate(route == Route::Favorites, cx));
        self.media_sources.update(cx, |view, cx| {
            view.activate(route == Route::MediaSources, cx)
        });
        self.cloud
            .update(cx, |view, cx| view.activate(route == Route::Cloud, cx));
        self.downloads
            .update(cx, |view, cx| view.activate(route == Route::Downloads, cx));
        self.search.update(cx, |search, cx| {
            search.active = matches!(route, Route::Search(..));
            cx.notify();
        });
        self.online.update(cx, |online, cx| {
            online.active = matches!(route, Route::Online(_));
            cx.notify();
        });
        if !matches!(
            route,
            Route::Library
                | Route::Folders
                | Route::Artist(_)
                | Route::ArtistAlbums(_)
                | Route::Album(_)
                | Route::Playlist(_)
        ) {
            self.library.update(cx, |view, cx| view.deactivate(cx));
        }
        match route {
            Route::Home => {}
            Route::Statistics => {}
            Route::Recent => {}
            Route::Daily => {}
            Route::Liked => {}
            Route::Favorites => {}
            Route::Cloud => {}
            Route::Downloads => {}
            Route::MediaSources => {}
            Route::Online(route) => self
                .online
                .update(cx, |view, cx| view.configure(route, window, cx)),
            Route::Search(query, kind) => self
                .search
                .update(cx, |search, cx| search.configure(query, kind, cx)),
            Route::Artists | Route::Albums => self
                .collections
                .update(cx, |view, cx| view.configure(route, cx)),
            _ => self
                .library
                .update(cx, |view, cx| view.configure(route, window, cx)),
        }
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::SHELL);
        let opacity = motion::transition_with_status(
            "route-opacity",
            if self.leaving_route { 0. } else { 1. },
            crate::controls::ease(if self.leaving_route { 100 } else { 150 }),
            window,
            cx,
        );
        if self.leaving_route
            && matches!(
                opacity.status,
                motion::MotionStatus::Idle | motion::MotionStatus::Finished
            )
        {
            self.commit_route(window, cx);
            window.request_animation_frame();
        }
        let expansion = self
            .sidebar
            .update(cx, |sidebar, cx| sidebar.expansion(window, cx));
        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                self.sidebar.clone().cached(
                    StyleRefinement::default()
                        .w(px(64. + 176. * expansion))
                        .h_full()
                        .flex_shrink_0(),
                ),
            )
            .child(
                div().flex_1().min_w_0().h_full().flex().flex_col().child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .opacity(opacity.value)
                        .child(match self.displayed_route {
                            Route::Home => self
                                .home
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Statistics => self
                                .statistics
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Recent => self
                                .recent
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Daily => self.daily.clone().into_any_element(),
                            Route::Liked => self
                                .liked
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Favorites => self
                                .favorites
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Cloud => self
                                .cloud
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Downloads => self.downloads.clone().into_any_element(),
                            Route::MediaSources => self
                                .media_sources
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Online(_) => self
                                .online
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Route::Search(..) => div().into_any_element(),
                            Route::Artists | Route::Albums => self
                                .collections
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            _ => self
                                .library
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                        })
                        .child(self.search.clone().cached(if self.search.read(cx).active {
                            StyleRefinement::default().size_full()
                        } else {
                            StyleRefinement::default().absolute().w_0().h_0()
                        })),
                ),
            )
            .child(self.account.clone())
            .child(self.playlists.clone())
    }
}

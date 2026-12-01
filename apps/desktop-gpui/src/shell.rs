use crate::{
    assets::icon,
    collections::CollectionsView,
    controls::{standard, tint},
    library::LibraryView,
    navigation::{History, Navigate, Page, Route, SidebarItem, SidebarSelection},
    service_adapter::Client,
    theme::*,
};
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::{sync::Arc, time::Duration};
mod header;
use crate::recognition;
mod sidebar;
pub use header::WindowHeader;
use sidebar::Sidebar;

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) struct ProbeViews {
    pub account: Entity<crate::account::AccountView>,
    pub cloud: Entity<crate::cloud::CloudView>,
    pub liked: Entity<crate::liked::LikedView>,
    pub search: Entity<crate::search::SearchView>,
    pub online: Entity<crate::online::OnlineView>,
}

pub struct Shell {
    client: Arc<Client>,
    sources: Entity<crate::media_sources::Sources>,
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
    history: Entity<History>,
    displayed_route: Route,
    sidebar: Entity<Sidebar>,
    route_transition: Option<Task<()>>,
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
        let content = match self.displayed_route.page() {
            Page::Daily => Some(content_state(self.daily.read(cx), cx)),
            Page::Favorites => Some(content_state(self.favorites.read(cx), cx)),
            Page::Downloads => Some(content_state(self.downloads.read(cx), cx)),
            Page::Recent => Some(content_state(self.recent.read(cx), cx)),
            Page::Collections => Some(content_state(self.collections.read(cx), cx)),
            Page::Library => Some(content_state(self.library.read(cx), cx)),
            Page::Search => Some(content_state(self.search.read(cx), cx)),
            Page::Online => Some(content_state(self.online.read(cx), cx)),
            Page::Liked => Some(content_state(self.liked.read(cx), cx)),
            Page::Cloud => Some(content_state(self.cloud.read(cx), cx)),
            Page::Home | Page::Statistics | Page::MediaSources => None,
        };
        serde_json::json!({
            "route": format!("{:?}", self.displayed_route),
            "route_matches": route.is_none_or(|route| self.displayed_route == Route::from(route))
                && self.displayed_route == self.history.read(cx).current,
            "account_id": account.active_user_id(),
            "login_dialog": login,
            "account_menu": menu,
            "cloud_upload_dialog": self.cloud.read(cx).probe_upload_open(cx),
            "liked_online": self.liked.read(cx).probe_online(),
            "content": content,
            "settings_open": self.settings.read(cx).probe_category().is_some(),
            "online": self.online.read(cx).probe_detail(),
        })
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_views(&self) -> ProbeViews {
        ProbeViews {
            account: self.account.clone(),
            cloud: self.cloud.clone(),
            liked: self.liked.clone(),
            search: self.search.clone(),
            online: self.online.clone(),
        }
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_online(&self, cx: &App) -> serde_json::Value {
        self.online.read(cx).probe_detail()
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
        self.settings.update(cx, |settings, cx| {
            settings.open_category(crate::settings::Category::ExternalLyrics, window, cx)
        });
        cx.notify();
    }
    pub fn new(
        client: Arc<Client>,
        settings: Entity<crate::settings::SettingsView>,
        sources: Entity<crate::media_sources::Sources>,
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
        let media_sources =
            cx.new(|cx| crate::media_sources::MediaSourcesView::new(sources.clone(), cx));
        let history = cx.new(|_| History::default());
        let sidebar = cx.new(|cx| Sidebar::new(playlists.clone(), history.clone(), window, cx));
        let navigation = vec![
            Self::subscribe_navigation(&daily, window, cx),
            Self::subscribe_navigation(&sidebar, window, cx),
            cx.subscribe_in(
                &media_sources,
                window,
                |this, _, _: &crate::media_sources::view::OpenSettings, window, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.open_category(crate::settings::Category::MediaSources, window, cx)
                    });
                },
            ),
            Self::subscribe_navigation(&playlists, window, cx),
            Self::subscribe_navigation(&cloud, window, cx),
            Self::subscribe_navigation(&favorites, window, cx),
            Self::subscribe_navigation(&liked, window, cx),
            Self::subscribe_navigation(&statistics, window, cx),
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
            Self::subscribe_navigation(&home, window, cx),
            Self::subscribe_navigation(&online, window, cx),
            Self::subscribe_navigation(&search, window, cx),
            Self::subscribe_navigation(&recognition, window, cx),
            Self::subscribe_navigation(&collections, window, cx),
            Self::subscribe_navigation(&library, window, cx),
        ];
        Self {
            client,
            sources,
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
            history,
            displayed_route: Route::default(),
            sidebar,
            route_transition: None,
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
        let route = self.history.read(cx).current.clone();
        *self = Self::new(
            self.client.clone(),
            self.settings.clone(),
            self.sources.clone(),
            window,
            cx,
        );
        self.history.update(cx, |history, cx| {
            history.current = route.clone();
            cx.notify();
        });
        self.begin_route_transition(&route, false, window, cx);
        self.client.send(crate::service_adapter::Command::Library);
        self.client.send(crate::service_adapter::Command::Refresh);
    }
    fn subscribe_navigation<T: EventEmitter<Navigate> + 'static>(
        view: &Entity<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(view, window, |this, _, event: &Navigate, window, cx| {
            this.navigate(event.0.clone(), window, cx);
        })
    }
    pub(super) fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.change_history(|history| history.push(route), window, cx);
    }
    fn change_history(
        &mut self,
        change: impl FnOnce(&mut History) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.history.update(cx, |history, cx| {
            let changed = change(history);
            if changed {
                cx.notify();
            }
            changed
        });
        if changed {
            self.apply_route(window, cx);
        }
    }
    fn apply_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = self.history.read(cx).current.clone();
        let animate =
            !cx.reduce_motion() && cx.global::<crate::preferences::Preferences>().route_fade;
        self.begin_route_transition(&route, animate, window, cx);
    }
    fn begin_route_transition(
        &mut self,
        route: &Route,
        animate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::menu::dismiss(window, cx);
        if !animate || self.displayed_route == *route {
            self.route_transition = None;
            self.commit_route(window, cx);
        } else {
            self.route_transition = None;
            let window = window.window_handle();
            self.route_transition = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let _ = window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.route_transition = None;
                        if this.history.read(cx).current != this.displayed_route {
                            this.commit_route(window, cx);
                        }
                    })
                });
            }));
        }
        cx.notify();
    }
    // Only the outgoing and incoming page cross lifecycle boundaries. Page
    // activation is a projection of the committed route, never a routing input.
    fn activate_page(&mut self, page: Page, active: bool, cx: &mut Context<Self>) {
        match page {
            Page::Home => self.home.update(cx, |view, cx| view.activate(active, cx)),
            Page::Statistics => self
                .statistics
                .update(cx, |view, cx| view.activate(active, cx)),
            Page::Recent => self.recent.update(cx, |view, cx| view.activate(active, cx)),
            Page::Daily => self.daily.update(cx, |view, cx| view.activate(active, cx)),
            Page::Liked => self.liked.update(cx, |view, cx| view.activate(active, cx)),
            Page::Favorites => self
                .favorites
                .update(cx, |view, cx| view.activate(active, cx)),
            Page::MediaSources => self
                .media_sources
                .update(cx, |view, cx| view.activate(active, cx)),
            Page::Cloud => self.cloud.update(cx, |view, cx| view.activate(active, cx)),
            Page::Downloads => self
                .downloads
                .update(cx, |view, cx| view.activate(active, cx)),
            Page::Search => self.search.update(cx, |view, cx| view.activate(active, cx)),
            Page::Online => self.online.update(cx, |view, cx| view.activate(active, cx)),
            Page::Library => {
                if !active {
                    self.library.update(cx, |view, cx| view.deactivate(cx));
                }
            }
            Page::Collections => {}
        }
    }
    fn commit_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = self.history.read(cx).current.clone();
        let page = route.page();
        let previous = self.displayed_route.page();
        if previous != page {
            self.activate_page(previous, false, cx);
        }
        self.activate_page(page, true, cx);
        self.displayed_route = route.clone();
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
            Route::CatalogCollection(collection, albums) => self.online.update(cx, |view, cx| {
                view.configure_catalog(collection, albums, window, cx)
            }),
            Route::Search(query, kind, provider) => self
                .search
                .update(cx, |search, cx| search.configure(query, kind, provider, cx)),
            Route::Artists | Route::Albums => self
                .collections
                .update(cx, |view, cx| view.configure(route, cx)),
            Route::Library
            | Route::Folders
            | Route::Artist(_)
            | Route::ArtistAlbums(_)
            | Route::Album(_)
            | Route::Playlist(_) => self
                .library
                .update(cx, |view, cx| view.configure(route, window, cx)),
        }
        cx.notify();
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::SHELL);
        let leaving_route = self.displayed_route != self.history.read(cx).current;
        let opacity = motion::transition_with_status(
            "route-opacity",
            if leaving_route { 0. } else { 1. },
            crate::controls::ease(if leaving_route { 100 } else { 150 }),
            window,
            cx,
        );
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
                        .child(match self.displayed_route.page() {
                            Page::Home => self
                                .home
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Statistics => self
                                .statistics
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Recent => self
                                .recent
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Daily => self.daily.clone().into_any_element(),
                            Page::Liked => self
                                .liked
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Favorites => self
                                .favorites
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Cloud => self
                                .cloud
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Downloads => self.downloads.clone().into_any_element(),
                            Page::MediaSources => self
                                .media_sources
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Online => self
                                .online
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Search => div().into_any_element(),
                            Page::Collections => self
                                .collections
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Library => self
                                .library
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                        })
                        .child(self.search.clone().cached(
                            if self.displayed_route.page() == Page::Search {
                                StyleRefinement::default().size_full()
                            } else {
                                StyleRefinement::default().absolute().w_0().h_0()
                            },
                        )),
                ),
            )
            .child(self.account.clone())
            .child(self.playlists.clone())
    }
}

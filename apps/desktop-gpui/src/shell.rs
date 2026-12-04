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

pub struct Shell {
    client: Arc<Client>,
    sources: Entity<crate::media_sources::Sources>,
    home: Option<Entity<crate::home::HomeView>>,
    statistics: Option<Entity<crate::statistics::StatisticsView>>,
    recent: Option<Entity<crate::recent::RecentView>>,
    liked: Option<Entity<crate::liked::LikedView>>,
    daily: Option<Entity<crate::daily::DailyView>>,
    favorites: Option<Entity<crate::favorites::FavoritesView>>,
    cloud: Option<Entity<crate::cloud::CloudView>>,
    downloads: Option<Entity<crate::downloads::DownloadsView>>,
    media_sources: Option<Entity<crate::media_sources::MediaSourcesView>>,
    online: Option<Entity<crate::online::OnlineView>>,
    search: Option<Entity<crate::search::SearchView>>,
    recognition: Entity<recognition::RecognitionDialog>,
    settings: Entity<crate::settings::SettingsView>,
    account: Entity<crate::account::AccountView>,
    library: Entity<LibraryView>,
    collections: Option<Entity<CollectionsView>>,
    playlists: Entity<crate::playlists::PlaylistSidebar>,
    history: Entity<History>,
    displayed_route: Route,
    sidebar: Entity<Sidebar>,
    route_transition: Option<Task<()>>,
    _navigation: Vec<Subscription>,
    _preferences: Subscription,
}

impl Shell {
    pub(crate) fn focus_page_filter(&self, window: &mut Window, cx: &mut App) {
        let input = match self.displayed_route.page() {
            Page::Library => self.library.read(cx).page_filter(cx),
            Page::Online => self
                .online
                .as_ref()
                .expect("active page initialized")
                .read(cx)
                .page_filter()
                .cloned(),
            Page::Recent => Some(
                self.recent
                    .as_ref()
                    .expect("active page initialized")
                    .read(cx)
                    .input
                    .clone(),
            ),
            Page::Liked => Some(
                self.liked
                    .as_ref()
                    .expect("active page initialized")
                    .read(cx)
                    .input
                    .clone(),
            ),
            Page::Cloud => Some(
                self.cloud
                    .as_ref()
                    .expect("active page initialized")
                    .read(cx)
                    .input
                    .clone(),
            ),
            _ => None,
        };
        if let Some(input) = input {
            window.focus(&input.focus_handle(cx), cx);
            input.update(cx, |field, cx| field.select_all(window, cx));
        }
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_page(Page::Search, window, cx);
        self.search
            .as_ref()
            .expect("search initialized")
            .update(cx, |search, cx| search.open(window, cx));
        cx.notify();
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
        // Library is the initial route. Other pages acquire entities and subscriptions on first use.
        let library = cx.new(|cx| LibraryView::new(client.clone(), window, cx));
        let recognition = cx.new(|cx| recognition::RecognitionDialog::new(client.clone(), cx));
        let account = cx.new(|cx| crate::account::AccountView::new(client.clone(), window, cx));
        crate::recommendations::init(client.clone(), account.clone(), cx);
        let playlists = cx
            .new(|cx| crate::playlists::PlaylistSidebar::new(client.clone(), account.clone(), cx));
        let history = cx.new(|_| History::default());
        let sidebar_config = settings.read(cx).sidebar_config.clone();
        let sidebar = cx.new(|cx| {
            Sidebar::new(
                playlists.clone(),
                history.clone(),
                sidebar_config.clone(),
                window,
                cx,
            )
        });
        let navigation = vec![
            Self::subscribe_navigation(&sidebar, window, cx),
            Self::subscribe_navigation(&playlists, window, cx),
            Self::subscribe_navigation(&recognition, window, cx),
            Self::subscribe_navigation(&library, window, cx),
            cx.subscribe(&account, |_, _, _: &crate::account::Changed, cx| {
                cx.notify()
            }),
            cx.subscribe_in(
                &account,
                window,
                |this, _, event: &crate::account::OpenCollection, window, cx| {
                    this.ensure_page(Page::Favorites, window, cx);
                    this.favorites
                        .as_ref()
                        .expect("favorites initialized")
                        .update(cx, |view, cx| view.select(event.0, cx));
                    this.navigate(Route::Favorites, window, cx);
                },
            ),
        ];
        Self {
            client,
            sources,
            recognition,
            settings,
            account,
            library,
            playlists,
            history,
            sidebar,
            home: None,
            statistics: None,
            recent: None,
            liked: None,
            daily: None,
            favorites: None,
            cloud: None,
            downloads: None,
            media_sources: None,
            online: None,
            search: None,
            collections: None,
            displayed_route: Route::default(),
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

    fn ensure_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        match page {
            Page::Home if self.home.is_none() => {
                let view = cx
                    .new(|cx| crate::home::HomeView::new(client.clone(), self.account.clone(), cx));
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.home = Some(view);
            }
            Page::Statistics if self.statistics.is_none() => {
                let view = cx.new(|cx| crate::statistics::StatisticsView::new(client.clone(), cx));
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.statistics = Some(view);
            }
            Page::Recent if self.recent.is_none() => {
                let view = cx.new(|cx| crate::recent::RecentView::new(client.clone(), window, cx));
                self.recent = Some(view);
            }
            Page::Liked if self.liked.is_none() => {
                let view = cx.new(|cx| {
                    crate::liked::LikedView::new(client.clone(), self.account.clone(), window, cx)
                });
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.liked = Some(view);
            }
            Page::Daily if self.daily.is_none() => {
                let view = cx.new(|cx| {
                    crate::daily::DailyView::new(client.clone(), self.account.clone(), cx)
                });
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.daily = Some(view);
            }
            Page::Favorites if self.favorites.is_none() => {
                let view = cx.new(|cx| {
                    crate::favorites::FavoritesView::new(client.clone(), self.account.clone(), cx)
                });
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.favorites = Some(view);
            }
            Page::Cloud if self.cloud.is_none() => {
                let view = cx.new(|cx| {
                    crate::cloud::CloudView::new(client.clone(), self.account.clone(), window, cx)
                });
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.cloud = Some(view);
            }
            Page::Downloads if self.downloads.is_none() => {
                let view =
                    cx.new(|cx| crate::downloads::DownloadsView::new(client.clone(), window, cx));
                self.downloads = Some(view);
            }
            Page::MediaSources if self.media_sources.is_none() => {
                let view = cx.new(|cx| {
                    crate::media_sources::MediaSourcesView::new(self.sources.clone(), cx)
                });
                self._navigation.push(cx.subscribe_in(
                    &view,
                    window,
                    |this, _, _: &crate::media_sources::view::OpenSettings, window, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.open_category(
                                crate::settings::Category::MediaSources,
                                window,
                                cx,
                            )
                        });
                    },
                ));
                self.media_sources = Some(view);
            }
            Page::Online if self.online.is_none() => {
                let view = cx.new(|cx| crate::online::OnlineView::new(client.clone(), window, cx));
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.online = Some(view);
            }
            Page::Search if self.search.is_none() => {
                let view = cx.new(|cx| crate::search::SearchView::new(client.clone(), window, cx));
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.search = Some(view);
            }
            Page::Collections if self.collections.is_none() => {
                let view = cx.new(|cx| CollectionsView::new(client.clone(), cx));
                self._navigation
                    .push(Self::subscribe_navigation(&view, window, cx));
                self.collections = Some(view);
            }
            _ => {}
        }
    }

    fn invalidate_routes(&self, cx: &mut Context<Self>) {
        self.library.update(cx, |_, cx| cx.notify());
        if let Some(view) = &self.home {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.statistics {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.recent {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.liked {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.daily {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.favorites {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.cloud {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.downloads {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.media_sources {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.online {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.search {
            view.update(cx, |_, cx| cx.notify());
        }
        if let Some(view) = &self.collections {
            view.update(cx, |_, cx| cx.notify());
        }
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
            Page::Home => {
                if let Some(view) = &self.home {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Statistics => {
                if let Some(view) = &self.statistics {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Recent => {
                if let Some(view) = &self.recent {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Liked => {
                if let Some(view) = &self.liked {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Daily => {
                if let Some(view) = &self.daily {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Favorites => {
                if let Some(view) = &self.favorites {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Cloud => {
                if let Some(view) = &self.cloud {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Downloads => {
                if let Some(view) = &self.downloads {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::MediaSources => {
                if let Some(view) = &self.media_sources {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Online => {
                if let Some(view) = &self.online {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Search => {
                if let Some(view) = &self.search {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Collections => {
                if let Some(view) = &self.collections {
                    view.update(cx, |view, cx| view.activate(active, cx));
                }
            }
            Page::Library => {
                if !active {
                    self.library.update(cx, |view, cx| view.deactivate(cx));
                }
            }
        }
    }
    fn commit_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = self.history.read(cx).current.clone();
        let page = route.page();
        self.ensure_page(page, window, cx);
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
                .as_ref()
                .expect("active page initialized")
                .update(cx, |view, cx| view.configure(route, window, cx)),
            Route::CatalogCollection(collection, albums) => self
                .online
                .as_ref()
                .expect("active page initialized")
                .update(cx, |view, cx| {
                    view.configure_catalog(collection, albums, window, cx)
                }),
            Route::Search(query, kind, provider) => self
                .search
                .as_ref()
                .expect("active page initialized")
                .update(cx, |search, cx| search.configure(query, kind, provider, cx)),
            Route::Artists | Route::Albums => self
                .collections
                .as_ref()
                .expect("active page initialized")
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
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Statistics => self
                                .statistics
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Recent => self
                                .recent
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Daily => self
                                .daily
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .into_any_element(),
                            Page::Liked => self
                                .liked
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Favorites => self
                                .favorites
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Cloud => self
                                .cloud
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Downloads => self
                                .downloads
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .into_any_element(),
                            Page::MediaSources => self
                                .media_sources
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Online => self
                                .online
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Search => div().into_any_element(),
                            Page::Collections => self
                                .collections
                                .as_ref()
                                .expect("active page initialized")
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                            Page::Library => self
                                .library
                                .clone()
                                .cached(StyleRefinement::default().size_full())
                                .into_any_element(),
                        })
                        .children(self.search.as_ref().map(|search| {
                            search
                                .clone()
                                .cached(if self.displayed_route.page() == Page::Search {
                                    StyleRefinement::default().size_full()
                                } else {
                                    StyleRefinement::default().absolute().w_0().h_0()
                                })
                        })),
                ),
            )
            .child(self.account.clone())
            .child(self.playlists.clone())
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

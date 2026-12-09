use crate::{
    assets::icon,
    collections::CollectionsView,
    controls::{standard, tint},
    library::LibraryView,
    navigation::{History, Navigate, Page, Route, SidebarItem, SidebarSelection},
    preferences::{Preferences, RouteTransition},
    service_adapter::Client,
    theme::*,
};
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
mod header;
use crate::recognition;
mod sidebar;
pub use header::WindowHeader;
use sidebar::Sidebar;

const ROUTE_EXIT: Duration = Duration::from_millis(100);
const ROUTE_ENTRY: Duration = Duration::from_millis(150);
const SHARED_COVER_DURATION: Duration = Duration::from_millis(260);
const SHARED_COVER_POLL_INTERVAL: Duration = Duration::from_millis(16);

struct RouteMotion {
    mode: RouteTransition,
    started: Instant,
    leaving: bool,
}

struct SharedRouteCover {
    key: String,
    motion: crate::shared_cover::Motion,
    source: crate::shared_cover::Anchor,
    target: crate::shared_cover::Anchor,
}

impl RouteMotion {
    fn sample(&self) -> (f32, Pixels, f32, bool) {
        self.sample_at(self.started.elapsed())
    }

    fn sample_at(&self, elapsed: Duration) -> (f32, Pixels, f32, bool) {
        let duration = if self.leaving {
            ROUTE_EXIT
        } else {
            ROUTE_ENTRY
        };
        let progress = (elapsed.as_secs_f32() / duration.as_secs_f32()).min(1.);
        let ease = motion::Easing::CubicBezier {
            x1: 0.25,
            y1: 0.1,
            x2: 0.25,
            y2: 1.,
        };
        let alpha = ease.sample(progress);
        let zoom_entry = motion::Easing::CubicBezier {
            x1: 0.16,
            y1: 1.,
            x2: 0.3,
            y2: 1.,
        };
        let scale_progress = if self.mode == RouteTransition::Zoom && !self.leaving {
            zoom_entry.sample(progress)
        } else {
            alpha
        };
        let offset = match (self.mode, self.leaving) {
            (RouteTransition::Slide, true) => -6. * alpha,
            (RouteTransition::Slide, false) => 6. * (1. - zoom_entry.sample(progress)),
            _ => 0.,
        };
        let scale = match (self.mode, self.leaving) {
            (RouteTransition::Zoom, true) => 1. + 0.02 * scale_progress,
            (RouteTransition::Zoom, false) => 0.97 + 0.03 * scale_progress,
            _ => 1.,
        };
        (
            if self.leaving { 1. - alpha } else { alpha },
            px(offset),
            scale,
            progress < 1.,
        )
    }
}

fn reset_route_motion_for_preferences_change(
    route_motion: &mut Option<RouteMotion>,
    route_transition: RouteTransition,
    reduce_motion: bool,
) -> bool {
    *route_motion = None;
    reduce_motion || route_transition == RouteTransition::None
}

fn is_online_collection_route(route: &Route) -> bool {
    matches!(route, Route::Collection(_))
}

fn is_online_artist_route(route: &Route) -> bool {
    matches!(route, Route::Collection(route)
        if route.kind() == crate::online::data::CollectionKind::Artist && route.albums())
}

fn is_online_album_route(route: &Route) -> bool {
    matches!(route, Route::Collection(route)
        if route.kind() == crate::online::data::CollectionKind::Album)
}

fn shared_cover_pair(displayed: &Route, route: &Route) -> Option<(String, Route, Route)> {
    match (displayed, route) {
        (Route::Artists, Route::Artist(name) | Route::ArtistAlbums(name))
        | (Route::Artist(name) | Route::ArtistAlbums(name), Route::Artists) => Some((
            format!("artist:{name}"),
            Route::Artists,
            if matches!(route, Route::Artists) {
                displayed.clone()
            } else {
                route.clone()
            },
        )),
        (Route::Albums, Route::Album(name)) | (Route::Album(name), Route::Albums) => Some((
            format!("album:{name}"),
            Route::Albums,
            if matches!(route, Route::Albums) {
                displayed.clone()
            } else {
                route.clone()
            },
        )),
        (Route::ArtistAlbums(_), Route::Album(name))
        | (Route::Album(name), Route::ArtistAlbums(_)) => Some((
            format!("album:{name}"),
            if matches!(displayed, Route::ArtistAlbums(_)) {
                displayed.clone()
            } else {
                route.clone()
            },
            if matches!(route, Route::Album(_)) {
                route.clone()
            } else {
                displayed.clone()
            },
        )),
        (list, detail)
            if is_online_collection_route(detail)
                && matches!(list, Route::Home | Route::Favorites | Route::Search(..)) =>
        {
            Some((
                crate::shared_cover::key_for_route(detail)?,
                list.clone(),
                detail.clone(),
            ))
        }
        (detail, list)
            if is_online_collection_route(detail)
                && matches!(list, Route::Home | Route::Favorites | Route::Search(..)) =>
        {
            Some((
                crate::shared_cover::key_for_route(detail)?,
                list.clone(),
                detail.clone(),
            ))
        }
        (artist, album) if is_online_artist_route(artist) && is_online_album_route(album) => {
            Some((
                crate::shared_cover::key_for_route(album)?,
                artist.clone(),
                album.clone(),
            ))
        }
        (album, artist) if is_online_album_route(album) && is_online_artist_route(artist) => {
            Some((
                crate::shared_cover::key_for_route(album)?,
                artist.clone(),
                album.clone(),
            ))
        }
        _ => None,
    }
}

fn notify_if_present<T: 'static>(view: &Option<Entity<T>>, cx: &mut Context<Shell>) {
    if let Some(view) = view {
        view.update(cx, |_, cx| cx.notify());
    }
}

fn track_layout_page(route: &Route) -> Option<Page> {
    match route {
        Route::Daily
        | Route::Library
        | Route::Artist(_)
        | Route::Album(_)
        | Route::Playlist(_)
        | Route::Recent
        | Route::Liked
        | Route::Cloud => Some(route.page()),
        Route::Search(_, crate::ncm::Kind::Song, _) => Some(Page::Search),
        Route::Collection(route) if !route.albums() => Some(Page::Online),
        _ => None,
    }
}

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
    route_motion: Option<RouteMotion>,
    shared_cover: Option<SharedRouteCover>,
    shared_cover_cleanup: Option<Task<()>>,
    _navigation: Vec<Subscription>,
    _route_motion: Subscription,
    _track_layout: Subscription,
}

impl Shell {
    pub(crate) fn root_manager(&self, cx: &App) -> Entity<crate::library::RootManager> {
        self.library.read(cx).root_manager()
    }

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
        sidebar_config: Entity<crate::sidebar_config::Config>,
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
        let sidebar = cx.new(|cx| {
            Sidebar::new(
                playlists.clone(),
                history.clone(),
                sidebar_config,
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
            route_motion: None,
            shared_cover: None,
            shared_cover_cleanup: None,
            _navigation: navigation,
            _route_motion: crate::preferences::observe_in(
                crate::preferences::Scope::RouteMotion,
                window,
                cx,
                |this, window, cx| {
                    if !cx.global::<Preferences>().seamless_transition || cx.reduce_motion() {
                        this.cancel_shared_cover(cx);
                    }
                    if reset_route_motion_for_preferences_change(
                        &mut this.route_motion,
                        cx.global::<Preferences>().route_transition,
                        cx.reduce_motion(),
                    ) && this.route_transition.take().is_some()
                    {
                        this.commit_route(window, cx);
                    }
                    cx.notify();
                },
            ),
            _track_layout: crate::preferences::observe(
                crate::preferences::Scope::TrackLayout,
                cx,
                |this, cx| this.invalidate_displayed_track_layout(cx),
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

    fn invalidate_displayed_track_layout(&self, cx: &mut Context<Self>) {
        if track_layout_page(&self.displayed_route).is_some() {
            self.notify_displayed_route(cx);
        }
    }

    fn notify_displayed_route(&self, cx: &mut Context<Self>) {
        match self.displayed_route.page() {
            Page::Home => notify_if_present(&self.home, cx),
            Page::Daily => notify_if_present(&self.daily, cx),
            Page::Library => self.library.update(cx, |_, cx| cx.notify()),
            Page::Collections => notify_if_present(&self.collections, cx),
            Page::Statistics => notify_if_present(&self.statistics, cx),
            Page::Liked => notify_if_present(&self.liked, cx),
            Page::Favorites => notify_if_present(&self.favorites, cx),
            Page::Cloud => notify_if_present(&self.cloud, cx),
            Page::Downloads => notify_if_present(&self.downloads, cx),
            Page::MediaSources => notify_if_present(&self.media_sources, cx),
            Page::Recent => notify_if_present(&self.recent, cx),
            Page::Search => notify_if_present(&self.search, cx),
            Page::Online => notify_if_present(&self.online, cx),
        }
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = self.history.read(cx).current.clone();
        *self = Self::new(
            self.client.clone(),
            self.settings.clone(),
            self.sources.clone(),
            self.sidebar.read(cx).config.clone(),
            window,
            cx,
        );
        self.history.update(cx, |history, cx| {
            history.current = route.clone();
            cx.notify();
        });
        self.begin_route_transition(&route, RouteTransition::None, window, cx);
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
        let mode = if cx.reduce_motion() {
            RouteTransition::None
        } else {
            cx.global::<Preferences>().route_transition
        };
        self.begin_route_transition(&route, mode, window, cx);
    }
    fn begin_route_transition(
        &mut self,
        route: &Route,
        mode: RouteTransition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::menu::dismiss(window, cx);
        self.route_transition = None;
        let interrupted_cover = self.cancel_shared_cover(cx);
        self.ensure_page(route.page(), window, cx);
        if let Some((key, source, target)) = self.shared_cover_anchors(route, cx) {
            let snapshot = interrupted_cover
                .filter(|(interrupted_key, _)| interrupted_key == &key)
                .map(|(_, snapshot)| snapshot)
                .or_else(|| source.snapshot());
            if let Some(snapshot) = snapshot {
                target.arm();
                source.set_hidden(true);
                self.shared_cover = Some(SharedRouteCover {
                    key,
                    motion: crate::shared_cover::Motion::new(
                        snapshot,
                        target.clone(),
                        SHARED_COVER_DURATION,
                        motion::Easing::CubicBezier {
                            x1: 0.2,
                            y1: 0.7,
                            x2: 0.2,
                            y2: 1.,
                        },
                    ),
                    source,
                    target,
                });
                self.route_motion = (mode != RouteTransition::None).then(|| RouteMotion {
                    mode,
                    started: Instant::now(),
                    leaving: false,
                });
                self.commit_route(window, cx);
                let window_handle = window.window_handle();
                self.shared_cover_cleanup = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(SHARED_COVER_POLL_INTERVAL)
                            .await;
                        let active = this
                            .update(cx, |this, _| {
                                this.shared_cover.as_ref().is_some_and(|shared| {
                                    shared.motion.sample().is_some_and(|sample| {
                                        sample.phase != crate::shared_cover::MotionPhase::Complete
                                    })
                                })
                            })
                            .unwrap_or(false);
                        if active {
                            continue;
                        }
                        let _ = window_handle.update(cx, |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.cancel_shared_cover(cx));
                        });
                        break;
                    }
                }));
                cx.notify();
                return;
            }
        }
        if mode == RouteTransition::None || self.displayed_route == *route {
            self.route_motion = None;
            self.commit_route(window, cx);
        } else {
            self.route_motion = Some(RouteMotion {
                mode,
                started: Instant::now(),
                leaving: true,
            });
            let window = window.window_handle();
            self.route_transition = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ROUTE_EXIT).await;
                let _ = window.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.route_transition = None;
                        if this.history.read(cx).current != this.displayed_route {
                            this.route_motion = (!cx.reduce_motion()).then(|| RouteMotion {
                                mode,
                                started: Instant::now(),
                                leaving: false,
                            });
                            this.commit_route(window, cx);
                        }
                    })
                });
            }));
        }
        cx.notify();
    }

    fn shared_cover_anchors(
        &mut self,
        route: &Route,
        cx: &mut Context<Self>,
    ) -> Option<(
        String,
        crate::shared_cover::Anchor,
        crate::shared_cover::Anchor,
    )> {
        if !cx.global::<Preferences>().seamless_transition || cx.reduce_motion() {
            return None;
        }

        let (key, list_route, detail_route) = shared_cover_pair(&self.displayed_route, route)?;

        let list_anchor = self.shared_list_cover_anchor(&list_route, &key, cx)?;
        let detail_anchor = self.shared_detail_cover_anchor(&detail_route, cx)?;
        let (source, target) = if self.displayed_route == list_route {
            (list_anchor, detail_anchor)
        } else {
            (detail_anchor, list_anchor)
        };
        Some((key, source, target))
    }

    fn shared_list_cover_anchor(
        &mut self,
        route: &Route,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<crate::shared_cover::Anchor> {
        Some(match route {
            Route::Artists | Route::Albums => self
                .collections
                .as_ref()?
                .update(cx, |view, _| view.shared_anchor(key)),
            Route::ArtistAlbums(_) => self
                .library
                .update(cx, |view, cx| view.shared_collection_anchor(key, cx)),
            Route::Home => self
                .home
                .as_ref()?
                .update(cx, |view, _| view.shared_anchor(key)),
            Route::Favorites => self
                .favorites
                .as_ref()?
                .update(cx, |view, _| view.shared_anchor(key)),
            Route::Search(..) => self
                .search
                .as_ref()?
                .update(cx, |view, _| view.shared_anchor(key)),
            Route::Collection(_) => self
                .online
                .as_ref()?
                .update(cx, |view, _| view.shared_anchor(key)),
            _ => return None,
        })
    }

    fn shared_detail_cover_anchor(
        &self,
        route: &Route,
        cx: &App,
    ) -> Option<crate::shared_cover::Anchor> {
        match route {
            Route::Artist(_) | Route::ArtistAlbums(_) | Route::Album(_) => {
                Some(self.library.read(cx).shared_cover_anchor())
            }
            Route::Collection(_) => Some(self.online.as_ref()?.read(cx).shared_cover_anchor()),
            _ => None,
        }
    }

    fn cancel_shared_cover(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(String, crate::shared_cover::Snapshot)> {
        self.shared_cover_cleanup = None;
        if let Some(shared) = self.shared_cover.take() {
            let snapshot = shared.motion.current_snapshot();
            let key = shared.key;
            shared.source.set_hidden(false);
            shared.target.set_hidden(false);
            self.notify_displayed_route(cx);
            return snapshot.map(|snapshot| (key, snapshot));
        }
        None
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
            Route::Collection(route) => self
                .online
                .as_ref()
                .expect("active page initialized")
                .update(cx, |view, cx| view.configure_route(route, window, cx)),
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
        let (opacity, offset, route_scale) =
            self.route_motion
                .as_ref()
                .map_or((1., px(0.), 1.), |motion| {
                    let (opacity, offset, scale, moving) = motion.sample();
                    if moving && !cx.reduce_motion() {
                        window.request_animation_frame();
                    }
                    if cx.reduce_motion() {
                        (1., px(0.), 1.)
                    } else {
                        (opacity, offset, scale)
                    }
                });
        let expansion = self
            .sidebar
            .update(cx, |sidebar, cx| sidebar.expansion(window, cx));
        let sidebar_width = 64. + 176. * expansion;
        let sidebar_toggle = (!narrow_sidebar(window.viewport_size().width.into()))
            .then(|| sidebar::toggle(sidebar_width, window, cx));
        div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                self.sidebar.clone().cached(
                    StyleRefinement::default()
                        .w(px(sidebar_width))
                        .h_full()
                        .flex_shrink_0(),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div().flex_1().min_h_0().relative().overflow_hidden().child(
                            crate::paint_scale::paint_scale(
                                div()
                                    .size_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .relative()
                                    .left(offset)
                                    .opacity(opacity)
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
                                            .cached(StyleRefinement::default().size_full())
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
                                            .cached(StyleRefinement::default().size_full())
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
                                        search.clone().cached(
                                            if self.displayed_route.page() == Page::Search {
                                                StyleRefinement::default().size_full()
                                            } else {
                                                StyleRefinement::default().absolute().w_0().h_0()
                                            },
                                        )
                                    })),
                                route_scale,
                            ),
                        ),
                    ),
            )
            .children(sidebar_toggle)
            .child(self.account.clone())
            .child(self.playlists.clone())
            .children(
                self.shared_cover
                    .as_ref()
                    .map(|shared| crate::shared_cover::overlay(shared.motion.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ROUTE_ENTRY, ROUTE_EXIT, RouteMotion, reset_route_motion_for_preferences_change,
        shared_cover_pair,
    };
    use crate::{navigation::Route, preferences::RouteTransition};
    use std::time::{Duration, Instant};

    fn online_collection(
        provider: sumi_application::application::catalog::Provider,
        kind: sumi_application::application::catalog::CollectionKind,
        id: &str,
    ) -> sumi_application::application::catalog::CatalogCollection {
        use sumi_application::application::catalog::{CatalogCollection, CollectionId};

        CatalogCollection {
            id: CollectionId::new(provider, kind, id).unwrap(),
            title: "Collection".into(),
            related_artists: Vec::new(),
            artwork_url: None,
            track_count: None,
            album_count: None,
        }
    }

    #[test]
    fn track_layout_changes_target_only_routes_that_render_track_rows() {
        use super::track_layout_page;
        use crate::{navigation::Page, ncm::Kind};
        use sumi_application::application::catalog::Provider;

        for route in [
            Route::Daily,
            Route::Library,
            Route::Artist("artist".into()),
            Route::Album("album".into()),
            Route::Playlist("playlist".into()),
            Route::Recent,
            Route::Liked,
            Route::Cloud,
            Route::Search("query".into(), Kind::Song, Provider::Ncm),
        ] {
            assert_eq!(track_layout_page(&route), Some(route.page()), "{route:?}");
        }

        let mut artist_albums =
            crate::online::data::DetailRoute::new(crate::online::data::CollectionKind::Artist, 7);
        artist_albums.albums = true;
        for route in [
            Route::Home,
            Route::Folders,
            Route::Artists,
            Route::Albums,
            Route::Statistics,
            Route::Favorites,
            Route::Downloads,
            Route::Search("query".into(), Kind::Album, Provider::Ncm),
            Route::ncm_collection(artist_albums),
        ] {
            assert_eq!(track_layout_page(&route), None, "{route:?}");
        }

        assert_eq!(
            track_layout_page(&Route::ncm_collection(
                crate::online::data::DetailRoute::new(
                    crate::online::data::CollectionKind::Playlist,
                    9
                ),
            )),
            Some(Page::Online)
        );
    }

    #[test]
    fn zoom_route_motion_uses_reference_entry_and_exit_scales() {
        let entering = RouteMotion {
            mode: RouteTransition::Zoom,
            started: Instant::now(),
            leaving: false,
        };
        let (start_opacity, _, start_scale, start_moving) = entering.sample_at(Duration::ZERO);
        assert_eq!(start_opacity, 0.);
        assert_eq!(start_scale, 0.97);
        assert!(start_moving);

        let (end_opacity, _, end_scale, end_moving) = entering.sample_at(ROUTE_ENTRY);
        assert_eq!(end_opacity, 1.);
        assert_eq!(end_scale, 1.);
        assert!(!end_moving);

        let leaving = RouteMotion {
            mode: RouteTransition::Zoom,
            started: Instant::now(),
            leaving: true,
        };
        let (start_opacity, _, start_scale, _) = leaving.sample_at(Duration::ZERO);
        assert_eq!(start_opacity, 1.);
        assert_eq!(start_scale, 1.);

        let (end_opacity, _, end_scale, moving) = leaving.sample_at(ROUTE_EXIT);
        assert_eq!(end_opacity, 0.);
        assert_eq!(end_scale, 1.02);
        assert!(!moving);
    }

    #[test]
    fn preference_changes_clear_entry_motion_even_without_an_exit_task() {
        let mut route_motion = Some(RouteMotion {
            mode: RouteTransition::Fade,
            started: Instant::now(),
            leaving: false,
        });

        let should_commit = reset_route_motion_for_preferences_change(
            &mut route_motion,
            RouteTransition::Fade,
            false,
        );

        assert!(route_motion.is_none());
        assert!(!should_commit);
    }

    #[test]
    fn online_artist_album_shared_pair_is_symmetric_across_route_types() {
        use sumi_application::application::catalog::{CollectionKind, Provider};

        let mut artist =
            crate::online::data::DetailRoute::new(crate::online::data::CollectionKind::Artist, 7);
        artist.albums = true;
        let artist = Route::ncm_collection(artist);
        let album = Route::catalog_collection(
            online_collection(Provider::Ncm, CollectionKind::Album, "42"),
            false,
        );

        let forward = shared_cover_pair(&artist, &album).unwrap();
        let reverse = shared_cover_pair(&album, &artist).unwrap();

        assert_eq!(forward.0, "collection:ncm:album:42");
        assert_eq!(forward.1, artist);
        assert_eq!(forward.2, album);
        assert_eq!(reverse.0, forward.0);
        assert_eq!(reverse.1, forward.1);
        assert_eq!(reverse.2, forward.2);
    }

    #[test]
    fn home_and_collection_detail_share_the_collection_identity() {
        use sumi_application::application::catalog::{CollectionKind, Provider};

        let detail = Route::catalog_collection(
            online_collection(Provider::Qq, CollectionKind::Playlist, "00abc"),
            false,
        );

        let pair = shared_cover_pair(&Route::Home, &detail).unwrap();

        assert_eq!(pair.0, "collection:qq:playlist:00abc");
        assert_eq!(pair.1, Route::Home);
        assert_eq!(pair.2, detail);
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

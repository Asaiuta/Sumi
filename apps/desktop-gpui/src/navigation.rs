//! Local routes and browser-style history. A route carries identity, never a row index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Route {
    Home,
    Daily,
    #[default]
    Library,
    Artists,
    Albums,
    Folders,
    Statistics,
    Liked,
    Favorites,
    Cloud,
    Downloads,
    MediaSources,
    Recent,
    Artist(String),
    ArtistAlbums(String),
    Album(String),
    Playlist(String),
    Search(
        String,
        crate::ncm::Kind,
        sumi_application::application::catalog::Provider,
    ),
    Collection(crate::online::data::CollectionRoute),
}

impl Route {
    pub fn ncm_collection(route: crate::online::data::DetailRoute) -> Self {
        Self::Collection(crate::online::data::CollectionRoute::Ncm(route))
    }

    pub fn catalog_collection(
        collection: sumi_application::application::catalog::CatalogCollection,
        albums: bool,
    ) -> Self {
        Self::Collection(crate::online::data::CollectionRoute::from_catalog(
            collection, albums,
        ))
    }

    pub fn page(&self) -> Page {
        match self {
            Self::Home => Page::Home,
            Self::Daily => Page::Daily,
            Self::Library
            | Self::Folders
            | Self::Artist(_)
            | Self::ArtistAlbums(_)
            | Self::Album(_)
            | Self::Playlist(_) => Page::Library,
            Self::Artists | Self::Albums => Page::Collections,
            Self::Statistics => Page::Statistics,
            Self::Liked => Page::Liked,
            Self::Favorites => Page::Favorites,
            Self::Cloud => Page::Cloud,
            Self::Downloads => Page::Downloads,
            Self::MediaSources => Page::MediaSources,
            Self::Recent => Page::Recent,
            Self::Search(..) => Page::Search,
            Self::Collection(_) => Page::Online,
        }
    }

    pub fn sidebar_item(&self) -> Option<SidebarItem> {
        match self {
            Self::Home | Self::Daily | Self::Search(..) => Some(SidebarItem::Home),
            Self::Library => Some(SidebarItem::Library),
            Self::Artists | Self::Artist(_) | Self::ArtistAlbums(_) => Some(SidebarItem::Artists),
            Self::Albums | Self::Album(_) => Some(SidebarItem::Albums),
            Self::Folders => Some(SidebarItem::Folders),
            Self::Statistics => Some(SidebarItem::Statistics),
            Self::Liked => Some(SidebarItem::Liked),
            Self::Favorites => Some(SidebarItem::Favorites),
            Self::Cloud => Some(SidebarItem::Cloud),
            Self::Downloads => Some(SidebarItem::Downloads),
            Self::MediaSources => Some(SidebarItem::MediaSources),
            Self::Recent => Some(SidebarItem::Recent),
            Self::Playlist(_) => None,
            Self::Collection(route) => Some(match route.kind() {
                crate::online::data::CollectionKind::Album => SidebarItem::Library,
                crate::online::data::CollectionKind::Artist
                | crate::online::data::CollectionKind::Playlist => SidebarItem::Home,
            }),
        }
    }

    pub fn sidebar_selection(&self) -> Option<SidebarSelection> {
        match self {
            Self::Playlist(id) => Some(SidebarSelection::Playlist(PlaylistKey::Local(id.clone()))),
            Self::Collection(route) => match route.ncm_route() {
                Some(route) if route.kind == crate::online::data::CollectionKind::Playlist => {
                    Some(SidebarSelection::Playlist(PlaylistKey::Online(route.id)))
                }
                Some(_) => self.sidebar_item().map(SidebarSelection::Navigation),
                None => None,
            },
            _ => self.sidebar_item().map(SidebarSelection::Navigation),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Daily,
    Library,
    Collections,
    Statistics,
    Liked,
    Favorites,
    Cloud,
    Downloads,
    MediaSources,
    Recent,
    Search,
    Online,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistKey {
    Local(String),
    Online(u64),
}

impl PlaylistKey {
    pub fn route_key(&self) -> String {
        match self {
            Self::Local(id) => format!("/collection/local/playlist/{id}"),
            Self::Online(id) => format!("/collection/netease/playlist/{id}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarSelection {
    Navigation(SidebarItem),
    Playlist(PlaylistKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SidebarItem {
    Home,
    Library,
    Artists,
    Albums,
    Folders,
    Statistics,
    Liked,
    Favorites,
    Cloud,
    Downloads,
    MediaSources,
    Recent,
}

impl SidebarItem {
    pub const ORDERED: [Self; 12] = [
        Self::Home,
        Self::Library,
        Self::Artists,
        Self::Albums,
        Self::Folders,
        Self::Statistics,
        Self::Liked,
        Self::Favorites,
        Self::Cloud,
        Self::Downloads,
        Self::MediaSources,
        Self::Recent,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Home => "assets.home",
            Self::Library => "assets.library",
            Self::Artists => "account.artists",
            Self::Albums => "account.albums",
            Self::Folders => "assets.folders",
            Self::Statistics => "assets.stats",
            Self::Liked => "assets.liked_songs",
            Self::Favorites => "assets.favorites",
            Self::Cloud => "assets.my_cloud",
            Self::Downloads => "assets.downloads",
            Self::MediaSources => "assets.media_sources",
            Self::Recent => "assets.play_history",
        }
    }

    pub const fn icon(self) -> crate::assets::Icon {
        match self {
            Self::Home => crate::assets::Icon::Home,
            Self::Library => crate::assets::Icon::Music,
            Self::Artists => crate::assets::Icon::UserRound,
            Self::Albums => crate::assets::Icon::Disc,
            Self::Folders => crate::assets::Icon::Folder,
            Self::Statistics => crate::assets::Icon::Chart,
            Self::Liked => crate::assets::Icon::Heart,
            Self::Favorites => crate::assets::Icon::Star,
            Self::Cloud => crate::assets::Icon::Cloud,
            Self::Downloads => crate::assets::Icon::Download,
            Self::MediaSources => crate::assets::Icon::Library,
            Self::Recent => crate::assets::Icon::History,
        }
    }

    pub const fn route(self) -> Route {
        match self {
            Self::Home => Route::Home,
            Self::Library => Route::Library,
            Self::Artists => Route::Artists,
            Self::Albums => Route::Albums,
            Self::Folders => Route::Folders,
            Self::Statistics => Route::Statistics,
            Self::Liked => Route::Liked,
            Self::Favorites => Route::Favorites,
            Self::Cloud => Route::Cloud,
            Self::Downloads => Route::Downloads,
            Self::MediaSources => Route::MediaSources,
            Self::Recent => Route::Recent,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Home => "/",
            Self::Library => "/library",
            Self::Artists => "/artists/local",
            Self::Albums => "/albums/local",
            Self::Folders => "/folders",
            Self::Statistics => "/stats",
            Self::Liked => "/liked",
            Self::Favorites => "/favorites",
            Self::Cloud => "/cloud",
            Self::Downloads => "/download",
            Self::MediaSources => "/streaming",
            Self::Recent => "/history",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ORDERED.into_iter().find(|item| item.key() == key)
    }

    pub const fn pinned(self) -> bool {
        matches!(self, Self::Home)
    }
}

pub struct Navigate(pub Route);

const HISTORY_LIMIT: usize = 256;

#[derive(Default)]
pub struct History {
    pub current: Route,
    back: std::collections::VecDeque<Route>,
    forward: std::collections::VecDeque<Route>,
}
impl History {
    pub fn push(&mut self, route: Route) -> bool {
        if self.current == route {
            return false;
        }
        // Back/forward moves preserve the total. Only a new navigation can grow it.
        if self.back.len() == HISTORY_LIMIT {
            self.back.pop_front();
        }
        self.back
            .push_back(std::mem::replace(&mut self.current, route));
        self.forward.clear();
        true
    }
    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
    pub fn back(&mut self) -> bool {
        let Some(route) = self.back.pop_back() else {
            return false;
        };
        self.forward
            .push_back(std::mem::replace(&mut self.current, route));
        true
    }
    pub fn forward(&mut self) -> bool {
        let Some(route) = self.forward.pop_back() else {
            return false;
        };
        self.back
            .push_back(std::mem::replace(&mut self.current, route));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_evicts_oldest_route_and_drops_forward_branch() {
        let mut history = History::default();
        for i in 0..=HISTORY_LIMIT {
            assert!(history.push(Route::Artist(i.to_string())));
        }
        for _ in 0..HISTORY_LIMIT {
            assert!(history.back());
        }
        assert!(!history.back());
        assert_eq!(history.current, Route::Artist("0".into()));
        assert!(history.forward());
        assert!(history.push(Route::Albums));
        assert!(!history.can_forward());
    }

    #[test]
    fn search_history_restores_provider_identity() {
        let ncm = Route::Search(
            "query".into(),
            crate::ncm::Kind::Song,
            sumi_application::application::catalog::Provider::Ncm,
        );
        let qq = Route::Search(
            "query".into(),
            crate::ncm::Kind::Song,
            sumi_application::application::catalog::Provider::Qq,
        );
        let mut history = History::default();

        assert!(history.push(ncm.clone()));
        assert!(history.push(qq));
        assert!(history.back());

        assert_eq!(history.current, ncm);
    }

    #[test]
    fn routes_resolve_to_their_sidebar_items() {
        let cases = [
            (Route::Home, Some(SidebarItem::Home)),
            (Route::Daily, Some(SidebarItem::Home)),
            (Route::Library, Some(SidebarItem::Library)),
            (Route::Artists, Some(SidebarItem::Artists)),
            (Route::Artist("A".into()), Some(SidebarItem::Artists)),
            (Route::ArtistAlbums("A".into()), Some(SidebarItem::Artists)),
            (Route::Albums, Some(SidebarItem::Albums)),
            (Route::Album("A".into()), Some(SidebarItem::Albums)),
            (Route::Folders, Some(SidebarItem::Folders)),
            (Route::Statistics, Some(SidebarItem::Statistics)),
            (Route::Liked, Some(SidebarItem::Liked)),
            (Route::Favorites, Some(SidebarItem::Favorites)),
            (Route::Cloud, Some(SidebarItem::Cloud)),
            (Route::Downloads, Some(SidebarItem::Downloads)),
            (Route::MediaSources, Some(SidebarItem::MediaSources)),
            (Route::Recent, Some(SidebarItem::Recent)),
            (Route::Playlist("P".into()), None),
            (
                Route::Search(
                    "query".into(),
                    crate::ncm::Kind::Song,
                    sumi_application::application::catalog::Provider::Ncm,
                ),
                Some(SidebarItem::Home),
            ),
            (
                Route::ncm_collection(crate::online::data::DetailRoute {
                    kind: crate::online::data::CollectionKind::Album,
                    id: 1,
                    albums: false,
                }),
                Some(SidebarItem::Library),
            ),
            (
                Route::ncm_collection(crate::online::data::DetailRoute {
                    kind: crate::online::data::CollectionKind::Artist,
                    id: 1,
                    albums: false,
                }),
                Some(SidebarItem::Home),
            ),
            (
                Route::ncm_collection(crate::online::data::DetailRoute {
                    kind: crate::online::data::CollectionKind::Playlist,
                    id: 1,
                    albums: false,
                }),
                Some(SidebarItem::Home),
            ),
        ];

        for (route, expected) in cases {
            assert_eq!(route.sidebar_item(), expected, "{route:?}");
        }
    }

    #[test]
    fn sidebar_selection_keeps_playlist_identity_without_storing_routes() {
        assert_eq!(
            Route::Playlist("local-id".into()).sidebar_selection(),
            Some(SidebarSelection::Playlist(PlaylistKey::Local(
                "local-id".into()
            )))
        );
        assert_eq!(
            Route::ncm_collection(crate::online::data::DetailRoute {
                kind: crate::online::data::CollectionKind::Playlist,
                id: 42,
                albums: false,
            })
            .sidebar_selection(),
            Some(SidebarSelection::Playlist(PlaylistKey::Online(42)))
        );
        assert_eq!(
            Route::Album("album".into()).sidebar_selection(),
            Some(SidebarSelection::Navigation(SidebarItem::Albums))
        );
    }

    #[test]
    fn routes_resolve_to_their_content_pages() {
        let cases = [
            (Route::Home, Page::Home),
            (Route::Daily, Page::Daily),
            (Route::Library, Page::Library),
            (Route::Artists, Page::Collections),
            (Route::Albums, Page::Collections),
            (Route::Folders, Page::Library),
            (Route::Statistics, Page::Statistics),
            (Route::Liked, Page::Liked),
            (Route::Favorites, Page::Favorites),
            (Route::Cloud, Page::Cloud),
            (Route::Downloads, Page::Downloads),
            (Route::MediaSources, Page::MediaSources),
            (Route::Recent, Page::Recent),
            (Route::Artist("A".into()), Page::Library),
            (Route::ArtistAlbums("A".into()), Page::Library),
            (Route::Album("A".into()), Page::Library),
            (Route::Playlist("P".into()), Page::Library),
            (
                Route::Search(
                    "query".into(),
                    crate::ncm::Kind::Song,
                    sumi_application::application::catalog::Provider::Ncm,
                ),
                Page::Search,
            ),
            (
                Route::ncm_collection(crate::online::data::DetailRoute {
                    kind: crate::online::data::CollectionKind::Playlist,
                    id: 1,
                    albums: false,
                }),
                Page::Online,
            ),
        ];

        for (route, expected) in cases {
            assert_eq!(route.page(), expected, "{route:?}");
        }
    }

    #[test]
    fn sidebar_items_round_trip_to_their_primary_routes() {
        for item in SidebarItem::ORDERED {
            assert_eq!(item.route().sidebar_item(), Some(item));
        }
    }

    #[test]
    fn branching_navigation_discards_only_the_forward_stack() {
        let mut history = History::default();
        assert!(!history.back());
        assert!(history.push(Route::Albums));
        assert!(history.push(Route::Album("夜".into())));
        assert!(!history.push(Route::Album("夜".into())));
        assert!(history.back());
        assert_eq!(history.current, Route::Albums);
        assert!(history.forward());
        assert!(history.back());
        assert!(history.push(Route::Artists));
        assert!(!history.forward());
        assert!(history.back());
        assert_eq!(history.current, Route::Albums);
    }
    #[test]
    fn album_return_restores_the_artist_album_tab() {
        let mut history = History::default();
        history.push(Route::Artist("A".into()));
        history.push(Route::ArtistAlbums("A".into()));
        history.push(Route::Album("Night".into()));
        assert!(history.back());
        assert_eq!(history.current, Route::ArtistAlbums("A".into()));
        assert!(history.back());
        assert_eq!(history.current, Route::Artist("A".into()));
    }
}

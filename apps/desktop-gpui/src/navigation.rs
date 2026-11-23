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
    Search(String, crate::ncm::Kind),
    Online(crate::online::data::DetailRoute),
}

#[cfg(all(windows, feature = "native-probe"))]
#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProbeRoute {
    Home,
    Daily,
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
    FixtureArtist,
    FixtureArtistAlbums,
    FixtureAlbum,
    Search,
    OnlineArtist,
    OnlinePlaylist,
    OnlineAlbum,
}

#[cfg(all(windows, feature = "native-probe"))]
impl From<ProbeRoute> for Route {
    fn from(route: ProbeRoute) -> Self {
        match route {
            ProbeRoute::Home => Self::Home,
            ProbeRoute::Daily => Self::Daily,
            ProbeRoute::Library => Self::Library,
            ProbeRoute::Artists => Self::Artists,
            ProbeRoute::Albums => Self::Albums,
            ProbeRoute::Folders => Self::Folders,
            ProbeRoute::Statistics => Self::Statistics,
            ProbeRoute::Liked => Self::Liked,
            ProbeRoute::Favorites => Self::Favorites,
            ProbeRoute::Cloud => Self::Cloud,
            ProbeRoute::Downloads => Self::Downloads,
            ProbeRoute::MediaSources => Self::MediaSources,
            ProbeRoute::Recent => Self::Recent,
            ProbeRoute::FixtureArtist => Self::Artist("林雨声".into()),
            ProbeRoute::FixtureArtistAlbums => Self::ArtistAlbums("林雨声".into()),
            ProbeRoute::FixtureAlbum => Self::Album("夜行手记".into()),
            ProbeRoute::Search => Self::Search("林雨声".into(), crate::ncm::Kind::Song),
            ProbeRoute::OnlineArtist => Self::Online(crate::online::data::DetailRoute::new(
                crate::online::data::CollectionKind::Artist,
                1,
            )),
            ProbeRoute::OnlinePlaylist => Self::Online(crate::online::data::DetailRoute::new(
                crate::online::data::CollectionKind::Playlist,
                78,
            )),
            ProbeRoute::OnlineAlbum => Self::Online(crate::online::data::DetailRoute::new(
                crate::online::data::CollectionKind::Album,
                801,
            )),
        }
    }
}

impl Route {
    pub fn sidebar_index(&self) -> usize {
        match self {
            Self::Home | Self::Daily => 0,
            Self::Library => 1,
            Self::Artists | Self::Artist(_) | Self::ArtistAlbums(_) => 2,
            Self::Albums | Self::Album(_) => 3,
            Self::Folders => 4,
            Self::Statistics => 5,
            Self::Liked => 6,
            Self::Favorites => 7,
            Self::Cloud => 8,
            Self::Downloads => 11,
            Self::MediaSources => 9,
            Self::Recent => 10,
            Self::Playlist(_) => usize::MAX,
            Self::Search(..) => 0,
            Self::Online(route) => match route.kind {
                crate::online::data::CollectionKind::Album => 1,
                crate::online::data::CollectionKind::Artist
                | crate::online::data::CollectionKind::Playlist => 0,
            },
        }
    }
}

pub struct Navigate(pub Route);

#[derive(Default)]
pub struct History {
    pub current: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
}
impl History {
    pub fn push(&mut self, route: Route) -> bool {
        if self.current == route {
            return false;
        }
        self.back.push(std::mem::replace(&mut self.current, route));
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
        let Some(route) = self.back.pop() else {
            return false;
        };
        self.forward
            .push(std::mem::replace(&mut self.current, route));
        true
    }
    pub fn forward(&mut self) -> bool {
        let Some(route) = self.forward.pop() else {
            return false;
        };
        self.back.push(std::mem::replace(&mut self.current, route));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

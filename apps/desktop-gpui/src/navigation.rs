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

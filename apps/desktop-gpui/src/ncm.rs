//! Normalize provider payloads once, before they reach native view code.
pub use browse::Id;
use lyne_app::{TrackId, application::ncm::browse};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Song,
    Album,
    Artist,
    Playlist,
}
impl Kind {
    pub const ALL: [Self; 4] = [Self::Song, Self::Album, Self::Artist, Self::Playlist];
    pub fn label(self) -> &'static str {
        match self {
            Self::Song => crate::tr!("ncm.songs"),
            Self::Album => crate::tr!("account.albums"),
            Self::Artist => crate::tr!("assets.artists"),
            Self::Playlist => crate::tr!("account.playlists"),
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Song => "assets.tracks",
            Self::Album => "account.albums",
            Self::Artist => "account.artists",
            Self::Playlist => "account.play_queue",
        }
    }
    pub fn code(self) -> u32 {
        match self {
            Self::Song => 1,
            Self::Album => 10,
            Self::Artist => 100,
            Self::Playlist => 1000,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: Id,
    pub kind: Kind,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<String>,
    pub duration: f64,
    pub quality: Option<String>,
    pub download_max_level: Option<String>,
    pub vip: bool,
    pub cloud: bool,
    pub alias: String,
    pub artists: Vec<(u64, String)>,
    pub album_id: Option<u64>,
    pub track_count: Option<u64>,
}
impl Entry {
    pub fn queue_track(&self) -> browse::Entry {
        browse::Entry {
            id: self.id,
            kind: self.kind.into(),
            name: self.name.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            cover: self.cover.clone(),
            duration: self.duration,
            quality: self.quality.clone(),
            download_max_level: self.download_max_level.clone(),
            vip: self.vip,
            cloud: self.cloud,
            alias: self.alias.clone(),
            artists: self.artists.clone(),
            album_id: self.album_id,
            track_count: self.track_count,
        }
    }
    /// Element key; equal for equal identities within one list.
    pub fn key(&self) -> u64 {
        match self.id {
            Id::Track(id) => track_key(id),
            Id::Collection(id) => id,
        }
    }
    pub fn subtitle(&self) -> String {
        [self.artist.as_str(), self.album.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

pub fn track_key(id: TrackId) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    id.ncm().unwrap_or_else(|| {
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        hasher.finish()
    })
}

impl From<Kind> for browse::Kind {
    fn from(value: Kind) -> Self {
        match value {
            Kind::Song => Self::Song,
            Kind::Album => Self::Album,
            Kind::Artist => Self::Artist,
            Kind::Playlist => Self::Playlist,
        }
    }
}
impl From<browse::Kind> for Kind {
    fn from(value: browse::Kind) -> Self {
        match value {
            browse::Kind::Song => Self::Song,
            browse::Kind::Album => Self::Album,
            browse::Kind::Artist => Self::Artist,
            browse::Kind::Playlist => Self::Playlist,
        }
    }
}
impl From<browse::Entry> for Entry {
    fn from(value: browse::Entry) -> Self {
        Self {
            id: value.id,
            kind: value.kind.into(),
            name: value.name,
            artist: value.artist,
            album: value.album,
            cover: value.cover,
            duration: value.duration,
            quality: value.quality,
            download_max_level: value.download_max_level,
            vip: value.vip,
            cloud: value.cloud,
            alias: value.alias,
            artists: value.artists,
            album_id: value.album_id,
            track_count: value.track_count,
        }
    }
}
pub use browse::HotWord;
pub struct Page {
    pub items: Vec<Entry>,
    pub more: bool,
    pub next_offset: usize,
}
impl From<browse::Page> for Page {
    fn from(value: browse::Page) -> Self {
        Self {
            items: value.items.into_iter().map(Into::into).collect(),
            more: value.more,
            next_offset: value.next_offset,
        }
    }
}

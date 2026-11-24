//! UI presentation helpers for NetEase Cloud Music browse data.
use sumi_app::TrackId;
pub use sumi_app::application::ncm::browse::{Entry, HotWord, Id, Kind, Page};

pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Song => crate::tr!("ncm.songs"),
        Kind::Album => crate::tr!("account.albums"),
        Kind::Artist => crate::tr!("assets.artists"),
        Kind::Playlist => crate::tr!("account.playlists"),
    }
}

pub fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Song => "assets.tracks",
        Kind::Album => "account.albums",
        Kind::Artist => "account.artists",
        Kind::Playlist => "account.play_queue",
    }
}

/// Stable element key for an entry identity.
pub fn entry_key(entry: &Entry) -> u64 {
    match entry.id {
        Id::Track(id) => track_key(id),
        Id::Collection(id) => id,
    }
}

pub fn entry_subtitle(entry: &Entry) -> String {
    [entry.artist.as_str(), entry.album.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn track_key(id: TrackId) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    id.ncm().unwrap_or_else(|| {
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        hasher.finish()
    })
}

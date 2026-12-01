//! UI presentation helpers for NetEase Cloud Music browse data.
use sumi_application::TrackId;
pub use sumi_application::application::ncm::browse::{HotWord, Kind};

pub const fn kind_icon(kind: Kind) -> crate::assets::Icon {
    match kind {
        Kind::Song => crate::assets::Icon::Music,
        Kind::Album => crate::assets::Icon::Disc,
        Kind::Artist => crate::assets::Icon::UserRound,
        Kind::Playlist => crate::assets::Icon::ListMusic,
    }
}

pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Song => crate::tr!("ncm.songs"),
        Kind::Album => crate::tr!("account.albums"),
        Kind::Artist => crate::tr!("assets.artists"),
        Kind::Playlist => crate::tr!("account.playlists"),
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

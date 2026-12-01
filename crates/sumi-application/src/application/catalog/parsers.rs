//! Provider catalog parsers separated by payload owner.

pub(super) mod common;
pub(super) mod kugou;
pub(super) mod qq;

pub(super) use common::{normalize_provider_text, read_count, secure_url};
pub(super) use kugou::{
    kugou_cover, parse_kugou_page, read_kugou_playlist_track, read_kugou_resource_track,
};
pub(super) use qq::{parse_qq_page, qq_album_cover, read_qq_playlist_track, read_qq_track};

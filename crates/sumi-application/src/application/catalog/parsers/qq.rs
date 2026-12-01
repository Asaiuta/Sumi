//! QQ Music catalog payload parsing.

use super::super::{
    pagination::ParsedCatalogPage,
    types::{CatalogCollection, CatalogTrack},
    CatalogEntry, CatalogError, CatalogKind, CatalogPage, CatalogPageRequest, CollectionId,
    CollectionKind, CollectionReference, Provider,
};
use super::common::{
    ensure_raw_page_budget, first_count, first_native_id, first_number, first_text,
    has_positive_size, normalize_provider_text, push_unique, read_artist_references, read_count,
    read_nonnegative_number, related_reference, secure_url, split_artist_text,
};
use crate::{track_metadata::ProviderTrackMetadata, TrackId};
use serde_json::Value;
use std::collections::HashSet;

pub(in crate::application::catalog) fn parse_qq_page(
    request: CatalogPageRequest,
    payload: &Value,
) -> Result<CatalogPage, CatalogError> {
    if request.query().provider() != Provider::Qq {
        return Err(CatalogError::EntryIdentityMismatch);
    }
    let kind = request.query().kind();
    let body = payload
        .get("body")
        .and_then(Value::as_object)
        .ok_or(CatalogError::UnexpectedResponseShape)?;
    let field = match kind {
        CatalogKind::Track => "item_song",
        CatalogKind::Album => "item_album",
        CatalogKind::Artist => "singer",
        CatalogKind::Playlist => "item_songlist",
    };
    let rows = body
        .get(field)
        .and_then(Value::as_array)
        .ok_or(CatalogError::UnexpectedResponseShape)?;
    ensure_raw_page_budget(rows.len())?;

    let total = payload
        .get("meta")
        .and_then(|meta| read_count(meta.get("sum")));
    let mut entries = Vec::with_capacity(rows.len());
    let mut rejected_count = 0;
    let mut seen = HashSet::with_capacity(rows.len());
    let entry_limit = request.query().normalized_page_size_limit();

    for row in rows {
        let entry = match kind {
            CatalogKind::Track => read_qq_track(row).map(CatalogEntry::Track),
            CatalogKind::Album | CatalogKind::Artist | CatalogKind::Playlist => {
                read_qq_collection(kind, row).map(CatalogEntry::Collection)
            }
        };
        push_unique(
            entry,
            &mut entries,
            &mut seen,
            &mut rejected_count,
            entry_limit,
        )?;
    }

    request.finish(ParsedCatalogPage::new(
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}
pub(in crate::application::catalog) fn read_qq_track(value: &Value) -> Option<CatalogTrack> {
    let mid = first_native_id(value, &["mid", "songmid"])?;
    let title = first_text(value, &["title", "name", "songname"]).unwrap_or_default();
    let album_value = value.get("album");
    let album_name = album_value
        .and_then(|album| first_text(album, &["name", "title"]))
        .or_else(|| first_text(value, &["albumname"]));
    let album_mid = album_value
        .and_then(|album| first_native_id(album, &["mid", "pmid"]))
        .or_else(|| first_native_id(value, &["albummid"]));
    let album_id = album_value
        .and_then(|album| first_native_id(album, &["mid", "albummid"]))
        .or_else(|| first_native_id(value, &["albummid"]));
    let numeric_song_id = first_native_id(value, &["id", "songid"]);
    read_qq_track_with_fields(
        value,
        mid,
        title,
        album_name,
        album_mid,
        album_id,
        numeric_song_id,
    )
}
pub(in crate::application::catalog) fn read_qq_playlist_track(
    value: &Value,
) -> Option<CatalogTrack> {
    let mid = first_native_id(value, &["songmid"])?;
    value.get("songname")?;
    let title = first_text(value, &["songname"])
        .map(|text| normalize_provider_text(&text))
        .unwrap_or_default();
    let album_name = first_text(value, &["albumname"]).map(|text| normalize_provider_text(&text));
    let album_mid = first_native_id(value, &["albummid"]);
    let numeric_song_id = first_native_id(value, &["songid"]);
    read_qq_track_with_fields(
        value,
        mid.clone(),
        title,
        album_name,
        album_mid.clone(),
        album_mid,
        numeric_song_id,
    )
}
fn read_qq_track_with_fields(
    value: &Value,
    mid: String,
    title: String,
    album_name: Option<String>,
    picture_mid: Option<String>,
    album_native_id: Option<String>,
    numeric_song_id: Option<String>,
) -> Option<CatalogTrack> {
    let id = TrackId::from_parts("qq", &mid)?;
    let artists = read_qq_artists(value.get("singer"));
    let album_id = album_native_id.and_then(|native_id| {
        CollectionId::new(Provider::Qq, CollectionKind::Album, native_id).ok()
    });
    let album = related_reference(album_id, album_name);
    let duration_secs = value
        .get("interval")
        .and_then(read_nonnegative_number)
        .or_else(|| {
            value
                .get("duration")
                .and_then(read_nonnegative_number)
                .map(|milliseconds| milliseconds / 1000.0)
        });
    let file = value.get("file");
    let quality_label = qq_quality_label(value, duration_secs);

    Some(CatalogTrack {
        ncm: None,
        id,
        title,
        artists,
        album,
        artwork_url: first_text(value, &["cover", "pic"])
            .map(secure_url)
            .or_else(|| picture_mid.map(|mid| qq_album_cover(&mid))),
        duration_secs,
        quality_label,
        provider_metadata: ProviderTrackMetadata::Qq {
            numeric_song_id,
            media_mid: file
                .and_then(|file| first_text(file, &["media_mid"]))
                .or_else(|| first_text(value, &["strMediaMid"])),
        },
    })
}
fn read_qq_collection(kind: CatalogKind, value: &Value) -> Option<CatalogCollection> {
    let collection_kind = kind.collection_kind()?;
    let (id_fields, title_fields, cover_fields, count_fields) = match kind {
        CatalogKind::Album => (
            &["albummid", "id"][..],
            &["name", "title"][..],
            &["pic"][..],
            &["song_num"][..],
        ),
        CatalogKind::Artist => (
            &["singerMID", "singerID"][..],
            &["singerName"][..],
            &["singerPic", "iconurl"][..],
            &["songNum"][..],
        ),
        CatalogKind::Playlist => (
            &["dissid"][..],
            &["dissname"][..],
            &["logo", "layer_url"][..],
            &["songnum"][..],
        ),
        CatalogKind::Track => return None,
    };
    let native_id = first_native_id(value, id_fields)?;
    let id = CollectionId::new(Provider::Qq, collection_kind, native_id).ok()?;
    let related_artists = match kind {
        CatalogKind::Album => {
            let listed =
                read_artist_references(Provider::Qq, value.get("singer_list"), &["mid"], &["name"]);
            if listed.is_empty() {
                split_artist_text(value.get("singer"))
            } else {
                listed
            }
        }
        CatalogKind::Artist | CatalogKind::Playlist | CatalogKind::Track => Vec::new(),
    };
    let album_count = (kind == CatalogKind::Artist)
        .then(|| {
            first_count(
                value,
                &["albumNum", "album_num", "albumCount", "album_count"],
            )
        })
        .flatten();

    Some(CatalogCollection {
        id,
        title: first_text(value, title_fields).unwrap_or_default(),
        related_artists,
        artwork_url: first_text(value, cover_fields).map(secure_url),
        track_count: first_count(value, count_fields),
        album_count,
    })
}
fn read_qq_artists(value: Option<&Value>) -> Vec<CollectionReference> {
    read_artist_references(Provider::Qq, value, &["mid", "id"], &["name"])
}
fn qq_quality_label(value: &Value, duration_secs: Option<f64>) -> Option<String> {
    let file = value.get("file").unwrap_or(value);
    if file
        .get("size_hires")
        .and_then(read_nonnegative_number)
        .is_some_and(|size| size > 0.0)
        || file
            .get("size_new")
            .and_then(Value::as_array)
            .and_then(|sizes| sizes.first())
            .and_then(read_nonnegative_number)
            .is_some_and(|size| size > 0.0)
    {
        Some("Hi-Res".into())
    } else if has_positive_size(file, &["size_flac", "size_ape", "sizeflac"]) {
        Some("Lossless".into())
    } else if has_positive_size(file, &["size_320mp3", "size320"]) {
        Some("HQ".into())
    } else if let Some(size) = first_number(file, &["size_192ogg"]).filter(|size| *size > 0.0) {
        let bit_rate = duration_secs
            .filter(|duration| *duration > 0.0)
            .map_or(0.0, |duration| size * 8.0 / duration);
        Some(if bit_rate >= 192_000.0 { "SQ" } else { "LQ" }.into())
    } else if has_positive_size(file, &["size_128mp3", "size128"]) {
        Some("LQ".into())
    } else {
        None
    }
}
pub(in crate::application::catalog) fn qq_album_cover(mid: &str) -> String {
    format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{mid}.jpg")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::catalog::CatalogQuery;
    use serde_json::json;

    fn query(provider: Provider, kind: CatalogKind) -> CatalogQuery {
        CatalogQuery::new(provider, kind, "fixture", 50, 1, None).unwrap()
    }

    #[test]
    fn qq_parser_preserves_case_sensitive_songmid_and_normalizes_duration() {
        let payload = json!({
            "meta": { "sum": 90 },
            "body": {
                "item_song": [
                    {
                        "id": 42,
                        "mid": "001qvvgF38HVc4",
                        "title": "Needle",
                        "interval": 180,
                        "singer": [{ "name": "Singer without id" }],
                        "album": { "mid": "001AlbumMid", "name": "Album" },
                        "file": { "media_mid": "media-42" }
                    },
                    {
                        "mid": "001QVVGF38HVC4",
                        "name": "Millisecond duration",
                        "duration": 205500
                    },
                    { "mid": "short", "title": "Invalid identity" }
                ]
            }
        });
        let parsed = parse_qq_page(
            query(Provider::Qq, CatalogKind::Track).first_page(),
            &payload,
        )
        .unwrap();
        assert_eq!(parsed.raw_item_count, 3);
        assert_eq!(parsed.rejected_count, 1);
        assert_eq!(parsed.entries.len(), 2);
        let CatalogEntry::Track(first) = &parsed.entries[0] else {
            panic!("expected a track")
        };
        assert_eq!(first.id, TrackId::Qq(*b"001qvvgF38HVc4"));
        assert_eq!(first.duration_secs, Some(180.0));
        assert_eq!(first.artists[0].name, "Singer without id");
        assert_eq!(first.artists[0].id, None);
        assert_eq!(
            first
                .album
                .as_ref()
                .unwrap()
                .id
                .as_ref()
                .unwrap()
                .native_id(),
            "001AlbumMid"
        );
        assert_eq!(
            first.artwork_url.as_deref(),
            Some("https://y.gtimg.cn/music/photo_new/T002R300x300M000001AlbumMid.jpg")
        );
        assert_eq!(
            first.provider_metadata,
            ProviderTrackMetadata::Qq {
                numeric_song_id: Some("42".to_string()),
                media_mid: Some("media-42".to_string()),
            }
        );
        let CatalogEntry::Track(second) = &parsed.entries[1] else {
            panic!("expected a track")
        };
        assert_eq!(second.duration_secs, Some(205.5));
        assert_ne!(first.id, second.id);
    }

    #[test]
    fn qq_quality_label_uses_the_highest_positive_reported_file_size() {
        let payload = json!({
            "body": { "item_song": [
                { "mid": "00000000000001", "file": { "size_new": [100], "size_flac": 200 } },
                { "mid": "00000000000002", "file": { "size_flac": 200, "size_320mp3": 300 } },
                { "mid": "00000000000003", "file": { "size_320mp3": 300, "size_192ogg": 400 } },
                { "mid": "00000000000004", "interval": 180, "file": { "size_192ogg": 4320000, "size_128mp3": 500 } },
                { "mid": "00000000000005", "file": { "size_128mp3": 500 } },
                { "mid": "00000000000006", "file": { "size_hires": 0, "size_new": [0] } }
            ] }
        });

        let page = parse_qq_page(
            query(Provider::Qq, CatalogKind::Track).first_page(),
            &payload,
        )
        .unwrap();
        let labels = page
            .entries
            .iter()
            .map(|entry| {
                let CatalogEntry::Track(track) = entry else {
                    panic!("expected a track")
                };
                track.quality_label.as_deref()
            })
            .collect::<Vec<_>>();

        assert_eq!(
            labels,
            [
                Some("Hi-Res"),
                Some("Lossless"),
                Some("HQ"),
                Some("SQ"),
                Some("LQ"),
                None
            ]
        );
    }

    #[test]
    fn qq_playlist_parser_keeps_endpoint_specific_field_precedence() {
        let row = json!({
            "mid": "generic-mid",
            "songmid": "playMID1234567",
            "title": "generic title",
            "songname": "playlist title",
            "id": 10,
            "songid": 11,
            "album": {"mid": "generic-album", "name": "generic album"},
            "albummid": "playlist-album",
            "albumname": "playlist album"
        });
        let track = read_qq_playlist_track(&row).unwrap();
        assert_eq!(track.id.local(), "playMID1234567");
        assert_eq!(track.title, "playlist title");
        assert_eq!(track.album.as_ref().unwrap().name, "playlist album");
        assert_eq!(
            track
                .album
                .as_ref()
                .unwrap()
                .id
                .as_ref()
                .unwrap()
                .native_id(),
            "playlist-album"
        );
        assert!(
            read_qq_playlist_track(&json!({"mid": "generic-mid", "songname": "Song"})).is_none()
        );
        assert!(read_qq_playlist_track(&json!({"songmid": "playMID1234567"})).is_none());
    }

    #[test]
    fn qq_playlist_quality_aliases_are_read_from_top_level_fields() {
        let rows = [
            json!({"mid": "00000000000001", "size128": 128}),
            json!({"mid": "00000000000002", "size320": 320}),
            json!({"mid": "00000000000003", "sizeflac": 512}),
        ];
        let labels = rows
            .iter()
            .map(|row| read_qq_track(row).unwrap().quality_label)
            .collect::<Vec<_>>();

        assert_eq!(
            labels,
            [
                Some("LQ".into()),
                Some("HQ".into()),
                Some("Lossless".into())
            ]
        );
    }

    #[test]
    fn qq_artist_identity_uses_mid_and_retains_provider_category() {
        let parsed = parse_qq_page(
            query(Provider::Qq, CatalogKind::Artist).first_page(),
            &json!({
                "meta": { "sum": 75 },
                "body": { "singer": [{
                    "singerMID": "AbCdEF01234567",
                    "singerName": "Artist",
                    "songNum": 16,
                    "albumNum": 5
                }] }
            }),
        )
        .unwrap();
        let CatalogEntry::Collection(entry) = &parsed.entries[0] else {
            panic!("expected a collection")
        };
        assert_eq!(entry.id.provider(), Provider::Qq);
        assert_eq!(entry.id.kind(), CollectionKind::Artist);
        assert_eq!(entry.id.native_id(), "AbCdEF01234567");
        assert_eq!(entry.track_count, Some(16));
        assert_eq!(entry.album_count, Some(5));
    }
}

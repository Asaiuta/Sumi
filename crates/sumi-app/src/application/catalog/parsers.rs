//! Offline response normalizers. Test payloads here are local contract fixtures,
//! not evidence of a live provider response.

use super::{
    pagination::ParsedCatalogPage,
    types::{CatalogCollection, CatalogTrack, ProviderTrackMetadata},
    CatalogEntry, CatalogError, CatalogKind, CatalogPage, CatalogPageRequest, CollectionId,
    CollectionKind, CollectionReference, KugouQuality, KugouQualityHash, Provider,
};
use crate::TrackId;
use serde_json::Value;
use std::collections::HashSet;

pub fn parse_qq_page(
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

pub fn parse_kugou_page(
    request: CatalogPageRequest,
    payload: &Value,
) -> Result<CatalogPage, CatalogError> {
    if request.query().provider() != Provider::Kugou {
        return Err(CatalogError::EntryIdentityMismatch);
    }
    let kind = request.query().kind();
    let data = payload
        .get("data")
        .and_then(Value::as_object)
        .ok_or(CatalogError::UnexpectedResponseShape)?;
    let rows = match kind {
        CatalogKind::Track => data.get("info").or_else(|| data.get("lists")),
        CatalogKind::Album | CatalogKind::Artist | CatalogKind::Playlist => {
            data.get("lists").or_else(|| data.get("info"))
        }
    }
    .and_then(Value::as_array)
    .ok_or(CatalogError::UnexpectedResponseShape)?;
    ensure_raw_page_budget(rows.len())?;

    let total = read_count(data.get("total"));
    let mut entries = Vec::with_capacity(rows.len());
    let mut rejected_count = 0;
    let mut seen = HashSet::with_capacity(rows.len());
    let mut candidate_count = 0;
    let candidate_limit = request.query().normalized_page_size_limit();

    for row in rows {
        charge_candidate(&mut candidate_count, candidate_limit)?;
        match kind {
            CatalogKind::Track => {
                let group_field = if row.get("group").is_some() {
                    "group"
                } else {
                    "Grp"
                };
                push_unique(
                    read_kugou_track(row).map(CatalogEntry::Track),
                    &mut entries,
                    &mut seen,
                    &mut rejected_count,
                    candidate_limit,
                )?;
                if let Some(group) = row.get(group_field).and_then(Value::as_array) {
                    for child in group {
                        charge_candidate(&mut candidate_count, candidate_limit)?;
                        push_unique(
                            read_kugou_track(child).map(CatalogEntry::Track),
                            &mut entries,
                            &mut seen,
                            &mut rejected_count,
                            candidate_limit,
                        )?;
                    }
                }
            }
            CatalogKind::Album | CatalogKind::Artist | CatalogKind::Playlist => {
                push_unique(
                    read_kugou_collection(kind, row).map(CatalogEntry::Collection),
                    &mut entries,
                    &mut seen,
                    &mut rejected_count,
                    candidate_limit,
                )?;
            }
        }
    }

    request.finish(ParsedCatalogPage::new(
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}

fn ensure_raw_page_budget(count: usize) -> Result<(), CatalogError> {
    if count > super::types::MAX_NORMALIZED_PAGE_SIZE {
        Err(CatalogError::PageTooLarge)
    } else {
        Ok(())
    }
}

fn charge_candidate(count: &mut usize, limit: usize) -> Result<(), CatalogError> {
    *count += 1;
    if *count > limit {
        Err(CatalogError::PageTooLarge)
    } else {
        Ok(())
    }
}

fn push_unique(
    entry: Option<CatalogEntry>,
    entries: &mut Vec<CatalogEntry>,
    seen: &mut HashSet<super::CatalogId>,
    rejected_count: &mut usize,
    limit: usize,
) -> Result<(), CatalogError> {
    let Some(entry) = entry else {
        *rejected_count += 1;
        return Ok(());
    };
    if !seen.insert(entry.id()) {
        *rejected_count += 1;
        return Ok(());
    }
    if entries.len() == limit {
        return Err(CatalogError::PageTooLarge);
    }
    entries.push(entry);
    Ok(())
}

pub(crate) fn read_qq_track(value: &Value) -> Option<CatalogTrack> {
    let mid = first_native_id(value, &["mid", "songmid"])?;
    let id = TrackId::from_parts("qq", &mid)?;
    let artists = read_qq_artists(value.get("singer"));
    let album_value = value.get("album");
    let album_name = album_value
        .and_then(|album| first_text(album, &["name", "title"]))
        .or_else(|| first_text(value, &["albumname"]));
    let picture_mid = album_value
        .and_then(|album| first_native_id(album, &["mid", "pmid"]))
        .or_else(|| first_native_id(value, &["albummid"]));
    let album_id = album_value
        .and_then(|album| first_native_id(album, &["mid", "albummid"]))
        .or_else(|| first_native_id(value, &["albummid"]))
        .and_then(|native_id| {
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
    let quality_label = qq_quality_label(file, duration_secs);

    Some(CatalogTrack {
        id,
        title: first_text(value, &["title", "name", "songname"]).unwrap_or_default(),
        artists,
        album,
        artwork_url: first_text(value, &["cover", "pic"])
            .map(secure_url)
            .or_else(|| picture_mid.map(|mid| qq_album_cover(&mid))),
        duration_secs,
        quality_label,
        provider_metadata: ProviderTrackMetadata::Qq {
            numeric_song_id: first_native_id(value, &["id", "songid"]),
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

pub(crate) fn read_kugou_track(value: &Value) -> Option<CatalogTrack> {
    let hash = first_native_id(value, &["hash", "FileHash"])?;
    let id = TrackId::from_parts("kugou", &hash)?;
    let artist_rows = value.get("Singers").or_else(|| value.get("singers"));
    let artists = if artist_rows.is_some_and(Value::is_array) {
        read_artist_references(Provider::Kugou, artist_rows, &["id"], &["name"])
    } else {
        split_artist_text(value.get("singername"))
    };
    let album_id_text = first_native_id(value, &["album_id", "AlbumID"]);
    let album_id = album_id_text.as_ref().and_then(|native_id| {
        CollectionId::new(Provider::Kugou, CollectionKind::Album, native_id.clone()).ok()
    });
    let album = related_reference(album_id, first_text(value, &["album_name", "AlbumName"]));
    let duration_secs = first_number(value, &["duration", "Duration"]);

    Some(CatalogTrack {
        id,
        title: first_text(value, &["songname", "filename", "SongName"]).unwrap_or_default(),
        artists,
        album,
        artwork_url: value
            .get("trans_param")
            .and_then(|params| first_text(params, &["union_cover"]))
            .or_else(|| first_text(value, &["cover", "img"]))
            .map(kugou_cover),
        duration_secs,
        quality_label: kugou_quality_label(value),
        provider_metadata: ProviderTrackMetadata::Kugou {
            album_audio_id: first_native_id(
                value,
                &["album_audio_id", "MixSongID", "AlbumAudioId"],
            ),
            album_id: album_id_text,
            quality_hashes: kugou_quality_hashes(value),
        },
    })
}

fn kugou_quality_hashes(value: &Value) -> Vec<KugouQualityHash> {
    [
        (KugouQuality::K128, &["hash"][..]),
        (KugouQuality::K320, &["320hash", "HQFileHash"][..]),
        (KugouQuality::Flac, &["sqhash", "SQFileHash"][..]),
        (
            KugouQuality::Flac24,
            &["hires_hash", "reshash", "ResFileHash"][..],
        ),
    ]
    .into_iter()
    .filter_map(|(quality, fields)| {
        let hash = first_native_id(value, fields)?;
        let TrackId::Kugou(hash) = TrackId::from_parts("kugou", &hash)? else {
            return None;
        };
        Some(KugouQualityHash { quality, hash })
    })
    .collect()
}

fn qq_quality_label(file: Option<&Value>, duration_secs: Option<f64>) -> Option<String> {
    let file = file?;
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
    } else if has_positive_size(file, &["size_flac", "size_ape"]) {
        Some("Lossless".into())
    } else if has_positive_size(file, &["size_320mp3"]) {
        Some("HQ".into())
    } else if let Some(size) = first_number(file, &["size_192ogg"]).filter(|size| *size > 0.0) {
        let bit_rate = duration_secs
            .filter(|duration| *duration > 0.0)
            .map_or(0.0, |duration| size * 8.0 / duration);
        Some(if bit_rate >= 192_000.0 { "SQ" } else { "LQ" }.into())
    } else if has_positive_size(file, &["size_128mp3"]) {
        Some("LQ".into())
    } else {
        None
    }
}

fn kugou_quality_label(value: &Value) -> Option<String> {
    if has_kugou_variant(
        value,
        &["hires_filesize", "resfilesize", "ResFileSize"],
        &["hires_hash", "reshash", "ResFileHash"],
    ) {
        Some("Hi-Res".into())
    } else if has_kugou_variant(
        value,
        &["sqfilesize", "SQFileSize"],
        &["sqhash", "SQFileHash"],
    ) {
        Some("Lossless".into())
    } else if has_kugou_variant(
        value,
        &["320filesize", "HQFileSize"],
        &["320hash", "HQFileHash"],
    ) {
        Some("HQ".into())
    } else if has_kugou_variant(value, &["filesize", "FileSize"], &["hash", "FileHash"]) {
        Some("LQ".into())
    } else {
        None
    }
}

fn has_positive_size(value: &Value, fields: &[&str]) -> bool {
    first_number(value, fields).is_some_and(|size| size > 0.0)
}

fn has_kugou_variant(value: &Value, size_fields: &[&str], hash_fields: &[&str]) -> bool {
    has_positive_size(value, size_fields)
        && first_native_id(value, hash_fields)
            .and_then(|hash| TrackId::from_parts("kugou", &hash))
            .is_some()
}

fn read_kugou_collection(kind: CatalogKind, value: &Value) -> Option<CatalogCollection> {
    let collection_kind = kind.collection_kind()?;
    let (id_fields, title_fields, cover_fields, count_fields) = match kind {
        CatalogKind::Album => (
            &["albumid"][..],
            &["albumname"][..],
            &["img"][..],
            &["songcount"][..],
        ),
        CatalogKind::Artist => (
            &["AuthorId"][..],
            &["AuthorName"][..],
            &["Avatar", "FirstFrameImage"][..],
            &["AudioCount"][..],
        ),
        CatalogKind::Playlist => (
            &["gid", "specialid"][..],
            &["specialname"][..],
            &["img"][..],
            &["song_count"][..],
        ),
        CatalogKind::Track => return None,
    };
    let native_id = first_native_id(value, id_fields)?;
    let id = CollectionId::new(Provider::Kugou, collection_kind, native_id).ok()?;
    let related_artists = if kind == CatalogKind::Album {
        let listed =
            read_artist_references(Provider::Kugou, value.get("singers"), &["id"], &["name"]);
        if listed.is_empty() {
            split_artist_text(value.get("singer"))
        } else {
            listed
        }
    } else {
        Vec::new()
    };
    let album_count = (kind == CatalogKind::Artist)
        .then(|| first_count(value, &["AlbumCount", "album_count", "albumCount"]))
        .flatten();

    Some(CatalogCollection {
        id,
        title: first_text(value, title_fields).unwrap_or_default(),
        related_artists,
        artwork_url: first_text(value, cover_fields).map(kugou_cover),
        track_count: first_count(value, count_fields),
        album_count,
    })
}

fn read_artist_references(
    provider: Provider,
    values: Option<&Value>,
    id_fields: &[&str],
    name_fields: &[&str],
) -> Vec<CollectionReference> {
    values
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let name = first_text(value, name_fields)?;
            let id = first_native_id(value, id_fields).and_then(|native_id| {
                CollectionId::new(provider, CollectionKind::Artist, native_id).ok()
            });
            Some(CollectionReference { id, name })
        })
        .collect()
}

fn split_artist_text(value: Option<&Value>) -> Vec<CollectionReference> {
    let Some(text) = value.and_then(read_text) else {
        return Vec::new();
    };
    text.split(['、', ',', ';', '/', '，', '；'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| CollectionReference {
            id: None,
            // A display name alone is never promoted to a collection identity.
            name: name.to_string(),
        })
        .collect()
}

fn related_reference(
    id: Option<CollectionId>,
    name: Option<String>,
) -> Option<CollectionReference> {
    match (id, name) {
        (Some(id), Some(name)) => Some(CollectionReference { id: Some(id), name }),
        (Some(id), None) => Some(CollectionReference {
            name: id.native_id().to_string(),
            id: Some(id),
        }),
        (None, Some(name)) => Some(CollectionReference { id: None, name }),
        (None, None) => None,
    }
}

fn first_native_id(value: &Value, fields: &[&str]) -> Option<String> {
    fields
        .iter()
        .find_map(|field| value.get(*field).and_then(read_native_id))
}

fn read_native_id(value: &Value) -> Option<String> {
    match value {
        Value::String(value) if !value.trim().is_empty() => Some(value.clone()),
        Value::Number(value) => value.as_u64().map(|value| value.to_string()),
        _ => None,
    }
}

fn first_text(value: &Value, fields: &[&str]) -> Option<String> {
    fields
        .iter()
        .find_map(|field| value.get(*field).and_then(read_text))
}

fn read_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn secure_url(url: String) -> String {
    url.strip_prefix("http://")
        .map(|rest| format!("https://{rest}"))
        .unwrap_or(url)
}

pub(super) fn qq_album_cover(mid: &str) -> String {
    format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{mid}.jpg")
}

pub(super) fn kugou_cover(url: String) -> String {
    secure_url(url.replace("{size}", "300"))
}

fn first_number(value: &Value, fields: &[&str]) -> Option<f64> {
    fields
        .iter()
        .find_map(|field| value.get(*field).and_then(read_nonnegative_number))
}

fn read_nonnegative_number(value: &Value) -> Option<f64> {
    let number = value.as_f64()?;
    (number.is_finite() && number >= 0.0).then_some(number)
}

fn first_count(value: &Value, fields: &[&str]) -> Option<u64> {
    fields
        .iter()
        .find_map(|field| read_count(value.get(*field)))
}

fn read_count(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| {
        value
            .as_str()
            .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|text| text.parse().ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::catalog::{CatalogId, CatalogPosition, CatalogQuery};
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

    #[test]
    fn kugou_artist_identity_keeps_song_and_album_totals() {
        let parsed = parse_kugou_page(
            query(Provider::Kugou, CatalogKind::Artist).first_page(),
            &json!({
                "data": { "total": 1, "info": [{
                    "AuthorId": 420,
                    "AuthorName": "Artist",
                    "AudioCount": 16,
                    "AlbumCount": 5
                }] }
            }),
        )
        .unwrap();
        let CatalogEntry::Collection(entry) = &parsed.entries[0] else {
            panic!("expected a collection")
        };

        assert_eq!(entry.id.kind(), CollectionKind::Artist);
        assert_eq!(entry.id.native_id(), "420");
        assert_eq!(entry.track_count, Some(16));
        assert_eq!(entry.album_count, Some(5));
    }

    #[test]
    fn kugou_parser_deduplicates_group_tracks_without_losing_outer_progress() {
        let payload = json!({
            "data": {
                "total": 45,
                "info": [{
                    "audio_id": 51,
                    "hash": "ABCDEF0123456789ABCDEF0123456789",
                    "songname": "Primary",
                    "singername": "Singer Only",
                    "duration": 201,
                    "group": [
                        {
                            "hash": "abcdef0123456789abcdef0123456789",
                            "songname": "Duplicate"
                        },
                        {
                            "hash": "11111111111111111111111111111111",
                            "songname": "Grouped",
                            "duration": 202
                        },
                        { "songname": "Missing hash" }
                    ]
                }]
            }
        });
        let parsed = parse_kugou_page(
            query(Provider::Kugou, CatalogKind::Track).first_page(),
            &payload,
        )
        .unwrap();
        assert_eq!(parsed.raw_item_count, 1);
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.rejected_count, 2);

        let CatalogEntry::Track(primary) = &parsed.entries[0] else {
            panic!("expected a track")
        };
        assert_eq!(
            primary.id,
            TrackId::Kugou([
                0xab, 0xcd, 0xef, 1, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 1, 0x23, 0x45, 0x67,
                0x89
            ])
        );
        assert_eq!(primary.duration_secs, Some(201.0));
        assert_eq!(primary.artists[0].name, "Singer Only");
        assert_eq!(primary.artists[0].id, None);
        assert_eq!(
            primary.provider_metadata,
            ProviderTrackMetadata::Kugou {
                album_audio_id: None,
                album_id: None,
                quality_hashes: vec![KugouQualityHash {
                    quality: KugouQuality::K128,
                    hash: [
                        0xab, 0xcd, 0xef, 1, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 1, 0x23,
                        0x45, 0x67, 0x89
                    ],
                }],
            }
        );
    }

    #[test]
    fn kugou_quality_label_requires_a_valid_hash_and_positive_variant_size() {
        let payload = json!({
            "data": { "info": [
                {
                    "hash": "00000000000000000000000000000001",
                    "songname": "Hi-Res",
                    "filesize": 100,
                    "hires_filesize": 300,
                    "hires_hash": "00000000000000000000000000000011"
                },
                {
                    "hash": "00000000000000000000000000000002",
                    "songname": "Lossless",
                    "sqfilesize": 300,
                    "sqhash": "00000000000000000000000000000012"
                },
                {
                    "hash": "00000000000000000000000000000003",
                    "songname": "HQ",
                    "320filesize": 300,
                    "320hash": "00000000000000000000000000000013"
                },
                {
                    "hash": "00000000000000000000000000000004",
                    "songname": "LQ",
                    "filesize": 100
                },
                {
                    "FileHash": "00000000000000000000000000000005",
                    "SongName": "Legacy Hi-Res",
                    "ResFileSize": 300,
                    "ResFileHash": "00000000000000000000000000000015"
                },
                {
                    "hash": "00000000000000000000000000000006",
                    "songname": "Variant hash missing",
                    "filesize": 100,
                    "hires_filesize": 300
                }
            ] }
        });

        let page = parse_kugou_page(
            query(Provider::Kugou, CatalogKind::Track).first_page(),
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
                Some("LQ"),
                Some("Hi-Res"),
                Some("LQ")
            ]
        );
    }

    #[test]
    fn kugou_group_expansion_can_exceed_the_ordinary_page_budget_without_changing_progress() {
        let rows = (0..30)
            .map(|index| {
                let primary_hash = format!("{:032X}", index * 2 + 1);
                let grouped_hash = format!("{:032X}", index * 2 + 2);
                json!({
                    "hash": primary_hash,
                    "songname": format!("Primary {index}"),
                    "group": [{
                        "hash": grouped_hash,
                        "songname": format!("Grouped {index}")
                    }]
                })
            })
            .collect::<Vec<_>>();
        let payload = json!({ "data": { "total": 90, "info": rows } });
        let request = query(Provider::Kugou, CatalogKind::Track).first_page();

        let page = parse_kugou_page(request, &payload).unwrap();

        assert_eq!(page.raw_item_count, 30);
        assert_eq!(page.entries.len(), 60);
        assert!(page.continuation.is_some());
    }

    #[test]
    fn kugou_legacy_collection_ids_remain_strings_and_keep_kind() {
        let parsed = parse_kugou_page(
            query(Provider::Kugou, CatalogKind::Album).first_page(),
            &json!({
                "data": { "lists": [{
                    "albumid": "00042",
                    "albumname": "Album",
                    "singer": "Name Only",
                    "songcount": 12
                }] }
            }),
        )
        .unwrap();
        let CatalogEntry::Collection(album) = &parsed.entries[0] else {
            panic!("expected a collection")
        };
        assert_eq!(album.id.native_id(), "00042");
        assert_eq!(album.id.kind(), CollectionKind::Album);
        assert_eq!(album.related_artists[0].name, "Name Only");
        assert_eq!(album.related_artists[0].id, None);
        assert_eq!(album.track_count, Some(12));
    }

    #[test]
    fn collection_identity_keeps_provider_and_kind_in_the_key() {
        let qq_album = CollectionId::new(Provider::Qq, CollectionKind::Album, "same-id").unwrap();
        let qq_artist = CollectionId::new(Provider::Qq, CollectionKind::Artist, "same-id").unwrap();
        let kg_album =
            CollectionId::new(Provider::Kugou, CollectionKind::Album, "same-id").unwrap();
        assert_ne!(qq_album, qq_artist);
        assert_ne!(qq_album, kg_album);
        assert_eq!(
            CollectionId::new(Provider::Ncm, CollectionKind::Album, "0007")
                .unwrap()
                .native_id(),
            "7"
        );
        assert!(CollectionId::new(Provider::Qq, CollectionKind::Album, "x".repeat(257)).is_err());
    }

    #[test]
    fn kugou_cover_template_is_ready_for_display() {
        let parsed = parse_kugou_page(
            query(Provider::Kugou, CatalogKind::Album).first_page(),
            &json!({
                "data": { "lists": [{
                    "albumid": "album-1",
                    "albumname": "Album",
                    "img": "http://images.example/{size}/cover.jpg"
                }] }
            }),
        )
        .unwrap();
        let CatalogEntry::Collection(album) = &parsed.entries[0] else {
            panic!("expected a collection")
        };
        assert_eq!(
            album.artwork_url.as_deref(),
            Some("https://images.example/300/cover.jpg")
        );
    }

    #[test]
    fn kugou_group_expansion_cannot_exceed_page_candidate_budget() {
        let group = (0..100).map(|_| json!({})).collect::<Vec<_>>();
        let payload = json!({
            "data": { "info": [{ "hash": "abcdef0123456789abcdef0123456789", "group": group }] }
        });
        let result = parse_kugou_page(
            query(Provider::Kugou, CatalogKind::Track).first_page(),
            &payload,
        );
        assert_eq!(result, Err(CatalogError::PageTooLarge));
    }

    #[test]
    fn query_kind_and_page_limit_are_stable_input_to_offline_parsers() {
        let query = CatalogQuery::new(
            Provider::Qq,
            CatalogKind::Artist,
            "  artist\nname ",
            50,
            1,
            None,
        )
        .unwrap();
        assert_eq!(query.keywords(), "artist name");
        assert_eq!(query.page_size(), 30);
        assert_eq!(query.first_page().position(), CatalogPosition::Page(1));
        assert!(CollectionId::new(Provider::Ncm, CollectionKind::Album, "0").is_err());
        assert!(CollectionId::new(Provider::Qq, CollectionKind::Artist, " ").is_err());
        let identity = CatalogId::Collection(
            CollectionId::new(Provider::Qq, CollectionKind::Artist, "A").unwrap(),
        );
        assert_eq!(
            identity,
            CatalogId::Collection(
                CollectionId::new(Provider::Qq, CollectionKind::Artist, "A").unwrap()
            )
        );
    }
}

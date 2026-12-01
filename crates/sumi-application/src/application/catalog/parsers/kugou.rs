//! Kugou catalog payload parsing.

use super::super::{
    kugou_variants::{KugouVariant, KugouVariants},
    pagination::ParsedCatalogPage,
    types::{CatalogCollection, CatalogTrack},
    CatalogEntry, CatalogError, CatalogKind, CatalogPage, CatalogPageRequest, CollectionId,
    CollectionKind, CollectionReference, Provider,
};
use super::common::{
    charge_candidate, ensure_raw_page_budget, first_count, first_native_id, first_number,
    first_text, normalize_provider_text, push_unique, read_artist_references, read_count,
    read_native_id, read_text, related_reference, secure_url, split_artist_names,
    split_artist_text,
};
use crate::{
    track_metadata::{KugouQuality, ProviderTrackMetadata},
    TrackId,
};
use serde_json::Value;
use std::collections::HashSet;

pub(in crate::application::catalog) fn parse_kugou_page(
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
pub(super) fn read_kugou_track(value: &Value) -> Option<CatalogTrack> {
    let hash = first_native_id(value, &["hash", "FileHash"])?;
    let id = TrackId::from_parts("kugou", &hash)?;
    let artist_rows = value.get("Singers").or_else(|| value.get("singers"));
    let artists = if artist_rows.is_some_and(Value::is_array) {
        read_artist_references(
            Provider::Kugou,
            artist_rows,
            &["author_id", "id"],
            &["author_name", "name"],
        )
    } else {
        split_artist_text(value.get("singername"))
    };
    let album_id_text = first_native_id(value, &["album_id", "AlbumID"]);
    let album_id = album_id_text.as_ref().and_then(|native_id| {
        CollectionId::new(Provider::Kugou, CollectionKind::Album, native_id.clone()).ok()
    });
    let album = related_reference(album_id, first_text(value, &["album_name", "AlbumName"]));
    let duration_secs = first_number(value, &["duration", "Duration"]);
    let variants = read_kugou_search_variants(value);

    Some(CatalogTrack {
        ncm: None,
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
        quality_label: variants.display_label,
        provider_metadata: ProviderTrackMetadata::Kugou {
            album_audio_id: first_native_id(
                value,
                &["album_audio_id", "MixSongID", "AlbumAudioId"],
            ),
            album_id: album_id_text,
            quality_hashes: variants.hashes,
        },
    })
}
pub(in crate::application::catalog) fn read_kugou_playlist_track(
    value: &Value,
) -> Option<CatalogTrack> {
    let name = first_text(value, &["name"])
        .map(|text| normalize_provider_text(&text))
        .unwrap_or_default();
    let (artist, title) = name
        .split_once(" - ")
        .map_or((String::new(), name.as_str()), |(artist, title)| {
            (artist.to_owned(), title)
        });
    let variants = value.get("relate_goods").and_then(Value::as_array);
    let variant = |level: u64| {
        variants
            .into_iter()
            .flatten()
            .find(|variant| variant.get("level").and_then(Value::as_u64) == Some(level))
    };

    let hash_128 = first_text(value, &["hash"])?;
    let album_id = value
        .get("album_id")
        .and_then(read_native_id)
        .or_else(|| value.pointer("/albuminfo/id").and_then(read_native_id));
    let album_name = value
        .pointer("/albuminfo/name")
        .and_then(|value| value.as_str())
        .map(normalize_provider_text)
        .filter(|text| !text.is_empty());
    let album_id_ref = album_id.as_ref().and_then(|native_id| {
        CollectionId::new(Provider::Kugou, CollectionKind::Album, native_id.clone()).ok()
    });
    let artists = if value.get("singerinfo").is_some_and(Value::is_array) {
        read_artist_references(
            Provider::Kugou,
            value.get("singerinfo"),
            &["author_id", "id"],
            &["author_name", "name"],
        )
    } else {
        split_artist_names(artist)
    };
    let variants = KugouVariants::from_variants(
        [
            (KugouQuality::K128, Some(value)),
            (KugouQuality::K320, variant(4)),
            (KugouQuality::Flac, variant(5)),
            (KugouQuality::Flac24, variant(6)),
        ]
        .into_iter()
        .map(|(quality, row)| KugouVariant {
            quality,
            hash: row.and_then(|row| first_text(row, &["hash"])),
            size_bytes: row.and_then(|row| first_resource_number(row, &["size"])),
        }),
    );

    Some(CatalogTrack {
        ncm: None,
        id: TrackId::from_parts("kugou", &hash_128)?,
        title: title.to_owned(),
        artists,
        album: related_reference(album_id_ref, album_name),
        artwork_url: first_text(value, &["cover"])
            .map(|cover| normalize_provider_text(&cover))
            .map(kugou_cover),
        duration_secs: first_resource_number(value, &["timelen"])
            .map(|milliseconds| milliseconds / 1000.0),
        quality_label: variants.display_label,
        provider_metadata: ProviderTrackMetadata::Kugou {
            album_audio_id: value.get("mixsongid").and_then(read_native_id),
            album_id,
            quality_hashes: variants.hashes,
        },
    })
}
pub(in crate::application::catalog) fn read_kugou_resource_track(
    value: &Value,
    album_metadata: Option<&Value>,
    fallback_artist_id: Option<&str>,
) -> Option<CatalogTrack> {
    let base = value.get("base").unwrap_or(value);
    let audio = value.get("audio_info").unwrap_or(value);
    let album_info = value.get("album_info").unwrap_or(&Value::Null);

    let hash = first_resource_text(audio, &["hash", "hash_128"])?;
    let id = TrackId::from_parts("kugou", &hash)?;
    let variants = KugouVariants::from_variants(
        [
            (
                KugouQuality::K128,
                &["hash", "hash_128"][..],
                &["filesize", "filesize_128"][..],
            ),
            (KugouQuality::K320, &["hash_320"][..], &["filesize_320"][..]),
            (
                KugouQuality::Flac,
                &["hash_flac"][..],
                &["filesize_flac"][..],
            ),
            (
                KugouQuality::Flac24,
                &["hash_high"][..],
                &["filesize_high"][..],
            ),
        ]
        .into_iter()
        .map(|(quality, hash_fields, size_fields)| KugouVariant {
            quality,
            hash: first_resource_text(audio, hash_fields),
            size_bytes: first_resource_number(audio, size_fields),
        }),
    );

    let album_id_text = read_kugou_resource_id(base.get("album_id")).or_else(|| {
        album_metadata.and_then(|metadata| read_kugou_resource_id(metadata.get("album_id")))
    });
    let album_id = album_id_text.as_ref().and_then(|native_id| {
        CollectionId::new(Provider::Kugou, CollectionKind::Album, native_id.clone()).ok()
    });
    let album_reference = related_reference(
        album_id,
        first_resource_text(album_info, &["album_name"]).or_else(|| {
            album_metadata.and_then(|metadata| first_resource_text(metadata, &["album_name"]))
        }),
    );
    let artist_rows = value.get("authors");
    let fallback_artist = || {
        let artist_id = fallback_artist_id?;
        let name = first_text(value, &["author_name"])?;
        Some(vec![CollectionReference {
            id: CollectionId::new(
                Provider::Kugou,
                CollectionKind::Artist,
                artist_id.to_string(),
            )
            .ok(),
            name,
        }])
    };
    let artists = match artist_rows {
        Some(Value::Array(authors)) if !authors.is_empty() => {
            read_kugou_resource_artists(Some(artist_rows.unwrap()))
        }
        Some(Value::Array(_)) | None => fallback_artist().unwrap_or_default(),
        Some(_) if fallback_artist_id.is_some() => fallback_artist().unwrap_or_default(),
        Some(_) => return None,
    };
    let artwork_url = value
        .get("trans_param")
        .and_then(|params| first_text(params, &["union_cover"]))
        .or_else(|| {
            first_resource_text(album_info, &["cover"]).or_else(|| {
                album_metadata
                    .and_then(|metadata| first_resource_text(metadata, &["sizable_cover"]))
            })
        })
        .map(kugou_cover);
    let duration_secs = first_resource_number(
        audio,
        &[
            "timelength_128",
            "timelength",
            "timelength_320",
            "timelength_flac",
            "duration_128",
            "duration",
            "duration_320",
            "duration_flac",
            "duration_high",
        ],
    )
    .map(|milliseconds| milliseconds / 1000.0);

    Some(CatalogTrack {
        ncm: None,
        id,
        title: first_resource_text(base, &["audio_name"]).unwrap_or_default(),
        artists,
        album: album_reference,
        artwork_url,
        duration_secs,
        quality_label: variants.display_label,
        provider_metadata: ProviderTrackMetadata::Kugou {
            album_audio_id: read_kugou_resource_id(base.get("album_audio_id")),
            album_id: album_id_text,
            quality_hashes: variants.hashes,
        },
    })
}
fn read_kugou_resource_artists(values: Option<&Value>) -> Vec<CollectionReference> {
    values
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|artist| {
            let name = artist
                .get("author_name")
                .or_else(|| artist.get("name"))
                .and_then(read_text)?;
            let id = artist
                .get("author_id")
                .or_else(|| artist.get("id"))
                .and_then(read_native_id)
                .and_then(|native_id| {
                    CollectionId::new(Provider::Kugou, CollectionKind::Artist, native_id).ok()
                });
            Some(CollectionReference { id, name })
        })
        .collect()
}
fn first_resource_text(value: &Value, fields: &[&str]) -> Option<String> {
    fields.iter().find_map(|field| {
        value
            .get(*field)
            .and_then(Value::as_str)
            .map(normalize_provider_text)
            .filter(|text| !text.is_empty())
    })
}
fn first_resource_number(value: &Value, fields: &[&str]) -> Option<f64> {
    fields.iter().find_map(|field| {
        value.get(*field).and_then(|value| {
            value
                .as_f64()
                .or_else(|| value.as_str()?.parse::<f64>().ok())
                .filter(|number| number.is_finite() && *number >= 0.0)
        })
    })
}
fn read_kugou_resource_id(value: Option<&Value>) -> Option<String> {
    value.and_then(|value| {
        value
            .as_str()
            .map(str::to_owned)
            .or_else(|| value.as_u64().map(|number| number.to_string()))
    })
}
fn read_kugou_search_variants(value: &Value) -> KugouVariants {
    KugouVariants::from_variants(
        [
            (
                KugouQuality::K128,
                &["hash", "FileHash"][..],
                &["filesize", "FileSize"][..],
            ),
            (
                KugouQuality::K320,
                &["320hash", "HQFileHash"][..],
                &["320filesize", "HQFileSize"][..],
            ),
            (
                KugouQuality::Flac,
                &["sqhash", "SQFileHash"][..],
                &["sqfilesize", "SQFileSize"][..],
            ),
            (
                KugouQuality::Flac24,
                &["hires_hash", "reshash", "ResFileHash"][..],
                &["hires_filesize", "resfilesize", "ResFileSize"][..],
            ),
        ]
        .into_iter()
        .map(|(quality, hash_fields, size_fields)| KugouVariant {
            quality,
            hash: first_native_id(value, hash_fields),
            size_bytes: first_number(value, size_fields),
        }),
    )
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
pub(in crate::application::catalog) fn kugou_cover(url: String) -> String {
    secure_url(url.replace("{size}", "300"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::catalog::CatalogQuery;
    use crate::track_metadata::KugouQualityHash;
    use serde_json::json;

    fn query(provider: Provider, kind: CatalogKind) -> CatalogQuery {
        CatalogQuery::new(provider, kind, "fixture", 50, 1, None).unwrap()
    }

    #[test]
    fn kugou_playlist_rows_parse_without_normalizing_through_json() {
        let track = read_kugou_playlist_track(&json!({
            "name": "Artist &amp; Co - Song <b>Title</b>",
            "hash": "0123456789abcdef0123456789abcdef",
            "mixsongid": 42,
            "album_id": "album-7",
            "albuminfo": {"id": 8, "name": "Album"},
            "singerinfo": [{"author_id": 9, "author_name": "Singer"}],
            "cover": "http://images.example/cover.jpg",
            "timelen": "205500",
            "size": 100,
            "relate_goods": [
                {"level": 4, "hash": "1123456789abcdef0123456789abcdef", "size": 200},
                {"level": 5, "hash": "2123456789abcdef0123456789abcdef", "size": 300},
                {"level": 6, "hash": "3123456789abcdef0123456789abcdef", "size": 400}
            ]
        }))
        .unwrap();

        assert_eq!(track.title, "Song Title");
        assert_eq!(track.artists[0].name, "Singer");
        assert_eq!(track.artists[0].id.as_ref().unwrap().native_id(), "9");
        assert_eq!(track.album.as_ref().unwrap().name, "Album");
        assert_eq!(
            track
                .album
                .as_ref()
                .unwrap()
                .id
                .as_ref()
                .unwrap()
                .native_id(),
            "album-7"
        );
        assert_eq!(track.duration_secs, Some(205.5));
        assert_eq!(track.quality_label.as_deref(), Some("Hi-Res"));
        assert_eq!(
            track.artwork_url.as_deref(),
            Some("https://images.example/cover.jpg")
        );
        assert!(matches!(track.provider_metadata,
            ProviderTrackMetadata::Kugou { album_audio_id: Some(id), album_id: Some(_), quality_hashes } if id == "42" && quality_hashes.len() == 4));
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
        let CatalogEntry::Track(legacy_track) = &page.entries[4] else {
            panic!("expected a track")
        };
        let ProviderTrackMetadata::Kugou { quality_hashes, .. } = &legacy_track.provider_metadata
        else {
            panic!("expected Kugou metadata")
        };
        assert!(quality_hashes.iter().any(|variant| {
            variant.quality == KugouQuality::K128 && legacy_track.id == TrackId::Kugou(variant.hash)
        }));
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
}

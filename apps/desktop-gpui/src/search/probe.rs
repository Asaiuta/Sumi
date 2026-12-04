//! Native measurement adapter. Excluded from ordinary builds.

use super::{Kind, SearchView};
use gpui_kit::{Context, Window};
use std::collections::HashMap;
use sumi_application::application::catalog::{
    CatalogCollection, CatalogEntry, CatalogTrack, CollectionId, CollectionKind,
    CollectionReference, Provider,
};
use sumi_application::track_metadata::ProviderTrackMetadata;

pub(crate) fn load_more(view: &mut SearchView, cx: &mut Context<SearchView>) {
    view.load_more(cx);
}

pub(crate) fn scroll_results_to_end(
    view: &mut SearchView,
    window: &Window,
    cx: &mut Context<SearchView>,
) {
    let rows = if view.kind == Kind::Song {
        view.items.len()
    } else {
        let (_, columns) = super::results::result_grid_dimensions(
            view.kind,
            f32::from(window.viewport_size().width),
            cx.global::<crate::preferences::Preferences>()
                .collapsed_sidebar,
        );
        view.items.len().div_ceil(columns)
    };
    view.scroll
        .handle
        .scroll_to_item(rows, gpui_kit::ScrollStrategy::Bottom);
    cx.notify();
}

pub(crate) fn results(view: &SearchView, cx: &gpui_kit::App) -> serde_json::Value {
    let kind = super::catalog_kind(view.kind);
    let artwork_count = view
        .items
        .iter()
        .filter(|entry| match entry {
            CatalogEntry::Track(track) => track.artwork_url.is_some(),
            CatalogEntry::Collection(collection) => collection.artwork_url.is_some(),
        })
        .count();
    let first_collection = view.items.iter().find_map(|entry| match entry {
        CatalogEntry::Collection(collection) => Some(serde_json::json!({
            "provider": match collection.id.provider() {
                Provider::Ncm => "ncm",
                Provider::Qq => "qq",
                Provider::Kugou => "kugou",
            },
            "kind": match collection.id.kind() {
                CollectionKind::Album => "album",
                CollectionKind::Artist => "artist",
                CollectionKind::Playlist => "playlist",
            },
            "native_id": collection.id.native_id(),
            "title": collection.title,
            "artwork_url": collection.artwork_url,
            "track_count": collection.track_count,
            "album_count": collection.album_count,
        })),
        CatalogEntry::Track(_) => None,
    });
    let first_track = view.items.iter().find_map(|entry| match entry {
        CatalogEntry::Track(track) => Some(serde_json::json!({
            "provider": match track.id.provider() {
                "ncm" => "ncm",
                "qq" => "qq",
                "kugou" => "kugou",
                _ => "unknown",
            },
            "id": track.id.to_string(),
            "title": track.title,
            "artist": track.artists.iter()
                .map(|artist| artist.name.as_str())
                .collect::<Vec<_>>()
                .join(" / "),
            "album": track.album.as_ref().map(|album| &album.name),
            "duration_secs": track.duration_secs,
            "provider_metadata": track.provider_metadata,
        })),
        CatalogEntry::Collection(_) => None,
    });
    serde_json::json!({
        "dialog_open": view.open,
        "input": view.input.read(cx).value().as_ref(),
        "selection": view.input.read(cx).selected_range(),
        "count": view.items.len(),
        "loading": view.loading,
        "unique_ids": view.identities.len(),
        "matching_entries": view.items.iter()
            .filter(|entry| entry.provider() == view.provider && entry.kind() == kind)
            .count(),
        "artwork_count": artwork_count,
        "has_more": view.continuation.is_some(),
        "error": view.error.as_ref().map(ToString::to_string),
        "first_collection": first_collection,
        "first_track": first_track,
    })
}

pub(crate) fn results_fixture(
    view: &mut SearchView,
    artwork_cache_keys: HashMap<String, String>,
    cx: &mut Context<SearchView>,
) {
    view.result_requests.invalidate();
    view.query_generation = view.query_generation.wrapping_add(1);
    view.loading = false;
    view.error = None;
    view.continuation = None;
    view.items = search_results_fixture(view.provider, view.kind, artwork_cache_keys);
    view.identities = view.items.iter().map(CatalogEntry::id).collect();
    view.scroll.reset();
    cx.notify();
}

fn search_results_fixture(
    provider: Provider,
    kind: Kind,
    artwork_cache_keys: HashMap<String, String>,
) -> Vec<CatalogEntry> {
    const TITLES: [&str; 5] = [
        "晚风吹过旧唱片",
        "凌晨两点的路灯",
        "回家后再说",
        "晴天以后",
        "晒过的白衬衫",
    ];
    const ALBUMS: [&str; 5] = ["夜行手记", "夜行手记", "夜行手记", "晴天以后", "晴天以后"];

    if kind == Kind::Song {
        return TITLES
            .into_iter()
            .enumerate()
            .map(|(index, title)| {
                let local_id = 910_000 + index as u64;
                let id = match provider {
                    Provider::Ncm => sumi_application::TrackId::Ncm(local_id),
                    Provider::Qq => {
                        sumi_application::TrackId::from_parts("qq", &format!("{local_id:014}"))
                            .expect("fixed QQ fixture identity is valid")
                    }
                    Provider::Kugou => {
                        sumi_application::TrackId::from_parts("kugou", &format!("{local_id:032x}"))
                            .expect("fixed Kugou fixture identity is valid")
                    }
                };
                let artist_id = CollectionId::new(
                    provider,
                    CollectionKind::Artist,
                    catalog_fixture_id(provider, 920_000 + index as u64),
                )
                .expect("fixed artist fixture identity is valid");
                let album_id = CollectionId::new(
                    provider,
                    CollectionKind::Album,
                    catalog_fixture_id(provider, 930_000 + index as u64),
                )
                .expect("fixed album fixture identity is valid");
                CatalogEntry::Track(CatalogTrack {
                    ncm: None,
                    id,
                    title: title.into(),
                    artists: vec![CollectionReference {
                        id: Some(artist_id),
                        name: "林雨声".into(),
                    }],
                    album: Some(CollectionReference {
                        id: Some(album_id),
                        name: ALBUMS[index].into(),
                    }),
                    artwork_url: artwork_cache_keys.get(title).cloned(),
                    duration_secs: Some([228., 213., 196., 224., 201.][index]),
                    quality_label: (provider == Provider::Ncm).then(|| "HQ".into()),
                    provider_metadata: match provider {
                        Provider::Ncm => ProviderTrackMetadata::Ncm,
                        Provider::Qq => ProviderTrackMetadata::Qq {
                            numeric_song_id: Some(local_id.to_string()),
                            media_mid: None,
                        },
                        Provider::Kugou => ProviderTrackMetadata::Kugou {
                            album_audio_id: Some(local_id.to_string()),
                            album_id: None,
                            quality_hashes: Vec::new(),
                        },
                    },
                })
            })
            .collect();
    }

    let collection_kind = match kind {
        Kind::Song => unreachable!("song fixture returned above"),
        Kind::Album => CollectionKind::Album,
        Kind::Artist => CollectionKind::Artist,
        Kind::Playlist => CollectionKind::Playlist,
    };
    TITLES
        .into_iter()
        .enumerate()
        .map(|(index, title)| {
            let id = CollectionId::new(
                provider,
                collection_kind,
                catalog_fixture_id(provider, 940_000 + index as u64),
            )
            .expect("fixed collection fixture identity is valid");
            CatalogEntry::Collection(CatalogCollection {
                id,
                title: if kind == Kind::Album {
                    ALBUMS[index].into()
                } else {
                    title.into()
                },
                related_artists: vec![CollectionReference {
                    id: None,
                    name: "林雨声".into(),
                }],
                artwork_url: artwork_cache_keys
                    .get(if kind == Kind::Album {
                        ALBUMS[index]
                    } else {
                        title
                    })
                    .cloned(),
                track_count: Some(8 + index as u64),
                album_count: None,
            })
        })
        .collect()
}

fn catalog_fixture_id(provider: Provider, id: u64) -> String {
    if provider == Provider::Ncm {
        id.to_string()
    } else {
        format!("fixture-{id}")
    }
}

impl crate::native_probe::Content for SearchView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (view.loading, view.error.is_some(), !view.items.is_empty())
    }
}

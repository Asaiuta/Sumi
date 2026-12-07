//! Normalize provider payloads once, before they reach native view code.
use super::song::SongFacts;
use crate::application::{
    AppError,
    catalog::{
        CatalogCollection, CatalogEntry, CatalogTrack, CollectionId, CollectionKind,
        CollectionReference, NcmTrackDetails, Provider,
    },
};
type Result<T> = std::result::Result<T, AppError>;
use crate::TrackId;
use crate::track_metadata::ProviderTrackMetadata;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    #[default]
    Song,
    Album,
    Artist,
    Playlist,
}
impl Kind {
    pub const ALL: [Self; 4] = [Self::Song, Self::Album, Self::Artist, Self::Playlist];
    pub fn code(self) -> u32 {
        match self {
            Self::Song => 1,
            Self::Album => 10,
            Self::Artist => 100,
            Self::Playlist => 1000,
        }
    }
    fn field(self) -> &'static str {
        match self {
            Self::Song => "songs",
            Self::Album => "albums",
            Self::Artist => "artists",
            Self::Playlist => "playlists",
        }
    }
    fn count_field(self) -> &'static str {
        match self {
            Self::Song => "songCount",
            Self::Album => "albumCount",
            Self::Artist => "artistCount",
            Self::Playlist => "playlistCount",
        }
    }
}

pub(crate) fn entry(value: &Value, kind: Kind) -> Option<CatalogEntry> {
    match kind {
        Kind::Song => song(value).map(CatalogEntry::Track),
        _ => collection(value, kind).map(CatalogEntry::Collection),
    }
}

pub(crate) fn song(value: &Value) -> Option<CatalogTrack> {
    let song = SongFacts::read(value);
    Some(CatalogTrack {
        id: TrackId::Ncm(song.id?),
        title: song.title?.to_owned(),
        artists: song
            .artists
            .iter()
            .map(|artist| reference(CollectionKind::Artist, artist.id, artist.name))
            .collect(),
        album: (song.album.id.is_some() || song.album.name.is_some()).then(|| {
            reference(
                CollectionKind::Album,
                song.album.id,
                song.album.name.unwrap_or_default(),
            )
        }),
        // Native browse images require an HTTP source; metadata supplements
        // preserve the provider's nonempty artwork reference as received.
        artwork_url: song.artwork.filter(|url| is_http(url)).map(str::to_owned),
        duration_secs: song.duration_secs,
        quality_label: song.quality.map(|quality| quality.label().to_owned()),
        provider_metadata: ProviderTrackMetadata::Ncm,
        ncm: Some(NcmTrackDetails {
            download_max_level: super::parsers::download_ceiling(value),
            vip: value["fee"] == 1,
            cloud: value["cloud"].as_bool().unwrap_or(false),
            alias: song.list_subtitle.unwrap_or_default().to_owned(),
            list_quality_label: song.list_quality.map(str::to_owned),
        }),
    })
}

fn reference(kind: CollectionKind, id: Option<u64>, name: &str) -> CollectionReference {
    CollectionReference {
        id: id.and_then(|id| CollectionId::new(Provider::Ncm, kind, id.to_string()).ok()),
        name: name.to_owned(),
    }
}

fn artist_reference(value: &Value) -> Option<CollectionReference> {
    let name = value["name"].as_str()?.trim();
    (!name.is_empty()).then(|| reference(CollectionKind::Artist, value["id"].as_u64(), name))
}

use crate::source_policy::looks_like_http_url as is_http;

pub(crate) fn collection(value: &Value, kind: Kind) -> Option<CatalogCollection> {
    let collection_kind = match kind {
        Kind::Song => return None,
        Kind::Album => CollectionKind::Album,
        Kind::Artist => CollectionKind::Artist,
        Kind::Playlist => CollectionKind::Playlist,
    };
    let id = value["id"].as_u64().filter(|id| *id > 0)?;
    let title = value["name"].as_str()?.trim();
    if title.is_empty() {
        return None;
    }
    let related_artists = if kind == Kind::Playlist {
        value["creator"]["nickname"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| CollectionReference {
                id: None,
                name: name.to_owned(),
            })
            .into_iter()
            .collect()
    } else {
        let mut artists: Vec<_> = value["artists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(artist_reference)
            .collect();
        if artists.is_empty() {
            artists.extend(artist_reference(&value["artist"]));
        }
        artists
    };
    let artwork_url = (if kind == Kind::Artist {
        value.get("img1v1Url")
    } else {
        None
    })
    .or_else(|| value.get("picUrl"))
    .or_else(|| value.get("coverImgUrl"))
    .and_then(Value::as_str)
    .filter(|url| is_http(url))
    .map(str::to_owned);
    Some(CatalogCollection {
        id: CollectionId::new(Provider::Ncm, collection_kind, id.to_string()).ok()?,
        title: title.to_owned(),
        related_artists,
        artwork_url,
        track_count: value
            .get("size")
            .or_else(|| value.get("trackCount"))
            .and_then(Value::as_u64),
        album_count: value["albumSize"].as_u64(),
    })
}

pub fn suggestions(value: &Value) -> Result<Vec<CatalogEntry>> {
    if !(value["code"] == 200) {
        return Err(AppError::Upstream(
            "Invalid search suggestion response".into(),
        ));
    }
    let mut output = Vec::new();
    for kind in [Kind::Song, Kind::Artist, Kind::Album, Kind::Playlist] {
        if let Some(items) = value["result"][kind.field()].as_array() {
            output.extend(items.iter().take(8).filter_map(|v| entry(v, kind)));
        }
    }
    Ok(output)
}

#[derive(Clone, Debug)]
pub struct Page {
    pub items: Vec<CatalogEntry>,
    pub more: bool,
    pub next_offset: usize,
}

pub fn results(value: &Value, kind: Kind, offset: usize) -> Result<Page> {
    if !(value["code"] == 200) {
        return Err(AppError::Upstream("Invalid search result response".into()));
    }
    let result = &value["result"];
    let items = result[kind.field()]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let entries = items
        .iter()
        .take(50)
        .filter_map(|v| entry(v, kind))
        .collect();
    let more = result[kind.count_field()]
        .as_u64()
        .is_some_and(|total| (offset + items.len()) < total as usize)
        && !items.is_empty();
    Ok(Page {
        items: entries,
        more,
        next_offset: offset + items.len(),
    })
}

#[derive(Clone, Debug)]
pub struct HotWord {
    pub text: String,
    pub score: u64,
}
pub fn hot_words(value: &Value) -> Result<Vec<HotWord>> {
    if !(value["code"] == 200) {
        return Err(AppError::Upstream("Invalid hot search response".into()));
    }
    Ok(value["data"]
        .as_array()
        .into_iter()
        .flatten()
        .take(20)
        .filter_map(|v| {
            let text = v["searchWord"].as_str()?.trim();
            (!text.is_empty()).then(|| HotWord {
                text: text.into(),
                score: v["score"].as_u64().unwrap_or(0),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_variants_preserve_identity_and_reject_invalid_entries() {
        let value = json!({"code":200,"result":{"songs":[{"id":9,"name":"Night","artists":[{"name":"A"},{"name":"B"}],"album":{"name":"Moon","picUrl":"https://example.test/a.jpg"},"duration":40000,"h":{"br":320000}},{"id":0,"name":"bad"}],"songCount":4}});
        let page = results(&value, Kind::Song, 0).unwrap();
        assert_eq!(page.next_offset, 2);
        assert_eq!(page.items.len(), 1);
        let CatalogEntry::Track(track) = &page.items[0] else {
            panic!("expected track");
        };
        assert_eq!(
            (track.id, track.duration_secs),
            (TrackId::Ncm(9), Some(40.))
        );
        assert_eq!(track.artist_names(), "A / B");
        assert_eq!(track.album_name(), "Moon");
        assert!(track.album.as_ref().unwrap().id.is_none());
        assert_eq!(
            track.artwork_url.as_deref(),
            Some("https://example.test/a.jpg")
        );
        assert_eq!(track.quality_label.as_deref(), Some("HQ"));
        assert!(page.more);
        assert!(!results(&value, Kind::Song, 2).unwrap().more);
        assert!(suggestions(&json!({"code":301})).is_err());
        assert!(
            results(
                &json!({"code":200,"result":{"songCount":30}}),
                Kind::Song,
                0
            )
            .unwrap()
            .items
            .is_empty()
        );
    }

    #[test]
    fn collection_metadata_keeps_all_artists_and_uses_the_portrait() {
        let album = collection(&json!({"id":4,"name":"Night","artist":{"name":"A"},"artists":[{"id":1,"name":"A"},{"name":"B"}]}), Kind::Album).unwrap();
        assert_eq!(
            album
                .related_artists
                .iter()
                .map(|artist| artist.name.as_str())
                .collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(
            album.related_artists[0].id.as_ref().unwrap().native_id(),
            "1"
        );
        assert!(album.related_artists[1].id.is_none());
        let track =
            song(&json!({"id":5,"name":"Night","alia":[" ","First comment","Alternate comment"]}))
                .unwrap();
        assert_eq!(track.ncm.unwrap().alias, "First comment");
        let artist = collection(&json!({"id":7,"name":"A","img1v1Url":"https://example.test/portrait.jpg","picUrl":"https://example.test/banner.jpg"}), Kind::Artist).unwrap();
        assert_eq!(
            artist.artwork_url.as_deref(),
            Some("https://example.test/portrait.jpg")
        );
    }
}

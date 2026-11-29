//! Normalize provider payloads once, before they reach native view code.
use crate::application::AppError;
type Result<T> = std::result::Result<T, AppError>;
use crate::application::catalog::ProviderTrackMetadata;
use crate::TrackId;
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

/// A song is a provider-qualified track; collections keep NetEase numeric ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Id {
    Track(TrackId),
    Collection(u64),
}
impl Id {
    pub fn track(self) -> Option<TrackId> {
        match self {
            Self::Track(id) => Some(id),
            Self::Collection(_) => None,
        }
    }
    pub fn collection(self) -> Option<u64> {
        match self {
            Self::Track(_) => None,
            Self::Collection(id) => Some(id),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub id: Id,
    pub kind: Kind,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<String>,
    pub duration: f64,
    pub quality: Option<String>,
    /// Provider identifiers needed to resolve an anonymous source.
    #[serde(default)]
    pub provider_metadata: ProviderTrackMetadata,
    /// Explicit provider download ceiling; display-quality badges are not rights.
    #[serde(default)]
    pub download_max_level: Option<String>,
    pub vip: bool,
    pub cloud: bool,
    pub alias: String,
    pub artists: Vec<(u64, String)>,
    pub album_id: Option<u64>,
    pub track_count: Option<u64>,
}

impl Entry {
    /// Identity-only rows acquire metadata when their playback source is resolved.
    pub fn unresolved(id: TrackId) -> Self {
        Self {
            id: Id::Track(id),
            kind: Kind::Song,
            name: format!("歌曲 {}", id.local()),
            artist: String::new(),
            album: String::new(),
            cover: None,
            duration: 0.0,
            quality: None,
            provider_metadata: ProviderTrackMetadata::default(),
            download_max_level: None,
            vip: false,
            cloud: false,
            alias: String::new(),
            artists: Vec::new(),
            album_id: None,
            track_count: None,
        }
    }
}
fn names(value: &Value) -> String {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v["name"].as_str())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default()
}
pub(crate) fn entry(value: &Value, kind: Kind) -> Option<Entry> {
    let id = value["id"].as_u64().filter(|id| *id > 0)?;
    let name = value["name"].as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let album = value
        .get("al")
        .or_else(|| value.get("album"))
        .unwrap_or(&Value::Null);
    let artist = if kind == Kind::Song {
        names(
            value
                .get("ar")
                .or_else(|| value.get("artists"))
                .unwrap_or(&Value::Null),
        )
    } else if kind == Kind::Playlist {
        value["creator"]["nickname"]
            .as_str()
            .unwrap_or_default()
            .into()
    } else {
        let artists = names(&value["artists"]);
        if artists.is_empty() {
            value["artist"]["name"].as_str().unwrap_or_default().into()
        } else {
            artists
        }
    };
    let cover = (if kind == Kind::Artist {
        value.get("img1v1Url")
    } else {
        None
    })
    .or_else(|| value.get("picUrl"))
    .or_else(|| value.get("coverImgUrl"))
    .or_else(|| album.get("picUrl"))
    .and_then(Value::as_str)
    .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
    .map(str::to_owned);
    Some(Entry {
        download_max_level: crate::application::downloads::download_ceiling(value),
        cloud: value["cloud"].as_bool().unwrap_or(false),
        id: if kind == Kind::Song {
            Id::Track(TrackId::Ncm(id))
        } else {
            Id::Collection(id)
        },
        kind,
        name: name.into(),
        artist,
        album: if kind == Kind::Song {
            album["name"].as_str().unwrap_or_default().into()
        } else {
            String::new()
        },
        cover,
        duration: value
            .get("dt")
            .or_else(|| value.get("duration"))
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.)
            .unwrap_or(0.)
            / 1000.,
        quality: if value["hr"].is_object() {
            Some("Hi-Res".into())
        } else if value["sq"].is_object() {
            Some("Lossless".into())
        } else if value["h"].is_object() {
            Some("HQ".into())
        } else {
            None
        },
        provider_metadata: ProviderTrackMetadata::Ncm,
        vip: value["fee"] == 1,
        alias: value
            .get("alia")
            .or_else(|| value.get("alias"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|alias| !alias.trim().is_empty())
            .unwrap_or_default()
            .to_owned(),
        artists: value
            .get("ar")
            .or_else(|| value.get("artists"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|artist| {
                Some((
                    artist["id"].as_u64().filter(|id| *id > 0)?,
                    artist["name"].as_str()?.to_owned(),
                ))
            })
            .collect(),
        album_id: album["id"].as_u64().filter(|id| *id > 0),
        track_count: value
            .get("size")
            .or_else(|| value.get("trackCount"))
            .and_then(Value::as_u64),
    })
}

pub fn suggestions(value: &Value) -> Result<Vec<Entry>> {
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
    pub items: Vec<Entry>,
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
        let value = json!({"code":200,"result":{"songs":[{"id":9,"name":"Night","artists":[{"name":"A"},{"name":"B"}],"album":{"name":"Moon","picUrl":"https://example.test/a.jpg"},"duration":40000},{"id":0,"name":"bad"}],"songCount":4}});
        let page = results(&value, Kind::Song, 0).unwrap();
        assert_eq!(page.next_offset, 2);
        let songs = page.items;
        assert_eq!(songs.len(), 1);
        assert_eq!(
            (songs[0].id, songs[0].duration),
            (Id::Track(TrackId::Ncm(9)), 40.)
        );
        assert_eq!(songs[0].artist, "A / B");
        assert_eq!(songs[0].album, "Moon");
        assert!(page.more);
        assert!(!results(&value, Kind::Song, 2).unwrap().more);
        assert!(suggestions(&json!({"code":301})).is_err());
        assert!(results(
            &json!({"code":200,"result":{"songCount":30}}),
            Kind::Song,
            0
        )
        .unwrap()
        .items
        .is_empty());
    }

    #[test]
    fn collection_metadata_keeps_all_artists_and_uses_the_portrait() {
        let album=entry(&json!({"id":4,"name":"Night","artist":{"name":"A"},"artists":[{"name":"A"},{"name":"B"}]}),Kind::Album).unwrap();
        assert_eq!(album.artist, "A / B");
        let track = entry(
            &json!({"id":5,"name":"Night","alia":[" ","First comment","Alternate comment"]}),
            Kind::Song,
        )
        .unwrap();
        assert_eq!(track.alias, "First comment");
        let artist=entry(&json!({"id":7,"name":"A","img1v1Url":"https://example.test/portrait.jpg","picUrl":"https://example.test/banner.jpg"}),Kind::Artist).unwrap();
        assert_eq!(
            artist.cover.as_deref(),
            Some("https://example.test/portrait.jpg")
        );
    }
}

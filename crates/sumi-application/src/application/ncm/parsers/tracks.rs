use super::super::song::SongFacts;
use super::super::types::{NcmArtistSummary, NcmCloudTracksPage, NcmTrackDetail, NcmTrackSummary};
use super::read_non_empty_string;
use crate::TrackId;
use serde_json::Value;

const EXPLICIT_CONTENT_MARK: i64 = 1_048_576;

fn read_privilege_tag(item: &serde_json::Map<String, Value>) -> Option<String> {
    match item.get("fee").and_then(Value::as_i64).unwrap_or(0) {
        1 => Some("VIP".to_string()),
        4 => Some("EP".to_string()),
        _ => None,
    }
}

fn read_original_tag(item: &serde_json::Map<String, Value>) -> Option<String> {
    match item.get("originCoverType").and_then(Value::as_i64) {
        Some(1) => Some("原".to_string()),
        Some(2) => Some("翻唱".to_string()),
        _ => None,
    }
}

fn read_mv_id(item: &serde_json::Map<String, Value>) -> Option<i64> {
    item.get("mv")
        .or_else(|| item.get("mvid"))
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
}

/// Richer view over the first `song/url/v1` `data[0]` entry. Surfaces the
/// resolved quality level, bitrate, size, trial status, and fee so the resolve
/// flow can decide whether to accept the URL or fall back to a lower tier /
/// unlock provider.
///
/// Returns `None` only when `data[0]` is missing entirely. A present entry with
/// no playable `url` still returns `Some` so the caller can inspect `is_trial` /
/// `fee` and react accordingly.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NcmUrlInfo {
    pub(crate) url: Option<String>,
    pub(crate) level: Option<String>,
    pub(crate) br: Option<i64>,
    pub(crate) size: Option<i64>,
    pub(crate) is_trial: bool,
    pub(crate) fee: i64,
}

pub(crate) fn read_song_url_rich(payload: &Value) -> Option<NcmUrlInfo> {
    let item = payload
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| items.first())?;

    let url = item.get("url").and_then(read_non_empty_string);
    let level = item.get("level").and_then(read_non_empty_string);
    let br = item.get("br").and_then(Value::as_i64);
    let size = item.get("size").and_then(Value::as_i64);
    // `freeTrialInfo` is `null` for fully playable tracks and an object that
    // describes the trial window for preview-only (grey) tracks.
    let is_trial = item
        .get("freeTrialInfo")
        .is_some_and(|value| !value.is_null());
    let fee = item.get("fee").and_then(Value::as_i64).unwrap_or(0);

    Some(NcmUrlInfo {
        url,
        level,
        br,
        size,
        is_trial,
        fee,
    })
}

pub(crate) fn read_song_detail(payload: &Value, fallback_song_id: u64) -> Option<NcmTrackDetail> {
    let songs = payload.get("songs")?.as_array()?;
    let target = songs
        .iter()
        .find(|song| {
            song.get("id")
                .and_then(Value::as_u64)
                .is_some_and(|id| id == fallback_song_id)
        })
        .or_else(|| songs.first())?;
    let song = SongFacts::read(target);
    Some(NcmTrackDetail {
        title: song.title.map(str::to_owned),
        alias: song.alias.map(str::to_owned),
        artist: song.artist_names(", "),
        artists: song
            .artists
            .iter()
            .filter_map(|artist| {
                Some(NcmArtistSummary {
                    id: i64::try_from(artist.id?).ok()?,
                    name: artist.name.to_owned(),
                })
            })
            .collect(),
        album: song.album.name.map(str::to_owned),
        album_id: song.album.id.and_then(|id| i64::try_from(id).ok()),
        cover_url: song.artwork.map(str::to_owned),
    })
}

pub(crate) fn read_song_dynamic_cover_url(payload: &Value) -> Option<String> {
    payload
        .get("data")
        .and_then(|data| data.get("videoPlayUrl"))
        .and_then(read_non_empty_string)
        .or_else(|| payload.get("videoPlayUrl").and_then(read_non_empty_string))
}

pub(crate) fn read_search_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("result")
        .and_then(|result| result.get("songs"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(read_track_summary)
        .collect()
}

pub(crate) fn read_daily_song_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("data")
        .and_then(|data| data.get("dailySongs"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(read_track_summary)
        .collect()
}

pub(crate) fn read_top_song_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("data")
        .or_else(|| payload.get("result"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(read_wrapped_track_summary)
        .collect()
}

pub(crate) fn read_song_detail_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("songs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(read_track_summary)
        .collect()
}

pub(crate) fn read_personal_fm_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(read_track_summary)
        .collect()
}

pub(crate) fn read_heartbeat_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.get("songInfo")
                .and_then(read_track_summary)
                .or_else(|| read_track_summary(item))
        })
        .collect()
}

pub(crate) fn read_daily_dislike_replacement(payload: &Value) -> Option<NcmTrackSummary> {
    payload
        .get("data")
        .and_then(|data| {
            read_track_summary(data).or_else(|| {
                data.get("song")
                    .or_else(|| data.get("simpleSong"))
                    .and_then(read_track_summary)
            })
        })
        .or_else(|| payload.get("song").and_then(read_track_summary))
}

pub(crate) fn read_artist_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("songs")
        .or_else(|| payload.get("hotSongs"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(read_track_summary)
        .collect()
}

pub(crate) fn read_likelist_ids(payload: &Value) -> Vec<TrackId> {
    payload
        .get("data")
        .and_then(|data| data.get("ids"))
        .or_else(|| payload.get("ids"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .filter(|id| *id > 0)
        .map(TrackId::Ncm)
        .collect()
}

pub(crate) fn read_cloud_tracks_page(payload: &Value) -> NcmCloudTracksPage {
    NcmCloudTracksPage {
        tracks: read_cloud_tracks(payload),
        count: payload.get("count").and_then(Value::as_i64).unwrap_or(0),
        size_bytes: payload.get("size").and_then(Value::as_i64).unwrap_or(0),
        max_size_bytes: payload.get("maxSize").and_then(Value::as_i64).unwrap_or(0),
    }
}

fn read_cloud_tracks(payload: &Value) -> Vec<NcmTrackSummary> {
    payload
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(read_cloud_track_summary)
        .collect()
}

fn read_cloud_track_summary(value: &Value) -> Option<NcmTrackSummary> {
    let item = value.as_object()?;
    let song = item
        .get("simpleSong")
        .or_else(|| item.get("songInfo"))
        .unwrap_or(value);
    let mut track = read_track_summary(song)?;
    track.id = format!("ncm-cloud-song-{}", track.song_id.local());
    track.is_cloud = true;
    track.size_bytes = item
        .get("fileSize")
        .or_else(|| item.get("size"))
        .and_then(Value::as_i64)
        .or_else(|| song.get("size").and_then(Value::as_i64));
    Some(track)
}

pub(crate) fn read_track_summary(value: &Value) -> Option<NcmTrackSummary> {
    let item = value.as_object()?;
    let song = SongFacts::read(value);
    let song_id = song.id?;
    let title = song.title?;

    Some(NcmTrackSummary {
        id: format!("ncm-song-{}", song_id),
        song_id: TrackId::Ncm(song_id),
        source_path: format!("https://music.163.com/#/song?id={}", song_id),
        title: Some(title.to_owned()),
        artist: song.artist_names(", "),
        album: song.album.name.map(str::to_owned),
        duration_secs: song.duration_secs,
        artwork_url: song.artwork.map(str::to_owned),
        size_bytes: item.get("size").and_then(Value::as_i64),
        quality_label: song.quality.map(|quality| quality.label().to_owned()),
        privilege_tag: read_privilege_tag(item),
        explicit: item
            .get("mark")
            .and_then(Value::as_i64)
            .is_some_and(|mark| mark & EXPLICIT_CONTENT_MARK != 0),
        original_tag: read_original_tag(item),
        mv_id: read_mv_id(item),
        is_cloud: item.get("pc").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn read_wrapped_track_summary(value: &Value) -> Option<NcmTrackSummary> {
    let item = value.as_object()?;
    let song = item.get("song").and_then(Value::as_object).unwrap_or(item);
    let mut rebuilt = song.clone();
    if !rebuilt.contains_key("id") {
        if let Some(id) = item.get("id") {
            rebuilt.insert("id".to_string(), id.clone());
        }
    }
    if !rebuilt.contains_key("name") {
        if let Some(name) = item.get("name") {
            rebuilt.insert("name".to_string(), name.clone());
        }
    }
    if !rebuilt.contains_key("picUrl") {
        if let Some(pic_url) = item.get("picUrl") {
            rebuilt.insert("picUrl".to_string(), pic_url.clone());
        }
    }
    read_track_summary(&Value::Object(rebuilt))
}

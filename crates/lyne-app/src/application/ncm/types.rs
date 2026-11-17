use crate::application::lyrics::LyricLine;
use crate::TrackId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct HomeFeedRequest {
    pub user_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct DiscoverPlaylistsRequest {
    pub cat: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub before: Option<i64>,
}

#[derive(Deserialize)]
pub struct DiscoverAlbumsRequest {
    pub area: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct DiscoverArtistsRequest {
    #[serde(rename = "type")]
    pub artist_type: Option<i64>,
    pub area: Option<i64>,
    pub initial: Option<ArtistInitial>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct DiscoverSongsRequest {
    #[serde(rename = "type")]
    pub song_type: Option<i64>,
}

#[derive(Deserialize)]
pub struct UserPlaylistsRequest {
    pub uid: i64,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub mode: Option<String>,
}

#[derive(Deserialize)]
pub struct SearchTracksRequest {
    pub keywords: String,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct PlaylistTracksRequest {
    pub id: i64,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct PlaylistTrackUpdateRequest {
    pub playlist_id: i64,
    pub song_ids: Vec<TrackId>,
    pub op: Option<String>,
}

#[derive(Deserialize)]
pub struct PlaylistDetailRequest {
    pub id: i64,
}

#[derive(Deserialize)]
pub struct EntityTracksRequest {
    pub id: i64,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub order: Option<String>,
}

#[derive(Deserialize)]
pub struct PersonalFmTrashRequest {
    pub song_id: TrackId,
}

#[derive(Deserialize)]
pub struct HeartbeatTracksRequest {
    pub song_id: TrackId,
    pub playlist_id: i64,
    pub start_song_id: Option<TrackId>,
    pub count: Option<i64>,
}

#[derive(Deserialize)]
pub struct DailySongDislikeRequest {
    pub song_id: TrackId,
}

#[derive(Deserialize)]
pub struct SongDetailTracksRequest {
    pub ids: Vec<TrackId>,
}

#[derive(Deserialize)]
pub struct LikelistRequest {
    pub uid: i64,
}

#[derive(Deserialize)]
pub struct CloudTracksRequest {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct CloudDeleteRequest {
    pub song_id: TrackId,
}

#[derive(Deserialize)]
pub struct CloudMatchRequest {
    /// Native dialogs bind the operation to the account revision at opening.
    #[serde(default)]
    pub account_revision: Option<u64>,
    pub user_id: i64,
    pub song_id: TrackId,
    pub adjust_song_id: TrackId,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedNcmTrack {
    pub song_id: TrackId,
    pub stream_url: String,
    pub source_page_url: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub duration_secs: Option<f64>,
    /// Quality tier actually resolved for `stream_url`. May differ from the
    /// requested tier when the fallback ladder downgraded to a playable source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_level: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedNcmTrackSupplement {
    pub song_id: TrackId,
    pub title: Option<String>,
    pub alias: Option<String>,
    pub artist: Option<String>,
    pub artists: Vec<NcmArtistSummary>,
    pub album: Option<String>,
    pub album_id: Option<i64>,
    pub cover_url: Option<String>,
    pub dynamic_cover_url: Option<String>,
    pub detail_error: Option<String>,
    pub dynamic_cover_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedNcmTrackLyrics {
    pub song_id: TrackId,
    pub lyrics: Vec<LyricLine>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NcmTrackDetail {
    pub title: Option<String>,
    pub alias: Option<String>,
    pub artist: Option<String>,
    pub artists: Vec<NcmArtistSummary>,
    pub album: Option<String>,
    pub album_id: Option<i64>,
    pub cover_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NcmArtistSummary {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmPlaylistSummary {
    pub id: i64,
    pub name: String,
    pub user_id: Option<i64>,
    pub creator_id: Option<i64>,
    pub creator: Option<String>,
    pub cover_url: Option<String>,
    pub track_count: Option<i64>,
    pub play_count: Option<f64>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub create_time: Option<i64>,
    pub update_time: Option<i64>,
    pub privacy: Option<i64>,
    pub subscribed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmTrackSummary {
    pub id: String,
    pub song_id: TrackId,
    pub source_path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub artwork_url: Option<String>,
    pub size_bytes: Option<i64>,
    pub quality_label: Option<String>,
    pub privilege_tag: Option<String>,
    pub explicit: bool,
    pub original_tag: Option<String>,
    pub mv_id: Option<i64>,
    pub is_cloud: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NcmCloudTracksPage {
    pub tracks: Vec<NcmTrackSummary>,
    pub count: i64,
    pub size_bytes: i64,
    pub max_size_bytes: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NcmHomeFeed {
    pub daily_picks: Vec<NcmHomeFeedCard>,
    pub daily_song_covers: Vec<NcmHomeTrackCover>,
    pub liked_song_covers: Vec<NcmHomeTrackCover>,
    pub personal_fm_covers: Vec<NcmHomeTrackCover>,
    pub personal_fm_preview: Option<NcmHomePersonalFmPreview>,
    pub radar_playlists: Vec<NcmHomeFeedCard>,
    pub recommended_playlists: Vec<NcmHomeFeedCard>,
    pub new_albums: Vec<NcmHomeFeedCard>,
    pub featured_artists: Vec<NcmHomeFeedCard>,
    pub recommended_mvs: Vec<NcmHomeFeedCard>,
    pub podcasts: Vec<NcmHomeFeedCard>,
    pub errors: Vec<NcmHomeFeedError>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmHomeFeedCard {
    pub id: i64,
    pub title: String,
    pub subtitle: Option<String>,
    pub cover_url: Option<String>,
    pub play_count: Option<f64>,
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmHomeTrackCover {
    pub id: TrackId,
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmHomePersonalFmPreview {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub cover_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmHomeFeedError {
    pub section: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmDiscoverCard {
    pub id: i64,
    pub title: String,
    pub subtitle: Option<String>,
    pub cover_url: Option<String>,
    pub cursor: Option<i64>,
    pub user_id: Option<i64>,
    pub creator_id: Option<i64>,
    pub track_count: Option<i64>,
    pub play_count: Option<f64>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub create_time: Option<i64>,
    pub update_time: Option<i64>,
    pub privacy: Option<i64>,
    pub subscribed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmDiscoverToplistTrack {
    pub title: String,
    pub artist: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmDiscoverToplist {
    pub id: i64,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub cover_url: Option<String>,
    pub tracks: Vec<NcmDiscoverToplistTrack>,
    pub is_official: bool,
    pub cursor: Option<i64>,
    pub user_id: Option<i64>,
    pub creator_id: Option<i64>,
    pub track_count: Option<i64>,
    pub play_count: Option<f64>,
    pub tags: Vec<String>,
    pub create_time: Option<i64>,
    pub update_time: Option<i64>,
    pub privacy: Option<i64>,
    pub subscribed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NcmDiscoverPlaylistCategories {
    pub categories: HashMap<i64, String>,
    pub entries: Vec<NcmDiscoverPlaylistCategoryEntry>,
    pub hq_names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NcmDiscoverPlaylistCategoryEntry {
    pub name: String,
    pub category: i64,
    pub hot: bool,
}

/// NetEase accepts a numeric group (-1/all, 0/other) or a letter.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum ArtistInitial {
    Group(i64),
    Letter(String),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DiscoverPage {
    pub items: Vec<NcmDiscoverCard>,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ArtistTracksPage {
    pub tracks: Vec<NcmTrackSummary>,
    pub has_more: bool,
}

#[derive(Clone, Deserialize)]
pub struct ResolveNcmTrackRequest {
    pub song_id: TrackId,
    pub failed_source: Option<String>,
    pub level: Option<String>,
    pub source_page_url: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub artwork_url: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct ResolveNcmTrackSupplementRequest {
    pub song_id: TrackId,
    pub dynamic_cover: Option<bool>,
}

#[derive(Clone, Deserialize)]
pub struct ResolveNcmTrackLyricsRequest {
    pub song_id: TrackId,
}

pub struct PlayedNcmTrack {
    pub track: ResolvedNcmTrack,
    pub state: crate::application::playback::PlaybackSnapshot,
}

pub struct EnqueuedNcmTrack {
    pub track: ResolvedNcmTrack,
    pub queue: Vec<crate::app_database::QueueEntryRecord>,
}

#[cfg(test)]
mod resolve_request_tests {
    use super::ResolveNcmTrackRequest;
    #[test]
    fn resolve_retry_source_is_optional_and_requires_a_string() {
        let mut value = serde_json::json!({"song_id":"ncm:42","source_page_url":"https://music.163.com/song?id=42"});
        assert!(
            serde_json::from_value::<ResolveNcmTrackRequest>(value.clone())
                .unwrap()
                .failed_source
                .is_none()
        );
        value["failed_source"] = "expired.flac".into();
        assert_eq!(
            serde_json::from_value::<ResolveNcmTrackRequest>(value.clone())
                .unwrap()
                .failed_source
                .as_deref(),
            Some("expired.flac")
        );
        value["failed_source"] = true.into();
        assert!(serde_json::from_value::<ResolveNcmTrackRequest>(value).is_err());
    }
}

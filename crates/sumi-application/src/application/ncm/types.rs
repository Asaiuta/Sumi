use crate::TrackId;
use crate::application::lyrics::{LyricLine, OnlineLyricFormat};
use serde::Serialize;
use std::collections::HashMap;

pub struct HomeFeedRequest {
    pub user_id: Option<i64>,
    pub account_revision: u64,
}

pub struct DiscoverPlaylistsRequest {
    pub cat: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub before: Option<i64>,
}

pub struct DiscoverAlbumsRequest {
    pub area: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub struct DiscoverArtistsRequest {
    pub artist_type: Option<i64>,
    pub area: Option<i64>,
    pub initial: Option<ArtistInitial>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub struct DiscoverSongsRequest {
    pub song_type: Option<i64>,
}

pub struct UserPlaylistsRequest {
    pub uid: i64,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub mode: Option<String>,
}

pub struct SearchTracksRequest {
    pub keywords: String,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub struct PlaylistTracksRequest {
    pub id: i64,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub struct PlaylistTrackUpdateRequest {
    pub playlist_id: i64,
    pub song_ids: Vec<TrackId>,
    pub op: Option<String>,
}

pub struct PlaylistDetailRequest {
    pub id: i64,
}

pub struct EntityTracksRequest {
    pub id: i64,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub order: Option<String>,
}

pub struct PersonalFmTrashRequest {
    pub played_secs: Option<f64>,
    pub user_id: u64,
    pub song_id: TrackId,
}

pub struct HeartbeatTracksRequest {
    pub user_id: u64,
    pub song_id: TrackId,
    pub playlist_id: i64,
    pub start_song_id: Option<TrackId>,
    pub count: Option<i64>,
}

pub struct DailySongDislikeRequest {
    pub user_id: u64,
    pub song_id: TrackId,
}

pub struct SongDetailTracksRequest {
    pub ids: Vec<TrackId>,
}

pub struct LikelistRequest {
    pub uid: i64,
}

pub struct CloudTracksRequest {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub struct CloudDeleteRequest {
    pub song_id: TrackId,
}

pub struct CloudMatchRequest {
    /// Native dialogs bind the operation to the account revision at opening.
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
    #[serde(skip)]
    pub source_format: Option<OnlineLyricFormat>,
    #[serde(skip)]
    pub instrumental: bool,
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
    pub radar_playlists: Vec<NcmHomeFeedCard>,
    pub recommended_playlists: Vec<NcmHomeFeedCard>,
    pub new_albums: Vec<NcmHomeFeedCard>,
    pub featured_artists: Vec<NcmHomeFeedCard>,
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
#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone)]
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

#[derive(Clone)]
pub struct ResolveNcmTrackSupplementRequest {
    pub song_id: TrackId,
    pub dynamic_cover: Option<bool>,
}

#[derive(Clone)]
pub struct ResolveNcmTrackLyricsRequest {
    pub song_id: TrackId,
    pub format_order: Vec<OnlineLyricFormat>,
}

/// The account whose NetEase rows the caller selected, including guest mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NcmAccountIdentity {
    pub user_id: Option<u64>,
    pub revision: u64,
}

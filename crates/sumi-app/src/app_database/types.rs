use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::decoder::TrackMetadata;
use crate::webdav::WebDavConfig;
use std::sync::Arc;

#[derive(Debug, Clone, thiserror::Error)]
pub enum QueueEntryReadError {
    #[error("App database lock poisoned while reading queue entry {entry_id}")]
    LockPoisoned { entry_id: i64 },
    #[error("Failed to read queue entry {entry_id}: {source}")]
    Sqlite {
        entry_id: i64,
        #[source]
        source: Arc<rusqlite::Error>,
    },
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ListeningSummary {
    pub today_listened_ms: u64,
    pub week_listened_ms: u64,
    pub last_week_listened_ms: u64,
    pub streak_days: u64,
    pub week_favorite_adds: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListeningDay {
    pub day: String,
    pub play_count: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListeningHour {
    pub hour: u32,
    pub play_count: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListeningGroup {
    pub name: String,
    pub artist: Option<String>,
    pub media_id: String,
    pub play_count: u64,
    pub local: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListeningActivity {
    pub today: String,
    pub daily: Vec<ListeningDay>,
    pub hourly: Vec<ListeningHour>,
    pub albums: Vec<ListeningGroup>,
    pub artists: Vec<ListeningGroup>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListeningTopTrack {
    pub media_id: String,
    pub track_id: Option<crate::TrackId>,
    pub source_path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub external_artwork_url: Option<String>,
    pub has_cover_art: bool,
    pub play_count: u64,
    pub listened_ms: u64,
    pub last_started_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackRuntimeSnapshot {
    pub position_secs: Option<f64>,
    pub duration_secs: Option<f64>,
    pub volume: Option<f32>,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredAnalysisTask {
    pub task_id: u64,
    pub task_type: String,
    pub source_path: String,
    pub status: String,
    pub store_result: bool,
    pub created_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
    pub result: Option<JsonValue>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverArtRecord {
    pub cover_art_id: String,
    pub media_id: String,
    pub mime_type: Option<String>,
    pub byte_len: u64,
    pub created_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackHistoryEntry {
    pub id: i64,
    pub session_id: Option<i64>,
    pub media_id: Option<String>,
    pub track_id: Option<crate::TrackId>,
    pub ncm_source_page_url: Option<String>,
    pub source_path: String,
    pub event_type: String,
    pub event_at_epoch_secs: u64,
    pub position_secs: Option<f64>,
    pub payload: Option<JsonValue>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
}

#[derive(Clone, Copy)]
pub struct MediaMetadataCoverArtFileInput<'a> {
    pub path: &'a str,
    pub mime_type: Option<&'a str>,
    pub byte_len: u64,
}

/// Playback metadata does not probe the encoding; a completed scan can also
/// determine that the encoding is unknown and must clear an older value.
#[derive(Clone, Copy)]
pub enum MediaCodecUpdate<'a> {
    Unchanged,
    Probed(Option<&'a str>),
}

#[derive(Clone, Copy)]
pub struct MediaMetadataScanInput<'a> {
    pub source_path: &'a str,
    pub metadata: &'a TrackMetadata,
    pub codec: MediaCodecUpdate<'a>,
    pub duration_secs: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<usize>,
    pub bitrate_bps: Option<f64>,
    pub bits_per_sample: Option<u32>,
    pub mtime: Option<f64>,
    pub created_at: Option<f64>,
    pub size_bytes: Option<u64>,
    pub cover_art_file: Option<MediaMetadataCoverArtFileInput<'a>>,
}

#[derive(Debug, Clone)]
pub struct MediaMetadataBatchWriteReport {
    pub results: Vec<Result<String, String>>,
    pub fallback_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItemRecord {
    pub media_id: String,
    pub source_path: String,
    pub source_kind: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub duration_secs: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub bitrate_bps: Option<f64>,
    pub bits_per_sample: Option<u32>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
    pub size_bytes: Option<u64>,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackSummaryRecord {
    pub track_key: i64,
    pub media_id: String,
    // Native clients need exact paths; keep the lightweight HTTP contract unchanged.
    #[serde(skip_serializing, default)]
    pub source_path: String,
    #[serde(skip_serializing, default)]
    pub modified_at: Option<f64>,
    #[serde(skip_serializing, default)]
    pub created_at: Option<f64>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    #[serde(skip_serializing, default)]
    pub disc_number: Option<u32>,
    pub file_name: String,
    pub codec: Option<String>,
    pub folder_key: String,
    #[serde(skip_serializing)]
    pub folder_path: String,
    pub folder_label: String,
    pub duration_secs: Option<f64>,
    pub sample_rate: Option<u32>,
    pub bitrate_bps: Option<f64>,
    pub bits_per_sample: Option<u32>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
    pub size_bytes: Option<u64>,
    pub added_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryFolderSummaryRecord {
    pub key: String,
    pub label: String,
    pub path: String,
    pub count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTrackViewSortField {
    Default,
    Title,
    Artist,
    Album,
    TrackNumber,
    Filename,
    Duration,
    Size,
    CreateTime,
    UpdatedTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTrackViewSortOrder {
    Default,
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy)]
pub struct LibraryTrackViewSort {
    pub field: LibraryTrackViewSortField,
    pub order: LibraryTrackViewSortOrder,
}

#[derive(Debug, Clone, Copy)]
pub struct LibraryTrackViewRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct LibraryTrackViewQuery {
    pub queries: Vec<String>,
    pub folder_path: Option<String>,
    pub sort: LibraryTrackViewSort,
    pub range: Option<LibraryTrackViewRange>,
    pub include_media_ids: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackViewRecord {
    pub revision: String,
    pub library_total_count: u64,
    pub library_total_size_bytes: u64,
    pub total_count: u64,
    pub total_size_bytes: u64,
    pub folders: Vec<LibraryFolderSummaryRecord>,
    pub rows: Vec<LibraryTrackSummaryRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTrackGroupKind {
    Artists,
    Albums,
}

#[derive(Debug, Clone)]
pub struct LibraryTrackGroupsQuery {
    pub kind: LibraryTrackGroupKind,
    pub queries: Vec<String>,
    pub folder_path: Option<String>,
    pub sort: LibraryTrackViewSort,
    pub selected_group_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackGroupSummaryRecord {
    pub key: String,
    pub label: Option<String>,
    pub count: u64,
    pub artwork_track_key: Option<i64>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackGroupsRecord {
    pub revision: String,
    pub library_total_count: u64,
    pub library_total_size_bytes: u64,
    pub total_count: u64,
    pub total_size_bytes: u64,
    pub folders: Vec<LibraryFolderSummaryRecord>,
    pub groups: Vec<LibraryTrackGroupSummaryRecord>,
    pub selected_group_key: Option<String>,
    pub rows: Vec<LibraryTrackSummaryRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackDetailRecord {
    pub track_key: i64,
    pub item: MediaItemRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibrarySummaryStatsRecord {
    pub total_count: u64,
    pub total_size_bytes: u64,
    pub revision: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryCleanupReport {
    pub removed_media_count: u64,
    pub removed_analysis_task_count: u64,
    pub removed_history_count: u64,
    pub removed_session_count: u64,
    pub removed_queue_entry_count: u64,
    pub cleared_queue_state_count: u64,
    pub removed_playlist_item_count: u64,
    pub cleared_playlist_cover_count: u64,
    pub removed_cover_art_count: u64,
    pub removed_ncm_source_count: u64,
    #[serde(skip)]
    pub(crate) removed_runtime_paths: Vec<String>,
    #[serde(skip)]
    pub(crate) removed_session_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryRootDeleteRecord {
    pub root_path: String,
    pub cleanup: LibraryCleanupReport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryScanFinalizeRecord {
    pub track_count: u64,
    pub cleanup: LibraryCleanupReport,
}

#[derive(Debug, Clone)]
pub struct LibraryScanSnapshotRecord {
    pub media_id: String,
    pub mtime: Option<f64>,
    pub size_bytes: Option<u64>,
    pub cover_file_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylistRecord {
    pub playlist_id: String,
    pub name: String,
    pub description: Option<String>,
    pub cover_media_id: Option<String>,
    pub cover_has_cover_art: bool,
    pub cover_external_artwork_url: Option<String>,
    pub track_count: u64,
    pub created_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPlaylistDetailRecord {
    pub playlist: LocalPlaylistRecord,
    pub items: Vec<MediaItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaybackSessionRecord {
    pub session_id: i64,
    pub media_id: Option<String>,
    pub source_path: String,
    pub status: String,
    pub started_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
    pub ended_at_epoch_secs: Option<u64>,
    pub position_secs: Option<f64>,
    pub duration_secs: Option<f64>,
    pub volume: Option<f64>,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceConfigRecord {
    pub profile_key: String,
    pub device_id: Option<usize>,
    pub exclusive_mode: bool,
    pub updated_at_epoch_secs: u64,
    pub last_seen_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DspConfigRecord {
    pub config_key: String,
    pub payload: JsonValue,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueSnapshotRecord {
    pub current_entry_id: Option<i64>,
    pub current_track_path: Option<String>,
    pub pending_track_path: Option<String>,
    pub shuffle_enabled: bool,
    pub needs_preload: bool,
    pub pending_ready: bool,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryRootRecord {
    pub root_id: i64,
    pub source_key: Option<String>,
    pub source_path: String,
    pub source_kind: String,
    #[serde(default)]
    pub cue_encoding: String,
    pub display_name: String,
    pub scan_status: String,
    pub track_count: u64,
    pub last_scan_started_at_epoch_secs: Option<u64>,
    pub last_scan_finished_at_epoch_secs: Option<u64>,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueEntryRecord {
    pub track_id: Option<crate::TrackId>,
    pub online_user_id: Option<u64>,
    pub provider_metadata_json: Option<String>,
    pub queue_id: String,
    pub entry_id: i64,
    pub position_index: i64,
    pub shuffle_index: Option<i64>,
    pub source_path: String,
    pub source_key: Option<String>,
    pub source_identity: String,
    pub media_id: Option<String>,
    pub status: String,
    pub added_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct QueueEntryInput {
    pub online: Option<OnlineQueueTrack>,
    pub source_path: String,
    pub source_key: Option<String>,
    pub infer_source_key: bool,
}

#[derive(Debug, Clone)]
pub struct OnlineQueueTrack {
    pub track_id: crate::TrackId,
    pub user_id: Option<u64>,
    pub provider_metadata_json: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub artwork_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuePlacement {
    End,
    Next,
    After(Option<i64>),
    Before(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueMovePlacement {
    End,
    Next,
    Before(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueMutationResult {
    pub entry_ids: Vec<i64>,
    pub projection_requires_reload: bool,
}

impl QueueEntryInput {
    pub fn new(source_path: impl Into<String>) -> Self {
        Self {
            online: None,
            source_path: source_path.into(),
            source_key: None,
            infer_source_key: true,
        }
    }

    pub fn public(source_path: impl Into<String>) -> Self {
        Self {
            online: None,
            source_path: source_path.into(),
            source_key: None,
            infer_source_key: false,
        }
    }

    pub fn with_source_key(source_path: impl Into<String>, source_key: impl Into<String>) -> Self {
        Self {
            online: None,
            source_path: source_path.into(),
            source_key: Some(source_key.into()),
            infer_source_key: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebDavSourceRecord {
    pub source_key: String,
    pub display_name: String,
    pub base_url: String,
    pub username: Option<String>,
    pub is_default: bool,
    pub created_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone)]
pub struct StoredWebDavSource {
    pub source_key: String,
    pub display_name: String,
    pub config: WebDavConfig,
    pub is_default: bool,
    pub created_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NcmAccountRecord {
    pub user_id: i64,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    #[serde(skip_serializing)]
    pub cookie: String,
    pub has_cookie: bool,
    pub vip_type: Option<i64>,
    pub level: Option<i64>,
    pub signin_at_ms: Option<i64>,
    pub added_at_ms: i64,
    pub refreshed_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct NcmAccountUpsert {
    pub user_id: i64,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub cookie: String,
    pub vip_type: Option<i64>,
    pub level: Option<i64>,
    pub signin_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnlineTrackSourceRecord {
    pub media_id: String,
    pub source_path: String,
    pub track_id: crate::TrackId,
    pub source_page_url: Option<String>,
    pub resolved_at_epoch_secs: u64,
    pub scrobbled_at_epoch_secs: Option<u64>,
    pub scrobble_secs: Option<u64>,
}

/// Borrowed persistence input; task status and results are prepared atomically by the application.
pub struct AnalysisTaskWrite<'a> {
    pub task_id: u64,
    pub task_type: &'a str,
    pub source_path: &'a str,
    pub status: &'a str,
    pub store_result: bool,
    pub created_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
    pub result: Option<&'a serde_json::Value>,
    pub error: Option<&'a str>,
}

/// One SQLite read snapshot, including its durable content revision.
#[derive(Clone)]
pub struct LibraryCatalogRecord {
    pub stats: LibrarySummaryStatsRecord,
    pub tracks: Vec<LibraryTrackSummaryRecord>,
    pub folders: Vec<LibraryFolderSummaryRecord>,
    pub roots: Vec<LibraryRootRecord>,
}

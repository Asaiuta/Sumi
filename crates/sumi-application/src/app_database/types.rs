use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::decoder::TrackMetadata;
use crate::webdav::WebDavConfig;
use std::sync::Arc;

#[derive(Debug, Clone, thiserror::Error)]
pub enum DbError {
    #[error("App database lock poisoned while {context}")]
    LockPoisoned { context: &'static str },
    #[error("{context}: {source}")]
    Sqlite {
        context: &'static str,
        #[source]
        source: Arc<rusqlite::Error>,
    },
    #[error("{context}: {source}")]
    Json {
        context: &'static str,
        #[source]
        source: Arc<serde_json::Error>,
    },
    #[error("{context}: {source}")]
    Io {
        context: &'static str,
        #[source]
        source: Arc<std::io::Error>,
    },
    #[error("Application database invariant failed: {0}")]
    Invariant(&'static str),
}

pub type DbResult<T> = Result<T, DbError>;

#[derive(Debug, Clone, thiserror::Error)]
pub enum MediaMetadataBatchWriteError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("Media metadata validation failed: {0}")]
    Validation(String),
}

impl DbError {
    pub(crate) fn json(context: &'static str, source: serde_json::Error) -> Self {
        Self::Json {
            context,
            source: Arc::new(source),
        }
    }

    pub(crate) fn sqlite(context: &'static str, source: rusqlite::Error) -> Self {
        Self::Sqlite {
            context,
            source: Arc::new(source),
        }
    }

    pub(crate) fn io(context: &'static str, source: std::io::Error) -> Self {
        Self::Io {
            context,
            source: Arc::new(source),
        }
    }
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
    pub external_artwork_url: Option<String>,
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
    pub results: Vec<DbResult<String>>,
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
pub struct LibraryTrackDetailRecord {
    pub track_key: i64,
    pub item: MediaItemRecord,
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
pub struct QueueSnapshotRecord {
    pub current_entry_id: Option<i64>,
    pub current_track_path: Option<String>,
    pub pending_track_path: Option<String>,
    pub shuffle_enabled: bool,
    pub needs_preload: bool,
    pub pending_ready: bool,
    pub updated_at_epoch_secs: u64,
}

/// Source backing a persisted library root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryRootSourceKind {
    Local,
    #[serde(rename = "webdav")]
    WebDav,
}

impl LibraryRootSourceKind {
    pub fn from_db_str(value: &str) -> rusqlite::types::FromSqlResult<Self> {
        match value {
            "local" => Ok(Self::Local),
            "webdav" => Ok(Self::WebDav),
            _ => Err(unknown_library_root_db_value("source kind", value)),
        }
    }

    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::WebDav => "webdav",
        }
    }
}

impl rusqlite::types::FromSql for LibraryRootSourceKind {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Self::from_db_str(value.as_str()?)
    }
}

/// Durable lifecycle state for a library root scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryRootScanStatus {
    Idle,
    Queued,
    Running,
    Scanning,
    Completed,
    Partial,
    Error,
    Canceled,
}

impl LibraryRootScanStatus {
    pub fn from_db_str(value: &str) -> rusqlite::types::FromSqlResult<Self> {
        match value {
            "idle" => Ok(Self::Idle),
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "scanning" => Ok(Self::Scanning),
            "completed" => Ok(Self::Completed),
            "partial" => Ok(Self::Partial),
            "error" => Ok(Self::Error),
            "canceled" => Ok(Self::Canceled),
            _ => Err(unknown_library_root_db_value("scan status", value)),
        }
    }

    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Scanning => "scanning",
            Self::Completed => "completed",
            Self::Partial => "partial",
            Self::Error => "error",
            Self::Canceled => "canceled",
        }
    }
}

impl rusqlite::types::FromSql for LibraryRootScanStatus {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Self::from_db_str(value.as_str()?)
    }
}

fn unknown_library_root_db_value(
    field: &'static str,
    value: &str,
) -> rusqlite::types::FromSqlError {
    rusqlite::types::FromSqlError::Other(Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("Unknown library root {field}: {value}"),
    )))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryRootRecord {
    pub root_id: i64,
    pub source_key: Option<String>,
    pub source_path: String,
    pub source_kind: LibraryRootSourceKind,
    pub cue_encoding: String,
    pub display_name: String,
    pub scan_status: LibraryRootScanStatus,
    pub track_count: u64,
    pub last_scan_started_at_epoch_secs: Option<u64>,
    pub last_scan_finished_at_epoch_secs: Option<u64>,
    pub updated_at_epoch_secs: u64,
}

/// Lifecycle of one occurrence in the persistent playback queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueEntryStatus {
    Queued,
    Preloading,
    Playing,
    Played,
}

impl QueueEntryStatus {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Preloading => "preloading",
            Self::Playing => "playing",
            Self::Played => "played",
        }
    }
}

impl rusqlite::types::FromSql for QueueEntryStatus {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        match value.as_str()? {
            "queued" => Ok(Self::Queued),
            "preloading" => Ok(Self::Preloading),
            "playing" => Ok(Self::Playing),
            "played" => Ok(Self::Played),
            status => Err(rusqlite::types::FromSqlError::Other(Box::new(
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("Unknown queue entry status: {status}"),
                ),
            ))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueEntryRecord {
    pub source: QueueEntrySource,
    pub queue_id: String,
    pub entry_id: i64,
    pub position_index: i64,
    pub shuffle_index: Option<i64>,
    pub media_id: Option<String>,
    pub status: QueueEntryStatus,
    pub added_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum QueueEntrySource {
    OnlinePending {
        online: QueueOnlineIdentity,
    },
    MediaServer {
        access: QueueSourceAccess,
    },
    Path {
        path: String,
        access: QueueSourceAccess,
        online: Option<QueueOnlineIdentity>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QueueSourceAccess {
    Public,
    WebDav {
        source_key: String,
    },
    MediaServer {
        server_id: String,
        item_id: String,
        revision: u64,
    },
    /// The configured source was deleted; never infer different credentials.
    MissingWebDav,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueOnlineIdentity {
    pub track_id: crate::TrackId,
    pub user_id: Option<u64>,
    pub metadata: crate::track_metadata::ProviderTrackMetadata,
    pub display: crate::application::catalog::TrackDisplay,
}

impl QueueEntrySource {
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Path { path, .. } => Some(path),
            Self::OnlinePending { .. } | Self::MediaServer { .. } => None,
        }
    }

    pub fn online(&self) -> Option<&QueueOnlineIdentity> {
        match self {
            Self::Path { online, .. } => online.as_ref(),
            Self::OnlinePending { online } => Some(online),
            Self::MediaServer { .. } => None,
        }
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, Self::OnlinePending { .. })
    }

    pub fn source_key(&self) -> Option<&str> {
        match self {
            Self::Path {
                access: QueueSourceAccess::WebDav { source_key },
                ..
            } => Some(source_key),
            _ => None,
        }
    }

    pub(crate) fn resolve_to(&mut self, path: String) {
        *self = Self::Path {
            path,
            access: QueueSourceAccess::Public,
            online: self.online().cloned(),
        };
    }
}

impl QueueEntryRecord {
    pub fn track_id(&self) -> Option<crate::TrackId> {
        self.source.online().map(|online| online.track_id)
    }

    pub fn online_user_id(&self) -> Option<u64> {
        self.source.online().and_then(|online| online.user_id)
    }
}

#[derive(Debug, Clone)]
pub enum QueueEntryInput {
    Path {
        path: String,
        selection: QueueSourceSelection,
        online: Option<OnlineQueueTrack>,
    },
    OnlinePending(OnlineQueueTrack),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueSourceSelection {
    Public,
    WebDavInfer,
    WebDavExplicit(String),
    MediaServer {
        server_id: String,
        item_id: String,
        revision: u64,
    },
}

#[derive(Debug, Clone)]
pub struct OnlineQueueTrack {
    pub track_id: crate::TrackId,
    pub user_id: Option<u64>,
    pub provider_metadata: crate::track_metadata::ProviderTrackMetadata,
    pub display: crate::application::catalog::TrackDisplay,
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
    pub fn path(path: impl Into<String>, selection: QueueSourceSelection) -> Self {
        Self::Path {
            path: path.into(),
            selection,
            online: None,
        }
    }

    pub fn resolved_online(path: impl Into<String>, track: OnlineQueueTrack) -> Self {
        Self::Path {
            path: path.into(),
            selection: QueueSourceSelection::Public,
            online: Some(track),
        }
    }

    pub fn online_pending(track: OnlineQueueTrack) -> Self {
        Self::OnlinePending(track)
    }

    pub fn online_track(&self) -> Option<&OnlineQueueTrack> {
        match self {
            Self::Path {
                selection: QueueSourceSelection::MediaServer { .. },
                ..
            } => None,
            Self::Path { online, .. } => online.as_ref(),
            Self::OnlinePending(track) => Some(track),
        }
    }

    pub fn media_path(&self) -> Option<&str> {
        match self {
            Self::Path {
                selection: QueueSourceSelection::MediaServer { .. },
                ..
            } => None,
            Self::Path { path, .. } => Some(path),
            Self::OnlinePending(_) => None,
        }
    }

    pub fn media_server(
        server_id: impl Into<String>,
        item_id: impl Into<String>,
        revision: u64,
    ) -> Self {
        Self::Path {
            path: String::new(),
            selection: QueueSourceSelection::MediaServer {
                server_id: server_id.into(),
                item_id: item_id.into(),
                revision,
            },
            online: None,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaServerProtocol {
    Subsonic,
    Navidrome,
    Jellyfin,
    Emby,
}

impl MediaServerProtocol {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Subsonic => "subsonic",
            Self::Navidrome => "navidrome",
            Self::Jellyfin => "jellyfin",
            Self::Emby => "emby",
        }
    }

    pub fn from_db_str(value: &str) -> rusqlite::types::FromSqlResult<Self> {
        match value {
            "subsonic" => Ok(Self::Subsonic),
            "navidrome" => Ok(Self::Navidrome),
            "jellyfin" => Ok(Self::Jellyfin),
            "emby" => Ok(Self::Emby),
            _ => Err(rusqlite::types::FromSqlError::Other(Box::new(
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("Unknown media server protocol: {value}"),
                ),
            ))),
        }
    }
}

impl rusqlite::types::FromSql for MediaServerProtocol {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Self::from_db_str(value.as_str()?)
    }
}

impl rusqlite::types::ToSql for MediaServerProtocol {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(rusqlite::types::ToSqlOutput::Borrowed(
            rusqlite::types::ValueRef::Text(self.as_db_str().as_bytes()),
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaServerRecord {
    pub server_id: String,
    pub protocol: MediaServerProtocol,
    pub origin: String,
    pub display_name: String,
    pub username: Option<String>,
    pub is_default: bool,
    pub revision: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MediaServerConfig {
    pub server_id: String,
    pub protocol: MediaServerProtocol,
    pub origin: String,
    pub base_path: String,
    pub display_name: String,
    pub username: Option<String>,
    pub secret: Option<String>,
    pub is_default: bool,
    pub revision: u64,
}

impl std::fmt::Debug for MediaServerConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MediaServerConfig")
            .field("server_id", &self.server_id)
            .field("protocol", &self.protocol)
            .field("origin", &self.origin)
            .field("base_path", &self.base_path)
            .field("display_name", &self.display_name)
            .field("username", &self.username)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field("is_default", &self.is_default)
            .field("revision", &self.revision)
            .finish()
    }
}

pub type StoredMediaServerConfig = MediaServerConfig;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaServerUpsert {
    pub server_id: String,
    pub protocol: MediaServerProtocol,
    pub origin: String,
    pub base_path: String,
    pub display_name: String,
    pub username: Option<String>,
    pub secret: Option<String>,
    pub is_default: bool,
}

impl std::fmt::Debug for MediaServerUpsert {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MediaServerUpsert")
            .field("server_id", &self.server_id)
            .field("protocol", &self.protocol)
            .field("origin", &self.origin)
            .field("base_path", &self.base_path)
            .field("display_name", &self.display_name)
            .field("username", &self.username)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field("is_default", &self.is_default)
            .finish()
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum MediaServerError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("Invalid media server input: {0}")]
    InvalidInput(String),
    #[error("Media server conflict: {0}")]
    Conflict(String),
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

/// Facts and roots from one SQLite read transaction; catalog projection runs after release.
pub(crate) struct LibraryCatalogSnapshot {
    pub revision: String,
    pub tracks: Vec<crate::library_catalog::TrackFacts>,
    pub roots: Vec<LibraryRootRecord>,
}

pub(crate) struct LibraryOrderedPage {
    pub summary: std::sync::Arc<crate::library_catalog::summary::CatalogSummary>,
    pub tracks: Vec<crate::library_catalog::TrackFacts>,
}

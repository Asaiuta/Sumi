//! Application-owned state. Executable adapters use typed services; mutable
//! database and player handles remain private to this package.

use super::analysis::{AnalysisCancelToken, AnalysisRuntime};
use super::playback;
use crate::{
    app_database::AppDatabase,
    audio_settings::AudioSettingsCoordinator,
    loudness_db::LoudnessDatabase,
    player::{AudioPlayer, SharedState},
    runtime::RuntimePaths,
    webdav::WebDavConfig,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{atomic::AtomicU64, Arc},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

/// Application state shared across handlers
/// NetEase Cloud Music integration state: upstream client, resolved-audio
/// cache, and app-level online settings.
pub struct OnlineDomainState {
    pub(super) uploads: super::cloud_upload::Queue,
    pub(crate) radio: super::ncm::radio::Radio,
    pub(crate) daily: super::ncm::daily::DailyRequests,
    pub(crate) account_revision: AtomicU64,
    pub(crate) jobs: Arc<super::jobs::Jobs>,
    pub(crate) cache_jobs: Arc<super::jobs::Jobs>,
    pub ncm_client: Arc<ncm_api_rs::ApiClient>,
    /// On-disk cache for resolved NCM audio streams (background download +
    /// LRU eviction). Independent of the decoder frame cache.
    pub ncm_audio_cache: Arc<crate::application::online::audio_cache::NcmAudioCache>,
    /// Application-level online settings (NCM cache / quality fallback / trial).
    pub online_settings: Arc<super::settings_file::SettingsFile<super::online::OnlineSettings>>,
}

pub struct AppState {
    pub(crate) changes: super::changes::Changes,
    pub(crate) event_jobs: super::ordered::OrderedJobs,
    pub(crate) event_failure: Mutex<Option<super::AppError>>,
    pub(crate) closing: crate::application::jobs::Cancellation,
    pub(crate) control: crate::application::ordered::OrderedJobs,
    pub(crate) db_jobs: Arc<crate::application::jobs::Jobs>,
    pub(crate) lyric_library: super::assets::library::LocalLyricLibrary,
    pub(crate) tag_jobs: crate::application::jobs::Jobs,
    /// Serializes commands and access to control-owned settings.
    pub(crate) player: Mutex<AudioPlayer>,
    /// Same runtime as `player`; telemetry and atomic controls do not take its mutex.
    pub(crate) player_shared: Arc<SharedState>,
    pub webdav_config: Mutex<WebDavConfig>,
    pub app_db: Arc<AppDatabase>,
    /// Single writer for persistent and runtime audio settings.
    pub audio_settings: AudioSettingsCoordinator,
    /// Analysis and scan job state.
    pub analysis: AnalysisState,
    pub(crate) library_watch: super::library_watch::WatchState,
    /// Playback-specific domain state.
    pub playback: PlaybackDomainState,
    /// NetEase Cloud Music integration state.
    pub online: OnlineDomainState,
    pub(crate) download_settings:
        super::settings_file::SettingsFile<super::downloads::DownloadSettings>,
    pub(crate) downloads: super::downloads::DownloadState,
    /// Runtime directories and files, retained for local diagnostics without
    /// exposing their absolute paths.
    pub runtime_paths: RuntimePaths,
}

/// Analysis/runtime state grouped away from the rest of the application domain
/// so handlers only touch the concerns they actually need.
pub struct AnalysisState {
    pub(crate) automix_cache:
        Mutex<HashMap<super::analysis::automix::AutomixCacheKey, audio_automix::AutomixAnalysis>>,
    pub(crate) background_jobs: super::jobs::Jobs,
    pub(crate) scan_jobs: super::jobs::Jobs,
    pub(crate) library_scans: Mutex<super::analysis::library_scheduler::LibraryScanScheduler>,
    /// Database for pre-computed loudness metadata
    pub loudness_db: Option<Arc<LoudnessDatabase>>,
    /// Dedicated runtime for CPU/IO-heavy analysis jobs
    pub analysis_runtime: Arc<AnalysisRuntime>,
    /// Concurrency guard for analysis jobs to avoid starving playback/control plane
    pub analysis_semaphore: Arc<Semaphore>,
    /// Configured analysis concurrency limit.
    pub analysis_max_concurrency: usize,
    /// Concurrency guard for full library scans.
    pub library_scan_semaphore: Arc<Semaphore>,
    /// Configured library scan concurrency limit.
    pub library_scan_max_concurrency: usize,
    /// Max metadata worker threads used by one local library scan.
    pub library_scan_max_workers: usize,
    /// Max sidecar cover-art bytes read during library scans.
    pub library_scan_cover_max_bytes: u64,
    /// Background scan task records
    pub scan_tasks: Mutex<HashMap<u64, super::analysis::tasks::TaskRecord>>,
    /// Cancellation handles for running background scan tasks.
    pub(crate) scan_task_cancels: Mutex<HashMap<u64, AnalysisCancelToken>>,
    /// Task id counter
    pub scan_task_counter: AtomicU64,
    /// Max retained scan task records
    pub scan_task_max_entries: usize,
    /// TTL for finished scan task records in seconds
    pub scan_task_ttl_secs: u64,
    /// Max runtime cache footprint in bytes before cleanup prunes oldest cache files.
    pub cache_max_bytes: u64,
    /// Milliseconds from server entry to ready signal.
    pub startup_ready_ms: AtomicU64,
    /// Max time for one analysis job before timeout
    pub analysis_task_timeout_secs: u64,
    /// Last observed WebDAV browse latency in milliseconds.
    pub webdav_last_latency_ms: AtomicU64,
    /// Highest observed WebDAV browse latency in milliseconds for this process.
    pub webdav_max_latency_ms: AtomicU64,
    /// Count of WebDAV browse attempts in this process.
    pub webdav_request_count: AtomicU64,
    /// Count of WebDAV browse failures in this process.
    pub webdav_error_count: AtomicU64,
}

/// Playback-domain state that is shared by handlers and the playback supervisor.
pub struct PlaybackDomainState {
    pub(crate) heartbeat_user: AtomicU64,
    pub(crate) ab_loop: playback::ab_loop::AbLoopSupervisor,
    pub(crate) sleep_timer: playback::sleep_timer::SleepTimer,
    pub(crate) queue_preparation: Mutex<Option<(i64, u64, u64)>>,
    pub(crate) queue_source_refresh_attempt: Mutex<Option<(i64, u64)>>,
    pub(crate) queue_load_autoplay: std::sync::atomic::AtomicBool,
    pub(crate) ir_intent: AtomicU64,
    pub(crate) jobs: super::jobs::Jobs,
    pub(crate) intent: AtomicU64,
    /// Active playback session id in the domain database
    pub active_session_id: Mutex<Option<i64>>,
    /// Prebuilt playback control events fanned out to all WebSocket sessions.
    pub events: tokio::sync::broadcast::Sender<super::messages::Event>,
    /// Backend-owned NCM scrobble session accumulator
    pub ncm_scrobble: Mutex<NcmScrobbleState>,
    pub(crate) listening: Mutex<playback::listening::ListeningState>,
}

#[derive(Default)]
pub struct NcmScrobbleState {
    pub sessions: HashMap<i64, NcmScrobbleSession>,
}

pub struct NcmScrobbleSession {
    pub source_path: String,
    pub song_id: u64,
    pub accumulated: Duration,
    pub segment_started_at: Option<Instant>,
}

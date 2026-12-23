//! Application-owned state. Executable adapters use typed services; mutable
//! database and player handles remain private to this package.

use super::analysis::AnalysisRuntime;
use super::playback;
use crate::{
    app_database::AppDatabase,
    audio_settings::AudioSettingsCoordinator,
    loudness_db::LoudnessDatabase,
    player::{AudioPlayer, SharedState},
    runtime::RuntimePaths,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use sumi_ncm_api::NcmScrobbleSourceKind;

/// Application state shared across handlers
/// NetEase Cloud Music integration state: upstream client, resolved-audio
/// cache, and app-level online settings.
pub struct OnlineDomainState {
    pub(super) stream_qualities: Mutex<super::online::StreamQualities>,
    pub(super) motion_cache_epoch: AtomicU64,
    pub(super) cover_cache_epoch: AtomicU64,
    pub(super) remote_cover_writes: AtomicU64,
    pub(super) uploads: super::cloud_upload::Queue,
    pub(crate) daily: super::ncm::daily::DailyRequests,
    pub(crate) account_revision: AtomicU64,
    pub(super) account_renewal: Mutex<Option<(u64, Instant)>>,
    pub(crate) jobs: Arc<super::jobs::Jobs>,
    pub(crate) cache_jobs: Arc<super::jobs::Jobs>,
    pub ncm_client: Arc<sumi_ncm_api::NcmApiClient>,
    /// On-disk cache for resolved NCM audio streams (background download +
    /// LRU eviction). Independent of the decoder frame cache.
    pub ncm_audio_cache: Arc<crate::application::online::audio_cache::NcmAudioCache>,
    /// Application-level online settings (NCM cache / quality fallback / trial).
    pub online_settings: Arc<super::settings_file::SettingsFile<super::online::OnlineSettings>>,
}

pub(crate) struct NetworkDomainState {
    pub(crate) settings: Arc<super::settings_file::SettingsFile<super::network::NetworkSettings>>,
    pub(crate) clients: arc_swap::ArcSwap<super::network::NetworkHttpClients>,
}

pub struct AppState {
    pub(crate) changes: Arc<super::changes::Changes>,
    pub(crate) event_jobs: super::ordered::OrderedJobs,
    pub(crate) event_failure: Mutex<Option<super::AppError>>,
    pub(crate) closing: crate::application::jobs::Cancellation,
    pub(crate) control: crate::application::ordered::OrderedJobs,
    pub(crate) db_jobs: Arc<crate::application::jobs::Jobs>,
    pub(crate) lyric_library: super::assets::library::LocalLyricLibrary,
    pub(crate) tag_jobs: crate::application::jobs::Jobs,
    pub(crate) recognition_jobs: Arc<super::jobs::Jobs>,
    /// Serializes commands and access to control-owned settings.
    pub(crate) player: Mutex<AudioPlayer>,
    /// Same runtime as `player`; telemetry and atomic controls do not take its mutex.
    pub(crate) player_shared: Arc<SharedState>,
    pub(crate) webdav: super::webdav::WebDavState,
    pub app_db: Arc<AppDatabase>,
    /// Single writer for persistent and runtime audio settings.
    pub audio_settings: AudioSettingsCoordinator,
    pub(crate) analysis: AnalysisState,
    pub(crate) analysis_tasks: super::analysis::tasks::TaskRegistry,
    pub(crate) library_scans: super::analysis::library_scheduler::LibraryScans,
    /// Runtime-wide diagnostics and cache policy.
    pub(crate) startup_ready_ms: AtomicU64,
    pub(crate) cache_max_bytes: u64,
    pub(crate) library_watch: super::library_watch::WatchState,
    /// Playback-specific domain state.
    pub playback: PlaybackDomainState,
    /// NetEase Cloud Music integration state.
    pub online: OnlineDomainState,
    pub(crate) download_settings:
        super::settings_file::SettingsFile<crate::download::DownloadSettings>,
    pub(crate) downloads: super::downloads::DownloadState,
    pub(crate) network: NetworkDomainState,
    pub(crate) lastfm: Arc<super::lastfm_integration::LastFmIntegration>,
    pub(crate) lastfm_jobs: Arc<super::jobs::Jobs>,
    pub(crate) lastfm_settings: super::lastfm_settings::Store,
    pub(crate) media_server_jobs: Arc<super::jobs::Jobs>,
    /// Runtime directories and files, retained for local diagnostics without
    /// exposing their absolute paths.
    pub runtime_paths: RuntimePaths,
}

/// Audio analysis data and its owned workers. Library scheduling, task history,
/// and unrelated services have separate owners on AppState.
pub(crate) struct AnalysisState {
    pub(crate) background_jobs: super::jobs::Jobs,
    pub(crate) loudness_db: Option<Arc<LoudnessDatabase>>,
    pub(crate) runtime: Arc<AnalysisRuntime>,
}

/// Opaque generation captured by asynchronous playback work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::application) struct PlaybackIntentToken(u64);

/// Atomic playback generation. The counter never leaves this module; callers
/// can only capture an opaque token and ask whether it is still current.
pub(in crate::application) struct PlaybackIntent {
    value: AtomicU64,
}

impl Default for PlaybackIntent {
    fn default() -> Self {
        Self {
            value: AtomicU64::new(0),
        }
    }
}

impl PlaybackIntent {
    fn advance(&self) -> PlaybackIntentToken {
        PlaybackIntentToken(self.value.fetch_add(1, Ordering::AcqRel) + 1)
    }

    fn current(&self) -> PlaybackIntentToken {
        PlaybackIntentToken(self.value.load(Ordering::Acquire))
    }

    fn is_current(&self, token: PlaybackIntentToken) -> bool {
        self.value.load(Ordering::Acquire) == token.0
    }

    fn is_initial(&self) -> bool {
        self.value.load(Ordering::Acquire) == 0
    }
}

/// Playback-domain state that is shared by handlers and the playback supervisor.
pub struct PlaybackDomainState {
    pub(crate) radio: playback::radio::Radio,
    pub(crate) heartbeat_user: AtomicU64,
    pub(crate) ab_loop: playback::ab_loop::AbLoopSupervisor,
    pub(crate) sleep_timer: playback::sleep_timer::SleepTimer,
    pub(crate) queue_preparation: Mutex<Option<playback::queue_source::PendingQueuePreparation>>,
    pub(crate) queue_source_refresh_attempt:
        Mutex<Option<playback::queue_source::QueueSourceRefreshId>>,
    pub(crate) jobs: super::jobs::Jobs,
    pub(in crate::application) intent: PlaybackIntent,
    /// Active playback session id in the domain database
    pub active_session_id: Mutex<Option<i64>>,
    /// Backend-owned NCM scrobble session accumulator
    pub ncm_scrobble: Mutex<NcmScrobbleState>,
    pub(crate) ncm_scrobble_jobs: super::jobs::Jobs,
    pub(crate) lastfm_scrobble: Mutex<HashMap<i64, playback::lastfm_dispatch::TrackedSession>>,
    pub(crate) listening: Mutex<playback::listening::ListeningState>,
}

impl PlaybackDomainState {
    pub(in crate::application) fn advance_intent(&self) -> PlaybackIntentToken {
        let token = self.intent.advance();
        if let Some(pending) = self.queue_preparation.lock().take() {
            pending.cancel();
        }
        token
    }

    pub(in crate::application) fn current_intent(&self) -> PlaybackIntentToken {
        self.intent.current()
    }

    pub(in crate::application) fn is_intent_current(&self, token: PlaybackIntentToken) -> bool {
        self.intent.is_current(token)
    }

    pub(in crate::application) fn is_intent_initial(&self) -> bool {
        self.intent.is_initial()
    }
}

#[derive(Default)]
pub struct NcmScrobbleState {
    pub sessions: HashMap<i64, NcmScrobbleSession>,
    pub generation: u64,
    #[cfg(test)]
    pub(crate) reports: Vec<(super::online::NcmScrobbleMode, u64, Option<u64>)>,
}

impl NcmScrobbleState {
    pub(crate) fn discard_sessions(&mut self) {
        self.sessions.clear();
        self.generation = self.generation.wrapping_add(1);
    }
}

#[derive(Clone)]
pub struct NcmScrobbleSession {
    pub source_path: String,
    pub song_id: u64,
    /// Account that owned the playback round when it started. A later login
    /// must not receive a report for this round.
    pub account_user_id: i64,
    pub mode: super::online::NcmScrobbleMode,
    pub started: bool,
    pub duration_secs: u64,
    pub bitrate: u32,
    pub level: String,
    pub source_id: u64,
    pub source_type: NcmScrobbleSourceKind,
    pub accumulated: Duration,
    pub segment_started_at: Option<Instant>,
}

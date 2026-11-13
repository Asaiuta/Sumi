//! Local fixtures for application and adapter tests.
use super::{analysis::AnalysisRuntime, state::*};
use crate::{
    app_database::AppDatabase, audio_settings::AudioSettingsCoordinator, player::AudioPlayer,
    runtime::RuntimePaths, webdav::WebDavConfig,
};
use audio_runtime_paths::FILE_ONLINE_SETTINGS;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{atomic::AtomicU64, Arc},
};
use tokio::sync::Semaphore;

pub(crate) fn test_app_state_for_analysis(
    temp_dir: &std::path::Path,
    analysis_timeout_secs: u64,
    analysis_concurrency: usize,
) -> Arc<AppState> {
    let runtime_paths = RuntimePaths {
        app_data_dir: temp_dir.to_path_buf(),
        cache_dir: temp_dir.join("cache"),
        log_dir: temp_dir.join("logs"),
        settings_path: temp_dir.join("settings.json"),
        loudness_db_path: temp_dir.join("loudness.db"),
        app_db_path: temp_dir.join("app.db"),
    };
    runtime_paths.ensure().unwrap();

    let app_db = Arc::new(AppDatabase::in_memory().unwrap());
    let analysis_runtime = Arc::new(
        AnalysisRuntime::start(analysis_concurrency.max(1), analysis_concurrency.max(1)).unwrap(),
    );
    let job_runtime = analysis_runtime.handle().expect("test runtime");
    let db_jobs = Arc::new(crate::application::jobs::Jobs::new(job_runtime.clone(), 64));
    Arc::new(AppState {
        changes: crate::application::changes::Changes::default(),
        event_jobs: crate::application::ordered::OrderedJobs::new("lyne-test-events", 8)
            .expect("test event queue"),
        event_failure: Mutex::new(None),
        closing: crate::application::jobs::Cancellation::default(),
        control: crate::application::ordered::OrderedJobs::new("lyne-test-control", 64)
            .expect("test control queue"),
        db_jobs: Arc::clone(&db_jobs),
        player: Mutex::new(
            AudioPlayer::new(crate::config::EngineSettings::default()).expect("player"),
        ),
        webdav_config: Mutex::new(WebDavConfig::default()),
        app_db,
        audio_settings: AudioSettingsCoordinator::new(crate::settings::create_settings_manager(
            &runtime_paths.settings_path,
        )),
        analysis: AnalysisState {
            background_jobs: crate::application::jobs::Jobs::new(
                job_runtime.clone(),
                analysis_concurrency.max(1),
            ),
            scan_jobs: crate::application::jobs::Jobs::new(job_runtime.clone(), 1),
            loudness_db: None,
            analysis_runtime,
            analysis_semaphore: Arc::new(Semaphore::new(analysis_concurrency.max(1))),
            analysis_max_concurrency: analysis_concurrency.max(1),
            library_scan_semaphore: Arc::new(Semaphore::new(1)),
            library_scan_max_concurrency: 1,
            library_scan_max_workers: 1,
            library_scan_cover_max_bytes: 1024 * 1024,
            automix_cache: Mutex::new(HashMap::new()),
            scan_tasks: Mutex::new(HashMap::new()),
            scan_task_cancels: Mutex::new(HashMap::new()),
            scan_task_counter: AtomicU64::new(0),
            scan_task_max_entries: 8,
            scan_task_ttl_secs: 60,
            cache_max_bytes: 1024 * 1024,
            startup_ready_ms: AtomicU64::new(0),
            analysis_task_timeout_secs: analysis_timeout_secs.max(1),
            webdav_last_latency_ms: AtomicU64::new(0),
            webdav_max_latency_ms: AtomicU64::new(0),
            webdav_request_count: AtomicU64::new(0),
            webdav_error_count: AtomicU64::new(0),
        },
        playback: PlaybackDomainState {
            jobs: crate::application::jobs::Jobs::new(job_runtime.clone(), 8),
            intent: AtomicU64::new(0),
            ir_intent: AtomicU64::new(0),
            active_session_id: Mutex::new(None),
            events: crate::application::messages::channel(),
            ncm_scrobble: Mutex::new(NcmScrobbleState::default()),
            listening: Mutex::new(Default::default()),
        },
        online: OnlineDomainState {
            account_revision: std::sync::atomic::AtomicU64::new(0),
            jobs: Arc::new(crate::application::jobs::Jobs::new(job_runtime.clone(), 32)),
            cache_jobs: Arc::new(crate::application::jobs::Jobs::new(job_runtime, 2)),
            ncm_client: Arc::new(ncm_api_rs::create_client(None)),
            ncm_audio_cache: Arc::new(crate::application::online::audio_cache::NcmAudioCache::new(
                runtime_paths.cache_dir.join("ncm-audio"),
                crate::application::online::audio_cache::DEFAULT_NCM_AUDIO_CACHE_MAX_BYTES,
                true,
            )),
            online_settings: Arc::new(crate::application::online::OnlineSettingsManager::load(
                runtime_paths.app_data_dir.join(FILE_ONLINE_SETTINGS),
            )),
        },
        runtime_paths,
    })
}

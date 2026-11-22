//! Explicit application construction, independent of any listening socket.
use super::state_view::restore_domain_state;
use super::{
    analysis::AnalysisRuntime,
    jobs::Jobs,
    state::{AnalysisState, AppState, NcmScrobbleState, OnlineDomainState, PlaybackDomainState},
};
use crate::{
    app_database::AppDatabase, audio_settings::AudioSettingsCoordinator, config::ResolvedConfig,
    loudness_db::LoudnessDatabase, player::AudioPlayer, runtime::RuntimePaths,
    settings::SharedSettingsManager, webdav::WebDavConfig,
};
use audio_runtime_paths::FILE_ONLINE_SETTINGS;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{atomic::AtomicU64, Arc},
};
use tokio::sync::Semaphore;

pub(crate) fn create_state(
    config: &ResolvedConfig,
    settings_manager: SharedSettingsManager,
    runtime_paths: RuntimePaths,
    closing: super::jobs::Cancellation,
) -> std::io::Result<Arc<AppState>> {
    let migration_webdav_fallback = config
        .server
        .webdav_fallback
        .as_ref()
        .map(|fallback| fallback.base_url.as_str());
    let app_db = Arc::new(
        AppDatabase::open_with_webdav_fallback(
            &runtime_paths.app_db_path,
            migration_webdav_fallback,
        )
        .map_err(std::io::Error::other)?,
    );

    // Load WebDAV config from domain database first, then env fallback.
    let webdav_fallback_config = || -> WebDavConfig {
        config
            .server
            .webdav_fallback
            .as_ref()
            .map(|fallback| WebDavConfig {
                base_url: fallback.base_url.clone(),
                username: fallback.username.clone(),
                password: fallback.password.clone(),
            })
            .unwrap_or_default()
    };
    let webdav_config = match app_db.load_primary_webdav_source() {
        Ok(Some(cfg)) if cfg.is_configured() => cfg,
        Ok(_) => webdav_fallback_config(),
        Err(e) => {
            log::warn!(
                "Failed to load primary WebDAV source from app db: {}. Using env fallback.",
                e
            );
            webdav_fallback_config()
        }
    };

    // Initialize loudness database.
    let loudness_db = match LoudnessDatabase::open(&runtime_paths.loudness_db_path) {
        Ok(db) => {
            log::info!(
                "Loudness database opened: {}",
                runtime_paths.loudness_db_path.display()
            );
            Some(Arc::new(db))
        }
        Err(e) => {
            log::warn!(
                "Failed to open loudness database: {}. Loudness caching disabled.",
                e
            );
            None
        }
    };

    // Create player with config
    let player = AudioPlayer::with_runtime(
        config.settings.clone(),
        loudness_db.clone(),
        runtime_paths.cache_dir.clone(),
        config.server.cache_max_bytes,
    )
    .map_err(|error| {
        std::io::Error::other(format!("Failed to initialize audio player: {error}"))
    })?;
    let queue_snapshot = app_db.get_queue_snapshot().map_err(std::io::Error::other)?;
    if let Some(snapshot) = queue_snapshot {
        if let Some(entry_id) = snapshot.current_entry_id {
            if app_db
                .queue_entry_exists("active", entry_id)
                .map_err(std::io::Error::other)?
            {
                player
                    .shared_state()
                    .set_current_queue_entry_id(Some(entry_id));
            }
        }
        if snapshot.shuffle_enabled {
            player.set_shuffle_mode(crate::player::ShuffleMode::On);
        }
    }

    let analysis_parallelism = config.server.analysis_max_concurrency;
    let analysis_blocking_threads = config.server.analysis_max_blocking_threads;
    let analysis_runtime = AnalysisRuntime::start(analysis_blocking_threads, analysis_parallelism)
        .map_err(std::io::Error::other)?;

    log::info!(
        "Analysis worker pool initialized: concurrency_limit={}, max_blocking_threads={}",
        analysis_parallelism,
        analysis_blocking_threads
    );
    log::info!(
        "Runtime paths active: data='{}', cache='{}', logs='{}', app_db='{}'",
        runtime_paths.app_data_dir.display(),
        runtime_paths.cache_dir.display(),
        runtime_paths.log_dir.display(),
        runtime_paths.app_db_path.display()
    );

    let ncm_client = Arc::new(ncm_api_rs::create_client(None));

    let online_settings = Arc::new(super::settings_file::SettingsFile::<
        super::online::OnlineSettings,
    >::load(
        runtime_paths.app_data_dir.join(FILE_ONLINE_SETTINGS)
    ));
    let online_cfg = online_settings.get();

    let db_jobs = Arc::new(Jobs::new(tokio::runtime::Handle::current(), 64));
    let state = Arc::new(AppState {
        changes: crate::application::changes::Changes::default(),
        event_jobs: super::ordered::OrderedJobs::new("lyne-events", 8)
            .map_err(std::io::Error::other)?,
        event_failure: Mutex::new(None),
        closing,
        control: super::ordered::OrderedJobs::new("lyne-control", 64)
            .map_err(std::io::Error::other)?,
        db_jobs: Arc::clone(&db_jobs),
        lyric_library: Default::default(),
        tag_jobs: Jobs::new(tokio::runtime::Handle::current(), 1),
        player: Mutex::new(player),
        webdav_config: Mutex::new(webdav_config),
        app_db,
        audio_settings: AudioSettingsCoordinator::new(settings_manager),
        analysis: AnalysisState {
            background_jobs: Jobs::new(tokio::runtime::Handle::current(), analysis_parallelism),
            scan_jobs: Jobs::new(
                tokio::runtime::Handle::current(),
                config.server.library_scan_max_concurrency
                    + super::analysis::library_scheduler::MAX_PENDING_SCANS,
            ),
            library_scans: Mutex::default(),
            loudness_db,
            analysis_runtime: Arc::new(analysis_runtime),
            analysis_semaphore: Arc::new(Semaphore::new(analysis_parallelism)),
            analysis_max_concurrency: analysis_parallelism,
            library_scan_semaphore: Arc::new(Semaphore::new(
                config.server.library_scan_max_concurrency,
            )),
            library_scan_max_concurrency: config.server.library_scan_max_concurrency,
            library_scan_max_workers: config.server.library_scan_max_workers,
            library_scan_cover_max_bytes: config.server.library_scan_cover_max_bytes,
            automix_cache: Mutex::new(HashMap::new()),
            scan_tasks: Mutex::new(HashMap::new()),
            scan_task_cancels: Mutex::new(HashMap::new()),
            scan_task_counter: AtomicU64::new(0),
            scan_task_max_entries: config.server.scan_task_max_entries,
            scan_task_ttl_secs: config.server.scan_task_ttl_secs,
            cache_max_bytes: config.server.cache_max_bytes,
            startup_ready_ms: AtomicU64::new(0),
            analysis_task_timeout_secs: config.server.analysis_task_timeout_secs,
            webdav_last_latency_ms: AtomicU64::new(0),
            webdav_max_latency_ms: AtomicU64::new(0),
            webdav_request_count: AtomicU64::new(0),
            webdav_error_count: AtomicU64::new(0),
        },
        playback: PlaybackDomainState {
            heartbeat_user: AtomicU64::new(0),
            ab_loop: Default::default(),
            sleep_timer: Default::default(),
            queue_preparation: Mutex::new(None),
            queue_source_refresh_attempt: Mutex::new(None),
            queue_load_autoplay: std::sync::atomic::AtomicBool::new(false),
            jobs: Jobs::new(tokio::runtime::Handle::current(), 8),
            intent: AtomicU64::new(0),
            ir_intent: AtomicU64::new(0),
            active_session_id: Mutex::new(None),
            events: crate::application::messages::channel(),
            ncm_scrobble: Mutex::new(NcmScrobbleState::default()),
            listening: Mutex::new(Default::default()),
        },
        online: OnlineDomainState {
            radio: Default::default(),
            daily: Default::default(),
            account_revision: std::sync::atomic::AtomicU64::new(0),
            uploads: Default::default(),
            jobs: Arc::new(Jobs::new(tokio::runtime::Handle::current(), 32)),
            cache_jobs: Arc::new(Jobs::new(tokio::runtime::Handle::current(), 2)),
            ncm_client: Arc::clone(&ncm_client),
            ncm_audio_cache: Arc::new(crate::application::online::audio_cache::NcmAudioCache::new(
                runtime_paths.cache_dir.clone(),
                online_cfg.cache_max_bytes,
                online_cfg.cache_enabled,
            )),
            online_settings,
        },
        downloads: Default::default(),
        download_settings: super::settings_file::SettingsFile::load(
            runtime_paths
                .app_data_dir
                .join(audio_runtime_paths::FILE_DOWNLOAD_SETTINGS),
        ),
        library_watch: super::library_watch::WatchState::load(&runtime_paths.app_data_dir),
        runtime_paths: runtime_paths.clone(),
    });

    let highest_task_id = state
        .app_db
        .recover_analysis_tasks()
        .map_err(std::io::Error::other)?;
    state
        .analysis
        .scan_task_counter
        .store(highest_task_id, std::sync::atomic::Ordering::Relaxed);
    state
        .app_db
        .prune_daily_archive()
        .map_err(std::io::Error::other)?;
    restore_domain_state(&state);
    Ok(state)
}

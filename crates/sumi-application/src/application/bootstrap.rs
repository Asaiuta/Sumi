//! Explicit application construction, independent of any listening socket.
use super::restoration::restore_domain_state;
use super::{
    analysis::AnalysisRuntime,
    jobs::Jobs,
    state::{AnalysisState, AppState, NcmScrobbleState, OnlineDomainState, PlaybackDomainState},
};
use crate::{
    app_database::AppDatabase, audio_settings::AudioSettingsCoordinator, config::EngineSettings,
    loudness_db::LoudnessDatabase, player::AudioPlayer, runtime::RuntimePaths,
    settings::SharedSettingsManager, webdav::WebDavConfig,
};
use audio_runtime_paths::FILE_ONLINE_SETTINGS;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{atomic::AtomicU64, Arc},
};

pub(crate) fn create_state(
    engine_settings: &EngineSettings,
    limits: &super::RuntimeLimits,
    webdav_fallback: Option<WebDavConfig>,
    settings_manager: SharedSettingsManager,
    runtime_paths: RuntimePaths,
    closing: super::jobs::Cancellation,
) -> std::io::Result<Arc<AppState>> {
    let app_db =
        Arc::new(AppDatabase::open(&runtime_paths.app_db_path).map_err(std::io::Error::other)?);

    // Load WebDAV config from domain database first, then env fallback.
    let webdav_config = match app_db.load_primary_webdav_source() {
        Ok(Some(cfg)) if cfg.is_configured() => cfg,
        Ok(_) => webdav_fallback.unwrap_or_default(),
        Err(e) => {
            log::warn!(
                "Failed to load primary WebDAV source from app db: {}. Using env fallback.",
                e
            );
            webdav_fallback.unwrap_or_default()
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
    let player = AudioPlayer::with_runtime(engine_settings.clone(), loudness_db.clone()).map_err(
        |error| std::io::Error::other(format!("Failed to initialize audio player: {error}")),
    )?;
    let player_shared = player.shared_state();
    let queue_snapshot = app_db.get_queue_snapshot().map_err(std::io::Error::other)?;
    if let Some(snapshot) = queue_snapshot {
        if let Some(entry_id) = snapshot.current_entry_id {
            if app_db
                .queue_entry_exists("active", entry_id)
                .map_err(std::io::Error::other)?
            {
                player_shared.set_current_queue_entry_id(Some(entry_id));
            }
        }
        if snapshot.shuffle_enabled {
            player.set_shuffle_mode(crate::player::ShuffleMode::On);
        }
    }

    let analysis_parallelism = limits.analysis_max_concurrency;
    let analysis_blocking_threads = limits.analysis_max_blocking_threads;
    let analysis_runtime = AnalysisRuntime::start(
        analysis_blocking_threads,
        analysis_parallelism,
        limits.analysis_task_timeout_secs,
        closing.clone(),
    )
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

    let ncm_client = Arc::new(sumi_ncm_api::NcmApiClient::new().map_err(std::io::Error::other)?);

    let online_settings = Arc::new(super::settings_file::SettingsFile::<
        super::online::OnlineSettings,
    >::load(
        runtime_paths.app_data_dir.join(FILE_ONLINE_SETTINGS)
    ));
    let online_cfg = online_settings.get();

    let db_jobs = Arc::new(Jobs::new(tokio::runtime::Handle::current(), 64));
    let changes = Arc::new(super::changes::Changes::default());
    let analysis_tasks = super::analysis::tasks::TaskRegistry::new(
        app_db.clone(),
        changes.clone(),
        limits.scan_task_max_entries,
        limits.scan_task_ttl_secs,
    )
    .map_err(std::io::Error::other)?;
    let state = Arc::new(AppState {
        changes,
        event_jobs: super::ordered::OrderedJobs::new("sumi-events", 8)
            .map_err(std::io::Error::other)?,
        event_failure: Mutex::new(None),
        closing: closing.clone(),
        control: super::ordered::OrderedJobs::new("sumi-control", 64)
            .map_err(std::io::Error::other)?,
        db_jobs: Arc::clone(&db_jobs),
        lyric_library: Default::default(),
        tag_jobs: Jobs::new(tokio::runtime::Handle::current(), 1),
        recognition_jobs: Arc::new(Jobs::new(
            tokio::runtime::Handle::current(),
            super::recognition::JOB_CAPACITY,
        )),
        player: Mutex::new(player),
        player_shared,
        webdav: super::webdav::WebDavState::new(webdav_config),
        app_db,
        audio_settings: AudioSettingsCoordinator::new(settings_manager),
        analysis: AnalysisState {
            background_jobs: Jobs::new(tokio::runtime::Handle::current(), analysis_parallelism),
            loudness_db,
            runtime: Arc::new(analysis_runtime),
            automix_cache: Mutex::new(HashMap::new()),
        },
        analysis_tasks,
        library_scans: super::analysis::library_scheduler::LibraryScans::new(
            tokio::runtime::Handle::current(),
            limits.library_scan_max_concurrency,
            limits.library_scan_max_workers,
            limits.library_scan_cover_max_bytes,
        ),
        startup_ready_ms: AtomicU64::new(0),
        cache_max_bytes: limits.cache_max_bytes,
        playback: PlaybackDomainState {
            radio: Default::default(),
            heartbeat_user: AtomicU64::new(0),
            ab_loop: Default::default(),
            sleep_timer: Default::default(),
            queue_preparation: Mutex::new(None),
            queue_source_refresh_attempt: Mutex::new(None),
            queue_load_autoplay: std::sync::atomic::AtomicBool::new(false),
            jobs: Jobs::new(tokio::runtime::Handle::current(), 8),
            intent: AtomicU64::new(0),
            active_session_id: Mutex::new(None),
            ncm_scrobble: Mutex::new(NcmScrobbleState::default()),
            listening: Mutex::new(Default::default()),
        },
        online: OnlineDomainState {
            stream_qualities: Default::default(),
            motion_cache_epoch: AtomicU64::new(0),
            daily: Default::default(),
            account_revision: std::sync::atomic::AtomicU64::new(0),
            account_renewal: Default::default(),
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

    state
        .app_db
        .prune_daily_archive()
        .map_err(std::io::Error::other)?;
    restore_domain_state(&state);
    Ok(state)
}

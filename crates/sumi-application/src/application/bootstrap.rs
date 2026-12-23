//! Explicit application construction, independent of any listening socket.
use super::restoration::restore_domain_state;
use super::{
    analysis::AnalysisRuntime,
    jobs::Jobs,
    state::{
        AnalysisState, AppState, NcmScrobbleState, NetworkDomainState, OnlineDomainState,
        PlaybackDomainState,
    },
};
use crate::runtime::FILE_NETWORK_SETTINGS;
use crate::runtime::FILE_ONLINE_SETTINGS;
use crate::{
    app_database::AppDatabase,
    audio_settings::AudioSettingsCoordinator,
    config::{EngineSettings, EngineSettingsUpdate},
    loudness_db::LoudnessDatabase,
    player::AudioPlayer,
    runtime::RuntimePaths,
    settings::SharedSettingsManager,
    webdav::WebDavConfig,
};
use parking_lot::Mutex;
use std::sync::{Arc, atomic::AtomicU64};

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
        if let Some(entry_id) = snapshot.current_entry_id
            && app_db
                .queue_entry_exists("active", entry_id)
                .map_err(std::io::Error::other)?
        {
            player_shared.set_current_queue_entry_id(Some(entry_id));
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

    let network_settings = Arc::new(super::settings_file::SettingsFile::<
        super::network::NetworkSettings,
    >::load(
        runtime_paths.app_data_dir.join(FILE_NETWORK_SETTINGS)
    ));
    let mut network_config = network_settings.get();
    if let Err(error) = network_config.validate() {
        log::warn!("Invalid network settings ({error}); using direct connections");
        network_config = super::network::NetworkSettings::default();
        let recovery = network_config.clone();
        network_settings
            .change(
                |settings| {
                    *settings = recovery;
                    Ok(())
                },
                |_| {},
            )
            .map_err(std::io::Error::other)?;
    }
    let online_settings = Arc::new(super::settings_file::SettingsFile::<
        super::online::OnlineSettings,
    >::load(
        runtime_paths.app_data_dir.join(FILE_ONLINE_SETTINGS)
    ));
    let online_cfg = online_settings.get();
    // reqwest::blocking client construction panics inside a Tokio runtime. Keep
    // both blocking-client constructors on a plain OS thread before publishing state.
    let (network_clients, ncm_audio_cache) = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let network_clients = super::network::NetworkHttpClients::build(&network_config)
                    .map_err(std::io::Error::other)?;
                let ncm_audio_cache = crate::application::online::audio_cache::NcmAudioCache::new(
                    runtime_paths.cache_dir.clone(),
                    online_cfg.cache_max_bytes,
                    online_cfg.cache_enabled,
                );
                ncm_audio_cache.set_client(network_clients.audio_cache.clone());
                Ok::<_, std::io::Error>((Arc::new(network_clients), Arc::new(ncm_audio_cache)))
            })
            .join()
            .map_err(|_| {
                std::io::Error::other("Blocking HTTP client construction thread panicked")
            })?
    })?;
    let ncm_client = Arc::new(sumi_ncm_api::NcmApiClient::new().map_err(std::io::Error::other)?);
    ncm_client.set_http_client(network_clients.ncm.clone());
    ncm_client.set_real_ip_enabled(network_config.netease_real_ip);

    let lastfm_credentials = super::lastfm_service::credentials_from_build();
    let lastfm_api = lastfm_credentials.as_ref().map(|credentials| {
        Arc::new(super::lastfm_api::LastFmApi::new(
            network_clients.lastfm.clone(),
            credentials.as_ref().to_owned(),
        ))
    });
    let lastfm = Arc::new(super::lastfm_integration::LastFmIntegration::new(
        runtime_paths.app_data_dir.clone(),
        lastfm_api,
        lastfm_credentials,
    ));
    if lastfm.load_session().is_err() {
        log::warn!("Could not restore the protected Last.fm session");
    }
    let lastfm_settings = super::lastfm_settings::Store::load(
        runtime_paths
            .app_data_dir
            .join(super::lastfm_settings::FILE_LASTFM_SETTINGS),
    );
    let persisted_lastfm_settings = lastfm_settings.get();
    lastfm.set_scrobbling_enabled(
        persisted_lastfm_settings.enabled && persisted_lastfm_settings.scrobble_enabled,
    );
    lastfm.set_love_sync_enabled(
        persisted_lastfm_settings.enabled && persisted_lastfm_settings.love_sync_enabled,
    );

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
            jobs: Jobs::new(tokio::runtime::Handle::current(), 8),
            intent: Default::default(),
            active_session_id: Mutex::new(None),
            ncm_scrobble: Mutex::new(NcmScrobbleState::default()),
            ncm_scrobble_jobs: Jobs::new(tokio::runtime::Handle::current(), 32),
            lastfm_scrobble: Mutex::new(Default::default()),
            listening: Mutex::new(Default::default()),
        },
        online: OnlineDomainState {
            stream_qualities: Default::default(),
            motion_cache_epoch: AtomicU64::new(0),
            cover_cache_epoch: AtomicU64::new(0),
            remote_cover_writes: AtomicU64::new(0),
            daily: Default::default(),
            account_revision: std::sync::atomic::AtomicU64::new(0),
            account_renewal: Default::default(),
            uploads: Default::default(),
            jobs: Arc::new(Jobs::new(tokio::runtime::Handle::current(), 32)),
            cache_jobs: Arc::new(Jobs::new(tokio::runtime::Handle::current(), 2)),
            ncm_client: Arc::clone(&ncm_client),
            ncm_audio_cache,
            online_settings,
        },
        downloads: Default::default(),
        network: NetworkDomainState {
            settings: network_settings,
            clients: arc_swap::ArcSwap::from(network_clients),
        },
        lastfm,
        lastfm_jobs: Arc::new(Jobs::new(tokio::runtime::Handle::current(), 8)),
        lastfm_settings,
        media_server_jobs: Arc::new(Jobs::new(tokio::runtime::Handle::current(), 4)),
        download_settings: super::settings_file::SettingsFile::load(
            runtime_paths
                .app_data_dir
                .join(crate::runtime::FILE_DOWNLOAD_SETTINGS),
        ),
        library_watch: super::library_watch::WatchState::load(&runtime_paths.app_data_dir),
        runtime_paths: runtime_paths.clone(),
    });

    let startup_audio = state.audio_settings.snapshot().desired;
    if startup_audio.device_id.is_none() && startup_audio.remember_device_volume {
        let default_key = AudioPlayer::list_devices()
            .into_iter()
            .find(|device| device.is_default)
            .and_then(|device| device.stable_id);
        if let Some(saved_volume) = default_key
            .as_deref()
            .and_then(|key| startup_audio.device_volumes.get(key).copied())
            && saved_volume != startup_audio.volume
            && let Err(error) = state.audio_settings.commit(
                &state.player,
                EngineSettingsUpdate {
                    volume: Some(saved_volume),
                    ..EngineSettingsUpdate::default()
                },
                None,
                None,
            )
        {
            log::warn!("Could not restore the default output's remembered volume: {error}");
        }
    }

    state
        .app_db
        .prune_daily_archive()
        .map_err(std::io::Error::other)?;
    restore_domain_state(&state);
    Ok(state)
}

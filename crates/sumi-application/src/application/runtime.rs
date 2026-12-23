//! An executable owns one application lifetime; service handles are weak.
use std::{
    sync::{Arc, Weak},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use tokio::{
    runtime::{Builder, Runtime},
    sync::{oneshot, watch},
    task::JoinHandle as Task,
};

use super::{
    AppError, bootstrap, jobs::Cancellation, options::AppOptions, playback, state::AppState,
};
use crate::{
    runtime::{DataDirectoryLease, RuntimePaths},
    settings::SettingsManager,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimePhase {
    Starting,
    Running,
    Quiescing,
    Stopped,
    Failed(String),
}

#[derive(Clone)]
pub struct AppServices {
    state: Weak<AppState>,
    closing: Cancellation,
}

impl AppServices {
    /// Share the embedded executor with in-process adapters. The adapter owns
    /// its tasks and must close admission and join them during shutdown.
    /// A handle does not retain application state or the data-directory lease.
    pub fn background_executor(&self) -> Result<tokio::runtime::Handle, AppError> {
        Ok(self.state()?.db_jobs.executor())
    }

    pub(crate) fn from_state(state: &Arc<AppState>) -> Self {
        Self {
            state: Arc::downgrade(state),
            closing: state.closing.clone(),
        }
    }

    pub fn assets(&self) -> super::assets::AssetService {
        super::assets::AssetService::new(self.clone())
    }

    pub fn analysis(&self) -> super::analysis::AnalysisService {
        super::analysis::AnalysisService::new(self.clone())
    }

    pub fn webdav(&self) -> super::webdav::WebDavService {
        super::webdav::WebDavService::new(self.clone())
    }

    pub fn comments(&self) -> super::comments::CommentService {
        super::comments::CommentService::new(self.clone())
    }

    pub fn recognition(&self) -> super::recognition::RecognitionService {
        super::recognition::RecognitionService::new(self.clone())
    }

    pub fn ncm(&self) -> super::ncm::NcmService {
        super::ncm::NcmService::new(self.clone())
    }

    pub fn ncm_catalog(&self) -> super::ncm::NcmCatalogService {
        super::ncm::NcmCatalogService::new(self.clone())
    }

    pub fn ncm_cloud(&self) -> super::ncm::NcmCloudService {
        super::ncm::NcmCloudService::new(self.clone())
    }

    pub fn ncm_playlists(&self) -> super::ncm::NcmPlaylistService {
        super::ncm::NcmPlaylistService::new(self.clone())
    }

    /// Anonymous QQ/Kugou collections and playback assets.
    pub fn public_catalog(&self) -> super::catalog::PublicCatalogService {
        super::catalog::PublicCatalogService::new(self.clone())
    }

    /// Authenticated QQ/Kugou playback resolution using provider-scoped DPAPI accounts.
    pub fn authorized_catalog(&self) -> super::catalog::AuthorizedCatalogService {
        super::catalog::AuthorizedCatalogService::new(self.clone())
    }

    /// Third-party provider accounts (QQ Music / Kugou), independent of NCM accounts.
    pub fn provider_accounts(&self) -> super::provider_accounts::ProviderAccountService {
        super::provider_accounts::ProviderAccountService::new(self.clone())
    }

    pub fn catalog(&self) -> super::catalog::CatalogService {
        super::catalog::CatalogService::new(self.clone())
    }

    pub fn cloud_upload(&self) -> super::cloud_upload::CloudUpload {
        super::cloud_upload::CloudUpload(self.clone())
    }

    pub fn online(&self) -> super::online::OnlineService {
        super::online::OnlineService::new(self.clone())
    }

    pub fn network(&self) -> super::network::NetworkService {
        super::network::NetworkService::new(self.clone())
    }

    pub fn lastfm(&self) -> super::lastfm_service::LastFmService {
        super::lastfm_service::LastFmService::new(self.clone())
    }

    pub fn media_servers(&self) -> super::media_servers::MediaServerService {
        super::media_servers::MediaServerService::new(self.clone())
    }

    pub fn downloads(&self) -> super::downloads::DownloadService {
        super::downloads::DownloadService::new(self.clone())
    }

    pub fn library(&self) -> super::library::LibraryService {
        super::library::LibraryService::new(self.clone())
    }

    pub fn subscribe(&self) -> Result<super::changes::Subscription, AppError> {
        Ok(self.state()?.changes.subscribe())
    }

    pub fn accounts(&self) -> super::accounts::AccountService {
        super::accounts::AccountService::new(self.clone())
    }

    pub fn cache(&self) -> super::cache::CacheService {
        super::cache::CacheService::new(self.clone())
    }

    pub fn diagnostics(&self) -> super::diagnostics::DiagnosticsService {
        super::diagnostics::DiagnosticsService::new(self.clone())
    }

    pub fn playback(&self) -> super::playback::PlaybackService {
        super::playback::PlaybackService::new(self.clone())
    }

    pub fn settings(&self) -> super::settings::SettingsService {
        super::settings::SettingsService::new(self.clone())
    }

    pub fn queue(&self) -> super::queue::QueueService {
        super::queue::QueueService::new(self.clone())
    }

    pub(crate) fn state(&self) -> Result<Arc<AppState>, AppError> {
        if self.closing.is_cancelled() {
            return Err(AppError::Closing);
        }
        self.state.upgrade().ok_or(AppError::Closing)
    }
}

/// Construct and shut down from background code. `launch` itself only starts an
/// owner thread; readiness and close during startup have separate signals.
pub struct AppRuntime {
    closing: Cancellation,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<Result<(), AppError>>>,
    phases: watch::Receiver<RuntimePhase>,
}

impl AppRuntime {
    pub fn launch(
        options: AppOptions,
    ) -> Result<(Self, oneshot::Receiver<Result<AppServices, AppError>>), AppError> {
        Self::launch_inner(options, None)
    }

    pub fn launch_prepared(
        mut options: AppOptions,
        prepare: impl FnOnce(&mut RuntimePaths) -> Result<(), AppError>,
    ) -> Result<(Self, oneshot::Receiver<Result<AppServices, AppError>>), AppError> {
        let lease =
            DataDirectoryLease::acquire(&options.paths.app_data_dir).map_err(AppError::Failed)?;
        prepare(&mut options.paths)?;
        Self::launch_inner(options, Some(lease))
    }

    fn launch_inner(
        options: AppOptions,
        lease: Option<DataDirectoryLease>,
    ) -> Result<(Self, oneshot::Receiver<Result<AppServices, AppError>>), AppError> {
        let closing = Cancellation::default();
        let (stop, stopped) = oneshot::channel();
        let (ready, readiness) = oneshot::channel();
        let (phases, phase_rx) = watch::channel(RuntimePhase::Starting);
        let owner_cancel = closing.clone();
        let worker = thread::Builder::new()
            .name("sumi-application".into())
            .spawn(move || {
                let startup_started = Instant::now();
                let prepared = Owned::prepare(options, lease, &owner_cancel);
                let mut owned = match prepared {
                    Ok(owned) => owned,
                    Err(error) => {
                        phases.send_replace(RuntimePhase::Failed(error.to_string()));
                        let _ = ready.send(Err(error.clone()));
                        return Err(error);
                    }
                };
                let services = AppServices::from_state(&owned.state);
                owned.state.startup_ready_ms.store(
                    startup_started
                        .elapsed()
                        .as_millis()
                        .min(u128::from(u64::MAX)) as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
                phases.send_replace(RuntimePhase::Running);
                if ready.send(Ok(services)).is_ok() {
                    owned.runtime.block_on(async {
                        let _ = stopped.await;
                    });
                }
                phases.send_replace(RuntimePhase::Quiescing);
                let close_started = Instant::now();
                let mut result = owned.shutdown();
                // All resources including audio/analysis threads and the directory
                // lease are released on this owner thread before Stopped is visible.
                drop(owned);
                if result.is_ok() && close_started.elapsed() > Duration::from_secs(15) {
                    result = Err(AppError::Failed(
                        "Application shutdown exceeded 15 seconds".into(),
                    ));
                }
                phases.send_replace(match &result {
                    Ok(()) => RuntimePhase::Stopped,
                    Err(error) => RuntimePhase::Failed(error.to_string()),
                });
                result
            })
            .map_err(|error| AppError::Failed(format!("Start application owner: {error}")))?;
        Ok((
            Self {
                closing,
                stop: Some(stop),
                worker: Some(worker),
                phases: phase_rx,
            },
            readiness,
        ))
    }

    /// Synchronous convenience for background workers and headless entrypoints.
    pub fn start(options: AppOptions) -> Result<(Self, AppServices), AppError> {
        let (owner, ready) = Self::launch(options)?;
        let services = ready
            .blocking_recv()
            .map_err(|_| AppError::Failed("Application startup worker terminated".into()))??;
        Ok((owner, services))
    }

    pub fn phases(&self) -> watch::Receiver<RuntimePhase> {
        self.phases.clone()
    }

    /// Nonblocking; also valid while startup is acquiring resources.
    pub fn request_shutdown(&mut self) {
        self.closing.cancel();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }

    /// Joins the actual owner. Call off the UI and async executor threads.
    pub fn shutdown(mut self) -> Result<(), AppError> {
        self.join()
    }

    fn join(&mut self) -> Result<(), AppError> {
        self.request_shutdown();
        match self.worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| AppError::Failed("Application owner panicked".into()))?,
            None => Ok(()),
        }
    }
}

impl Drop for AppRuntime {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            log::error!("Application shutdown failed: {error}");
        }
    }
}

struct Owned {
    state: Arc<AppState>,
    supervisors: Vec<Task<()>>,
    runtime: Runtime,
    _lease: DataDirectoryLease,
}

impl Owned {
    fn prepare(
        options: AppOptions,
        lease: Option<DataDirectoryLease>,
        closing: &Cancellation,
    ) -> Result<Self, AppError> {
        closing.check()?;
        let lease = match lease {
            Some(lease) => lease,
            None => DataDirectoryLease::acquire(&options.paths.app_data_dir)
                .map_err(AppError::Failed)?,
        };
        options.paths.ensure().map_err(AppError::Failed)?;
        if options.initialize_logging {
            crate::runtime::init_file_logger(&options.paths).map_err(AppError::Failed)?;
        }
        closing.check()?;
        let settings = Arc::new(Mutex::new(SettingsManager::with_defaults(
            options.paths.settings_path.clone(),
            options.engine_defaults,
        )));
        let engine_settings = settings.lock().get_settings().normalized();
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .thread_name("sumi-services")
            .enable_all()
            .build()
            .map_err(|error| AppError::Failed(format!("Create application executor: {error}")))?;
        let state;
        let supervisors;
        {
            let _entered = runtime.enter();
            closing.check()?;
            state = bootstrap::create_state(
                &engine_settings,
                &options.limits,
                options.webdav_fallback,
                settings,
                options.paths,
                closing.clone(),
            )
            .map_err(|error| AppError::Failed(error.to_string()))?;
            closing.check()?;
            supervisors = vec![
                playback::spawn_playback_supervisor(&state),
                playback::ab_loop::spawn_supervisor(&state),
                playback::sleep_timer::spawn_supervisor(&state),
                super::events::spawn_engine_event_bridge(&state),
                super::settings::spawn_preview_supervisor(&state),
                super::library_watch::spawn_supervisor(&state),
                super::downloads::spawn_supervisor(&state),
                super::lastfm_service::spawn_retry_supervisor(Arc::clone(&state)),
            ];
        }
        Ok(Self {
            state,
            supervisors,
            runtime,
            _lease: lease,
        })
    }

    fn shutdown(&mut self) -> Result<(), AppError> {
        self.state.closing.cancel();
        let _ = self.state.lastfm.shutdown();
        self.state.lastfm_jobs.close();
        self.state.media_server_jobs.close();
        self.state.tag_jobs.close();
        self.state.recognition_jobs.close();
        self.state.online.jobs.close();
        self.state.online.cache_jobs.close();
        self.state.playback.jobs.close();
        self.state.analysis.runtime.close();
        self.state.library_scans.close();
        self.state.analysis.background_jobs.close();
        self.state.analysis_tasks.cancel_all();
        let supervisors = std::mem::take(&mut self.supervisors);
        let mut failure = self.runtime.block_on(async {
            let mut failure = None;
            for task in supervisors {
                if let Err(error) = task.await
                    && !error.is_cancelled()
                {
                    failure.get_or_insert_with(|| {
                        AppError::Failed(format!("Application supervisor failed: {error}"))
                    });
                }
            }
            if let Err(error) = self.state.playback.jobs.drain().await {
                failure.get_or_insert(error);
            }
            if let Err(error) = self.state.online.jobs.drain().await {
                failure.get_or_insert(error);
            }
            if let Err(error) = self.state.lastfm_jobs.drain().await {
                failure.get_or_insert(error);
            }
            if let Err(error) = self.state.media_server_jobs.drain().await {
                failure.get_or_insert(error);
            }
            failure
        });
        self.runtime.block_on(async {
            for jobs in [
                &self.state.tag_jobs,
                self.state.recognition_jobs.as_ref(),
                self.state.online.cache_jobs.as_ref(),
                &self.state.analysis.background_jobs,
            ] {
                if let Err(error) = jobs.drain().await {
                    failure.get_or_insert(error);
                }
            }
        });
        if let Err(error) = self.runtime.block_on(self.state.library_scans.drain()) {
            failure.get_or_insert(error);
        }
        // External handles already reject admission through closing. Keep the
        // internal queue open until every supervisor has finished its current
        // side effects, then drain accepted commands before stopping output.
        if let Err(error) = self.state.control.drain() {
            failure.get_or_insert(error);
        }
        if let Err(error) = super::restoration::save_playback_checkpoint(&self.state) {
            log::warn!("Could not save playback progress: {error}");
        }
        let shared = {
            let mut player = self.state.player.lock();
            player.request_shutdown();
            player.shared_state()
        };
        playback::listening::sync_from_shared(&self.state, &shared);
        let session = self.state.playback.active_session_id.lock().take();
        if let Some(session_id) = session {
            playback::ncm_scrobble::finish_ncm_scrobble_session(
                &self.state,
                session_id,
                "shutdown",
            );
        }
        if let Err(error) = self
            .runtime
            .block_on(self.state.playback.ncm_scrobble_jobs.drain())
        {
            failure.get_or_insert(error);
        }
        if let Err(error) = self.state.analysis.runtime.shutdown() {
            failure.get_or_insert(error);
        }
        self.state.player.lock().stop();
        if let Err(error) = self.state.event_jobs.drain() {
            failure.get_or_insert(error);
        }
        if let Some(error) = self.state.event_failure.lock().take() {
            failure.get_or_insert(error);
        }
        if let Err(error) = self.runtime.block_on(self.state.db_jobs.drain()) {
            failure.get_or_insert(error);
        }
        if let Err(error) = self.state.player.lock().shutdown() {
            failure.get_or_insert(AppError::Failed(error));
        }
        if let Err(error) = playback::listening::finish(&self.state) {
            failure.get_or_insert(AppError::from(error));
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineSettings;

    #[test]
    fn shutdown_settles_the_final_paused_ncm_scrobble_before_releasing_the_database() {
        use crate::application::{online::NcmScrobbleMode, state_view, test_support};
        let root =
            std::env::temp_dir().join(format!("sumi-scrobble-exit-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&root)).unwrap();
        let state = services.state().unwrap();
        test_support::enable_test_scrobbling(&state, NcmScrobbleMode::Ncbl);
        let path = "final.wav";
        state
            .app_db
            .record_online_track_source(path, crate::TrackId::Ncm(77), None)
            .unwrap();
        let mut raw = state_view::capture_player_state(&state.player.lock());
        raw.is_playing = true;
        let id = state
            .app_db
            .start_playback_session(path, "paused", &state_view::playback_runtime_snapshot(&raw))
            .unwrap();
        *state.playback.active_session_id.lock() = Some(id);
        playback::ncm_scrobble::begin_ncm_scrobble_session(
            &state,
            id,
            path,
            &state_view::enrich_player_state(&state, raw),
        );
        playback::ncm_scrobble::stop_ncm_scrobble_segment(&state, id);
        state
            .playback
            .ncm_scrobble
            .lock()
            .sessions
            .get_mut(&id)
            .unwrap()
            .accumulated = Duration::from_secs(47);
        owner.shutdown().unwrap();
        assert_eq!(
            state.playback.ncm_scrobble.lock().reports,
            [(NcmScrobbleMode::Ncbl, 77, Some(47))]
        );
        let source = state
            .app_db
            .online_track_source_for_path(path)
            .unwrap()
            .unwrap();
        assert_eq!(source.scrobble_secs, Some(47));
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn independent_runtime_needs_no_http_and_releases_data_ownership() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-application-runtime-{}",
            rand::random::<u64>()
        ));
        let options = AppOptions::in_directory(&directory);
        let (owner, services) = AppRuntime::start(options.clone()).unwrap();
        assert_eq!(*owner.phases().borrow(), RuntimePhase::Running);
        assert!(services.state().is_ok());
        assert!(AppRuntime::start(options.clone()).is_err());
        owner.shutdown().unwrap();
        assert!(matches!(services.state(), Err(AppError::Closing)));
        let (second, _) = AppRuntime::start(options).unwrap();
        second.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    // A real audio stream exercises the debug callback allocation guard.
    #[cfg(all(windows, not(debug_assertions)))]
    #[test]
    fn startup_playback_restores_the_selected_queue_entry_and_saved_position() {
        fn wait_for(
            services: &AppServices,
            ready: impl Fn(&playback::PlaybackSnapshot) -> bool,
        ) -> playback::PlaybackSnapshot {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                let snapshot = services
                    .playback()
                    .snapshot()
                    .unwrap()
                    .blocking_result()
                    .unwrap();
                if ready(&snapshot) {
                    return snapshot;
                }
                assert!(
                    Instant::now() < deadline,
                    "Unexpected snapshot: {snapshot:?}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let directory =
            std::env::temp_dir().join(format!("sumi-restore-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("track.wav");
        super::super::test_support::write_wave(&path, 12);
        let source = super::super::queue::QueueSource {
            path: path.to_str().unwrap().into(),
            source_key: None,
        };
        let mut options = AppOptions::in_directory(&directory);
        options.engine_defaults.volume = 0.0;
        let (runtime, services) = AppRuntime::start(options.clone()).unwrap();
        services
            .queue()
            .replace_and_play(vec![source], 0)
            .unwrap()
            .blocking_result()
            .unwrap();
        wait_for(&services, |s| !s.is_loading && s.duration > 10.0);
        services
            .playback()
            .seek(4.0)
            .unwrap()
            .blocking_result()
            .unwrap();
        wait_for(&services, |s| s.current_time >= 4.0);
        services
            .playback()
            .pause()
            .unwrap()
            .blocking_result()
            .unwrap();
        let paused = wait_for(&services, |s| s.is_paused);
        runtime.shutdown().unwrap();

        let (runtime, services) = AppRuntime::start(options.clone()).unwrap();
        services
            .playback()
            .restore_at_startup(false, true)
            .unwrap()
            .blocking_result()
            .unwrap();
        let restored = wait_for(&services, |s| {
            !s.is_loading && s.is_paused && s.current_time >= 4.0
        });
        assert_eq!(
            restored.current_queue_entry_id,
            paused.current_queue_entry_id
        );
        assert!((restored.current_time - paused.current_time).abs() < 0.4);
        runtime.shutdown().unwrap();

        let (runtime, services) = AppRuntime::start(options).unwrap();
        services
            .playback()
            .restore_at_startup(true, true)
            .unwrap()
            .blocking_result()
            .unwrap();
        let playing = wait_for(&services, |s| {
            !s.is_loading && s.is_playing && s.current_time > restored.current_time + 0.1
        });
        assert_eq!(
            playing.current_queue_entry_id,
            paused.current_queue_entry_id
        );
        runtime.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn close_during_startup_releases_every_acquired_resource() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-application-early-close-{}",
            rand::random::<u64>()
        ));
        let (mut owner, ready) = AppRuntime::launch(AppOptions::in_directory(&directory)).unwrap();
        owner.request_shutdown();
        let _ = ready.blocking_recv();
        let result = owner.shutdown();
        assert!(matches!(result, Ok(_) | Err(AppError::Cancelled)));
        let lease = DataDirectoryLease::acquire(&directory).unwrap();
        drop(lease);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn fresh_runtime_preserves_application_dsp_defaults_and_existing_disabled_settings() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-application-defaults-{}",
            rand::random::<u64>()
        ));
        let options = AppOptions::in_directory(&directory);
        let (owner, services) = AppRuntime::start(options.clone()).unwrap();
        let snapshot = services
            .settings()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(snapshot.effective.saturation.enabled);
        assert!(snapshot.effective.dynamic_loudness.enabled);
        owner.shutdown().unwrap();
        let mut persisted = crate::settings::load_or_create(
            &options.paths.settings_path,
            EngineSettings::default(),
        )
        .unwrap();
        assert!(persisted.saturation.enabled && persisted.dynamic_loudness.enabled);
        persisted.saturation.enabled = false;
        persisted.dynamic_loudness.enabled = false;
        crate::settings::save(&options.paths.settings_path, &persisted).unwrap();
        let (owner, services) = AppRuntime::start(options).unwrap();
        let snapshot = services
            .settings()
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(!snapshot.effective.saturation.enabled);
        assert!(!snapshot.effective.dynamic_loudness.enabled);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

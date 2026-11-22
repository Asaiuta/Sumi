//! The native executable owns one application and joins it after its event loop.
use crate::client::Client;
use anyhow::{Context, Result};
use lyne_app::application::{AppOptions, AppRuntime, jobs::Cancellation};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
pub fn data_directory() -> Result<PathBuf> {
    std::env::var_os("LYNE_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("SPlayer/GPUI")))
        .context("Set LYNE_DATA_DIR for the native application data directory")
}
pub type Readiness = tokio::sync::oneshot::Receiver<Result<Arc<Client>, String>>;
pub struct Runtime {
    owner: Option<AppRuntime>,
    startup: Option<JoinHandle<()>>,
    client: Arc<Mutex<Option<Arc<Client>>>>,
    closing: Cancellation,
}
impl Runtime {
    pub fn launch() -> Result<(Self, Readiness)> {
        let mut options = AppOptions::in_directory(data_directory()?);
        options.initialize_logging = true;
        Self::launch_with_options(options)
    }
    fn launch_with_options(options: AppOptions) -> Result<(Self, Readiness)> {
        let mcp_directory = options.paths.app_data_dir.clone();
        #[cfg(all(windows, feature = "native-probe"))]
        let probe = if cfg!(test) {
            None
        } else {
            crate::native_probe::directory_argument()?
        };
        let (owner, app_ready) = AppRuntime::launch_prepared(options, |paths| {
            crate::preferences::maintenance::prepare(paths).map_err(|error| {
                lyne_app::application::AppError::Failed(crate::tf!(
                    "runtime.startup_data_maintenance_failed",
                    error = format!("{:#}", error)
                ))
            })
        })?;
        let (ready, readiness) = tokio::sync::oneshot::channel();
        let client = Arc::new(Mutex::new(None));
        let destination = client.clone();
        let closing = Cancellation::default();
        let cancel = closing.clone();
        let startup = std::thread::Builder::new()
            .name("lyne-desktop-startup".into())
            .spawn(move || {
                let result: Result<Arc<Client>> = (|| {
                    let services = app_ready
                        .blocking_recv()
                        .context("Application startup interrupted")??;
                    cancel.check()?;
                    let client = Client::connect(services)?;
                    client.mcp.open(mcp_directory)?;
                    #[cfg(all(windows, feature = "native-probe"))]
                    let client = {
                        let mut client = client;
                        if let Some(directory) = probe {
                            client.start_probe(directory)?;
                        }
                        client
                    };
                    let client = Arc::new(client);
                    let mut slot = destination.lock().expect("application host poisoned");
                    if cancel.is_cancelled() {
                        client.request_shutdown();
                    }
                    *slot = Some(client.clone());
                    Ok(client)
                })();
                let _ = ready.send(result.map_err(|e| format!("{e:#}")));
            })?;
        Ok((
            Self {
                owner: Some(owner),
                startup: Some(startup),
                client,
                closing,
            },
            readiness,
        ))
    }
    pub fn request_shutdown(&mut self) {
        self.closing.cancel();
        if let Some(owner) = self.owner.as_mut() {
            owner.request_shutdown();
        }
        if let Some(client) = self
            .client
            .lock()
            .expect("application host poisoned")
            .as_ref()
        {
            client.request_shutdown();
        }
    }
    pub fn shutdown(mut self) -> Result<()> {
        self.join()
    }
    fn join(&mut self) -> Result<()> {
        self.request_shutdown();
        let startup = self
            .startup
            .take()
            .map(|t| t.join())
            .transpose()
            .map_err(|_| anyhow::anyhow!("Desktop startup worker failed"));
        let client = self
            .client
            .lock()
            .expect("application host poisoned")
            .take();
        let projection = client.map(|client| client.shutdown()).unwrap_or(Ok(()));
        let application = self
            .owner
            .take()
            .map(|owner| owner.shutdown())
            .unwrap_or(Ok(()));
        startup?;
        projection?;
        match application {
            Ok(()) | Err(lyne_app::application::AppError::Cancelled) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            log::error!("Application shutdown failed: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn maintenance_survives_service_restart_and_clears_only_profile_data() {
        use crate::preferences::{
            Preferences,
            backup::Backup,
            maintenance::{self, Action},
        };
        use lyne_app::{
            app_database::NcmAccountUpsert, application::playback::LoadTrack,
            config::EngineSettings,
        };
        use std::fs;
        let root = std::env::temp_dir().join(format!(
            "lyne-maintenance-restart-{}",
            rand::random::<u64>()
        ));
        fs::create_dir(&root).unwrap();
        let data = root.join("profile");
        let external = root.join("songs");
        fs::create_dir(&external).unwrap();
        let boot = || {
            let mut options = AppOptions::in_directory(&data);
            options.engine_defaults.target_samplerate = Some(44_100);
            options.engine_defaults.streaming_first_buffer = false;
            options.engine_defaults.use_cache = true;
            let (runtime, ready) = Runtime::launch_with_options(options).unwrap();
            (runtime, ready.blocking_recv().unwrap().unwrap())
        };
        let (runtime, client) = boot();
        client
            .services
            .accounts()
            .save(NcmAccountUpsert {
                user_id: 42,
                cookie: "fixture-secret".into(),
                nickname: None,
                avatar_url: None,
                vip_type: None,
                level: None,
                signin_at_ms: None,
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        fs::create_dir_all(data.join("cache/ncm-audio")).unwrap();
        fs::write(data.join("cache/ncm-audio/old.part"), [1]).unwrap();
        maintenance::stage(&data, Action::ChangeCache(Some(external.clone()))).unwrap();
        drop(client);
        runtime.shutdown().unwrap();
        let (runtime, client) = boot();
        let usage = client
            .services
            .diagnostics()
            .cache_usage()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(usage.resample_directory, external.canonicalize().unwrap());
        assert!(!data.join("cache/ncm-audio/old.part").exists());
        let wave = root.join("fixture.wav");
        crate::integration::write_wave(&wave, 1);
        client
            .services
            .playback()
            .load(LoadTrack {
                path: wave.to_string_lossy().into_owned(),
                source_key: None,
                autoplay: false,
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        crate::integration::eventually(
            || {
                let state = client
                    .services
                    .playback()
                    .snapshot()
                    .unwrap()
                    .blocking_result()
                    .unwrap();
                !state.is_loading && state.duration > 0.
            },
            "decode the resampled fixture",
        );
        let usage = client
            .services
            .diagnostics()
            .cache_usage()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(usage.resample_bytes > 32);
        assert_eq!(usage.resample_directory, external.canonicalize().unwrap());
        let (mut audio, mut online) = client
            .services
            .settings()
            .backup_settings()
            .unwrap()
            .blocking_result()
            .unwrap();
        audio.volume = 0.31;
        online.allow_trial_playback = true;
        let backup = Backup::capture(Preferences::default(), audio, online, vec![]).unwrap();
        let export = root.join("backup.json");
        backup.save(&export).unwrap();
        assert!(
            !fs::read_to_string(&export)
                .unwrap()
                .contains("fixture-secret")
        );
        maintenance::stage(
            &data,
            Action::Restore(Box::new(crate::preferences::backup::load(&export).unwrap())),
        )
        .unwrap();
        drop(client);
        runtime.shutdown().unwrap();
        let (runtime, client) = boot();
        let (audio, online) = client
            .services
            .settings()
            .backup_settings()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(audio.volume, 0.31);
        assert!(online.allow_trial_playback);
        assert_eq!(
            client
                .services
                .accounts()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .accounts
                .len(),
            1
        );
        maintenance::stage(&data, Action::ClearData).unwrap();
        drop(client);
        runtime.shutdown().unwrap();
        let (runtime, client) = boot();
        assert!(
            client
                .services
                .accounts()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .accounts
                .is_empty()
        );
        assert_eq!(
            client
                .services
                .settings()
                .backup_settings()
                .unwrap()
                .blocking_result()
                .unwrap()
                .0
                .volume,
            EngineSettings::application_defaults().volume
        );
        assert_eq!(
            client
                .services
                .diagnostics()
                .cache_usage()
                .unwrap()
                .blocking_result()
                .unwrap()
                .resample_directory,
            data.join("cache")
        );
        drop(client);
        runtime.shutdown().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_close_joins_then_releases_directory_for_restart() {
        let root = std::env::temp_dir().join(format!("lyne-early-close-{}", rand::random::<u64>()));
        for _ in 0..4 {
            let started = Instant::now();
            let (mut runtime, readiness) =
                Runtime::launch_with_options(AppOptions::in_directory(&root)).unwrap();
            runtime.request_shutdown();
            runtime.shutdown().unwrap();
            drop(readiness);
            assert!(started.elapsed() < Duration::from_secs(15));
        }
        let (runtime, readiness) =
            Runtime::launch_with_options(AppOptions::in_directory(&root)).unwrap();
        let client = readiness.blocking_recv().unwrap().unwrap();
        client
            .services
            .playback()
            .pause()
            .unwrap()
            .blocking_result()
            .unwrap();
        let started = Instant::now();
        runtime.shutdown().unwrap();
        assert!(started.elapsed() < Duration::from_secs(15));
        assert!(matches!(
            client.services.playback().snapshot(),
            Err(lyne_app::application::AppError::Closing)
        ));
        drop(client);
        std::fs::remove_dir_all(root).unwrap();
    }
}

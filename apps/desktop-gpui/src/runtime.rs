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
        options.paths.ensure().map_err(anyhow::Error::msg)?;
        lyne_app::runtime::init_file_logger(&options.paths).map_err(anyhow::Error::msg)?;
        options.initialize_logging = false;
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
        let (owner, app_ready) = AppRuntime::launch(options)?;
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

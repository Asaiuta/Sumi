//! Optional first-party VCP integration owned by the desktop runtime.
mod host;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    thread::JoinHandle,
};
use sumi_application::{application::AppServices, credential_protection};
use sumi_vcp::{
    DEFAULT_TOOL, Grants, Phase, Setup, validate_endpoint, validate_key, validate_names,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub endpoint: String,
    pub node_name: String,
    pub tool_name: String,
    pub grants: Grants,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: String::new(),
            node_name: "Sumi".into(),
            tool_name: DEFAULT_TOOL.into(),
            grants: Grants::default(),
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    config: Config,
    protected_key: Vec<u8>,
}

#[derive(Clone)]
pub struct Status {
    pub config: Config,
    pub key_configured: bool,
    pub read_failed: bool,
}

struct Running {
    cancel: CancellationToken,
    worker: JoinHandle<()>,
}

#[derive(Default)]
struct State {
    path: Option<PathBuf>,
    saved: Saved,
    running: Option<Running>,
    read_failed: bool,
}

pub struct Vcp {
    services: AppServices,
    state: Mutex<State>,
    closing: CancellationToken,
    phase: watch::Sender<Phase>,
}

impl Vcp {
    pub fn new(services: AppServices) -> Self {
        Self {
            services,
            state: Mutex::default(),
            closing: CancellationToken::new(),
            phase: watch::channel(Phase::Disabled).0,
        }
    }

    pub fn open(&self, directory: &Path) {
        let mut state = self.state.lock().expect("VCP state poisoned");
        let path = directory.join("vcp-private.json");
        state.path = Some(path.clone());
        match crate::json_store::read_optional(&path, 32 * 1024) {
            Ok(saved) => state.saved = saved.unwrap_or_default(),
            Err(_) => {
                state.read_failed = true;
                return;
            }
        }
        if state.saved.config.enabled
            && state
                .saved
                .setup()
                .and_then(|setup| self.start(&mut state, setup))
                .is_err()
        {
            self.phase.send_replace(Phase::Failed);
        }
    }

    pub fn status(&self) -> Status {
        let state = self.state.lock().expect("VCP state poisoned");
        Status {
            config: state.saved.config.clone(),
            key_configured: !state.saved.protected_key.is_empty(),
            read_failed: state.read_failed,
        }
    }

    pub fn phases(&self) -> watch::Receiver<Phase> {
        self.phase.subscribe()
    }

    pub fn save(&self, mut config: Config, new_key: Option<String>) -> Result<()> {
        let mut state = self.state.lock().expect("VCP state poisoned");
        ensure!(!self.closing.is_cancelled(), "Application is closing");
        config.endpoint = config.endpoint.trim().into();
        config.node_name = config.node_name.trim().into();
        config.tool_name = config.tool_name.trim().into();
        validate_names(&config.node_name, &config.tool_name)?;
        if !config.endpoint.is_empty() {
            validate_endpoint(&config.endpoint)?;
        }
        let mut saved = state.saved.clone();
        let endpoint_changed = config.endpoint != saved.config.endpoint
            && validate_endpoint(&config.endpoint).ok()
                != validate_endpoint(&saved.config.endpoint).ok();
        ensure!(
            !endpoint_changed || saved.protected_key.is_empty() || new_key.is_some(),
            "Re-enter the Toolbox key when changing the address"
        );
        saved.config = config;
        if let Some(key) = new_key {
            validate_key(&key)?;
            saved.protected_key = credential_protection::protect(key.as_bytes())
                .context("Could not protect the Toolbox key")?;
        }
        let setup = saved.config.enabled.then(|| saved.setup()).transpose()?;
        crate::json_store::write(
            state.path.as_ref().context("VCP profile unavailable")?,
            &saved,
        )?;
        state.saved = saved;
        state.read_failed = false;
        Self::stop(&mut state);
        if let Some(setup) = setup
            && let Err(error) = self.start(&mut state, setup)
        {
            self.phase.send_replace(Phase::Failed);
            return Err(error);
        }
        if !state.saved.config.enabled {
            self.phase.send_replace(Phase::Disabled);
        }
        Ok(())
    }

    fn start(&self, state: &mut State, setup: Setup) -> Result<()> {
        ensure!(!self.closing.is_cancelled(), "Application is closing");
        let cancel = self.closing.child_token();
        let worker_cancel = cancel.clone();
        let services = self.services.clone();
        self.phase.send_replace(Phase::Starting);
        let phase_tx = self.phase.clone();
        let worker = std::thread::Builder::new()
            .name("sumi-vcp-host".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .context("Could not initialize VCP host")
                    .and_then(|runtime| {
                        runtime.block_on(host::run(
                            services,
                            setup,
                            worker_cancel.clone(),
                            &phase_tx,
                        ))
                    });
                if !worker_cancel.is_cancelled() && result.is_err() {
                    // Child transport errors may include sensitive input. Report only the phase.
                    phase_tx.send_replace(Phase::Failed);
                    log::warn!("Sumi VCP host stopped");
                }
            })?;
        state.running = Some(Running { cancel, worker });
        Ok(())
    }

    fn stop(state: &mut State) {
        if let Some(running) = state.running.take() {
            running.cancel.cancel();
            if running.worker.join().is_err() {
                log::error!("Sumi VCP host worker panicked");
            }
        }
    }

    pub fn request_shutdown(&self) {
        self.closing.cancel();
    }

    pub fn shutdown(&self) {
        self.request_shutdown();
        Self::stop(&mut self.state.lock().expect("VCP state poisoned"));
    }
}

impl Drop for Vcp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Saved {
    fn setup(&self) -> Result<Setup> {
        let config = &self.config;
        validate_endpoint(&config.endpoint)?;
        validate_names(&config.node_name, &config.tool_name)?;
        ensure!(!self.protected_key.is_empty(), "Enter the Toolbox key");
        ensure!(
            self.protected_key.len() <= 4096,
            "Invalid Toolbox key storage"
        );
        let key = String::from_utf8(
            credential_protection::unprotect(&self.protected_key)
                .context("Could not open the Toolbox key")?,
        )
        .context("Invalid Toolbox key storage")?;
        validate_key(&key)?;
        Ok(Setup {
            endpoint: config.endpoint.clone(),
            key,
            node_name: config.node_name.clone(),
            tool_name: config.tool_name.clone(),
            grants: config.grants,
        })
    }
}

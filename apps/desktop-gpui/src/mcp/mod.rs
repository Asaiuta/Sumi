//! Optional loopback control adapter; disabled instances own no thread or socket.
pub mod config;
mod http;
mod secret;
#[cfg(test)]
mod tests;
mod tools;

use anyhow::{Context, Result, ensure};
use lyne_app::application::AppServices;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_PORT: u16 = 14559;
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    enabled: bool,
    port: u16,
    protected_key: Vec<u8>,
}
impl Default for Saved {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            protected_key: Vec::new(),
        }
    }
}
#[derive(Clone, Default)]
pub struct Status {
    pub enabled: bool,
    pub port: u16,
    pub listening_port: Option<u16>,
    pub error: Option<String>,
}
struct Running {
    stop: CancellationToken,
    worker: JoinHandle<Result<()>>,
    port: u16,
}
struct State {
    path: Option<PathBuf>,
    saved: Saved,
    running: Option<Running>,
    error: Option<String>,
}
pub struct Mcp {
    services: AppServices,
    state: Mutex<State>,
    stop: Mutex<Option<CancellationToken>>,
    closing: AtomicBool,
}
pub enum Change {
    Enabled(bool),
    Port(u16),
    Restart,
}

impl Mcp {
    pub fn new(services: AppServices) -> Self {
        Self {
            services,
            state: Mutex::new(State {
                path: None,
                saved: Saved::default(),
                running: None,
                error: None,
            }),
            stop: Mutex::new(None),
            closing: AtomicBool::new(false),
        }
    }
    /// Called on the startup worker with the actual isolated profile directory.
    pub fn open(&self, directory: PathBuf) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP state unavailable"))?;
        let path = directory.join("mcp-private.json");
        state.path = Some(path.clone());
        match crate::json_store::read_optional::<Saved>(&path, 16 * 1024) {
            Ok(saved) => state.saved = saved.unwrap_or_default(),
            Err(error) => {
                state.error = Some(crate::tf!(
                    "settings.could_not_read_mcp_configuration",
                    error = format!("{:#}", error)
                ));
                return Ok(());
            }
        }
        if state.saved.enabled
            && let Err(error) = self.start(&mut state)
        {
            state.error = Some(format!("{error:#}"));
        }
        Ok(())
    }
    pub fn status(&self) -> Status {
        let state = self.state.lock().expect("MCP state poisoned");
        let failed = state
            .running
            .as_ref()
            .is_some_and(|r| r.worker.is_finished());
        Status {
            enabled: state.saved.enabled,
            port: state.saved.port,
            listening_port: state.running.as_ref().filter(|_| !failed).map(|r| r.port),
            error: if failed {
                Some(crate::tr!("mcp.stopped").into())
            } else {
                state.error.clone()
            },
        }
    }
    pub fn change(&self, change: Change) -> Result<Status> {
        ensure!(
            !self.closing.load(Ordering::Acquire),
            "Application is closing"
        );
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP state unavailable"))?;
        let mut saved = state.saved.clone();
        let restart = !matches!(change, Change::Port(_));
        match change {
            Change::Enabled(value) => saved.enabled = value,
            Change::Port(port) => {
                ensure!(
                    port >= 1024,
                    crate::tr!("settings.enter_a_port_from_1024_to_65535")
                );
                saved.port = port;
            }
            Change::Restart => {}
        }
        Self::persist(&state, &saved)?;
        state.saved = saved;
        state.error = None;
        if restart {
            Self::stop_running(&mut state)?;
            if state.saved.enabled
                && let Err(error) = self.start(&mut state)
            {
                state.error = Some(format!("{error:#}"));
            }
        }
        drop(state);
        Ok(self.status())
    }
    fn persist(state: &State, saved: &Saved) -> Result<()> {
        crate::json_store::write(
            state.path.as_ref().context("MCP profile is unavailable")?,
            saved,
        )
    }
    fn key(state: &mut State) -> Result<String> {
        if state.saved.protected_key.is_empty() {
            let mut key = [0u8; 32];
            rand::rngs::OsRng.fill_bytes(&mut key);
            let mut saved = state.saved.clone();
            saved.protected_key = secret::transform(&key, true)?;
            Self::persist(state, &saved)?;
            state.saved = saved;
        }
        let key = secret::transform(&state.saved.protected_key, false)?;
        ensure!(key.len() == 32, "Invalid MCP key storage");
        Ok(key.iter().map(|b| format!("{b:02x}")).collect())
    }
    fn start(&self, state: &mut State) -> Result<()> {
        ensure!(
            !self.closing.load(Ordering::Acquire),
            "Application is closing"
        );
        ensure!(
            state.saved.port >= 1024,
            crate::tr!("settings.enter_a_port_from_1024_to_65535")
        );
        let key = Self::key(state)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, state.saved.port))
            .context(crate::tm!("mcp.port_unavailable"))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let tools = tools::Tools {
            services: self.services.clone(),
            permits: Arc::new(tokio::sync::Semaphore::new(4)),
            work: Arc::new(Mutex::new(tokio::task::JoinSet::new())),
        };
        let stop = CancellationToken::new();
        *self.stop.lock().expect("MCP stop poisoned") = Some(stop.clone());
        if self.closing.load(Ordering::Acquire) {
            stop.cancel();
        }
        let cancel = stop.clone();
        let worker = std::thread::Builder::new()
            .name("lyne-mcp".into())
            .spawn(move || runtime.block_on(http::serve(listener, tools, key, cancel)))?;
        state.running = Some(Running {
            stop,
            worker,
            port: state.saved.port,
        });
        Ok(())
    }
    fn stop_running(state: &mut State) -> Result<()> {
        if let Some(running) = state.running.take() {
            running.stop.cancel();
            running
                .worker
                .join()
                .map_err(|_| anyhow::anyhow!("MCP worker failed"))??;
        }
        Ok(())
    }
    pub fn client_config(&self) -> Result<String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP state unavailable"))?;
        let port = state.running.as_ref().map_or(state.saved.port, |r| r.port);
        let key = Self::key(&mut state)?;
        Ok(serde_json::to_string_pretty(
            &serde_json::json!({"mcpServers":{"lyne":{"type":"http","url":format!("http://127.0.0.1:{port}/mcp"),"headers":{"X-MCP-Key":key}}}}),
        )?)
    }
    pub fn request_shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        if let Some(stop) = self.stop.lock().expect("MCP stop poisoned").as_ref() {
            stop.cancel();
        }
    }
    pub fn shutdown(&self) -> Result<()> {
        self.request_shutdown();
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP state unavailable"))?;
        Self::stop_running(&mut state)
    }
}
impl Drop for Mcp {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            log::error!("MCP shutdown failed: {error:#}");
        }
    }
}

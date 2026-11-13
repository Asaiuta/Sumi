//! Explicit measurement build only. Named kernel events wake an owned worker;
//! there is no socket, polling timer, fake player, or production transport path.
use anyhow::{Context, Result, bail, ensure};
use lyne_app::application::{
    AppServices, analysis::LibraryScanRequest, assets::CurrentLyricsRequest,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf, sync::Arc};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
};

struct Signal(HANDLE);
// SAFETY: Kernel event handles permit concurrent waits/signals. The Arc owners close
// each handle exactly once, after the worker has returned.
unsafe impl Send for Signal {}
unsafe impl Sync for Signal {}
impl Signal {
    fn create(name: Option<&str>) -> Result<Arc<Self>> {
        let wide = name.map(|name| name.encode_utf16().chain(Some(0)).collect::<Vec<_>>());
        // SAFETY: The optional UTF-16 name is terminated and lives through the call.
        let handle = unsafe {
            CreateEventW(
                std::ptr::null(),
                0,
                0,
                wide.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            )
        };
        ensure!(
            !handle.is_null(),
            "Create probe signal: {}",
            std::io::Error::last_os_error()
        );
        Ok(Arc::new(Self(handle)))
    }
    fn notify(&self) {
        // SAFETY: This Signal owns a live event handle for the duration of the call.
        unsafe {
            SetEvent(self.0);
        }
    }
}
impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: The last Arc owner closes the handle exactly once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    command: Command,
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    State,
    Diagnostics,
    Catalog,
    Lyrics,
    Scan {
        path: String,
    },
    Queue {
        media_ids: Vec<String>,
        start_media_id: String,
    },
    Play,
    Pause,
    Seek {
        position: f64,
    },
    RenderCounts,
    ResetRenderCounts,
}

fn execute(app: &AppServices, command: Command) -> Result<Value> {
    Ok(match command {
        Command::State => json!({"state": app.playback().snapshot()?.blocking_result()?}),
        Command::RenderCounts => json!({"render_counts": crate::render_probe::snapshot()}),
        Command::ResetRenderCounts => {
            crate::render_probe::reset();
            json!({"reset": true})
        }
        Command::Diagnostics => {
            json!({"diagnostics": app.diagnostics().snapshot()?.blocking_result()?})
        }
        Command::Catalog => json!({"tracks": app.library().catalog()?.blocking_result()?.tracks}),
        Command::Lyrics => {
            let lyrics = app
                .assets()
                .current_lyrics(
                    CurrentLyricsRequest {
                        song_id: None,
                        lyric_dirs: Vec::new(),
                    },
                    Default::default(),
                )?
                .blocking_result()?;
            json!({"lyrics": lyrics.lyrics, "source": lyrics.source})
        }
        Command::Scan { path } => {
            json!({"task": app.analysis().scan_library(LibraryScanRequest { path, display_name: None, source_key: None })?.blocking_result()?})
        }
        Command::Queue {
            media_ids,
            start_media_id,
        } => {
            json!({"state": app.queue().replace_from_media(media_ids, Some(start_media_id))?.blocking_result()?.state})
        }
        Command::Play => json!({"state": app.playback().play()?.blocking_result()?}),
        Command::Pause => json!({"state": app.playback().pause()?.blocking_result()?}),
        Command::Seek { position } => {
            json!({"state": app.playback().seek(position)?.blocking_result()?})
        }
    })
}

pub fn directory_argument() -> Result<Option<PathBuf>> {
    let mut arguments = std::env::args_os().skip(1);
    let Some(flag) = arguments.next() else {
        return Ok(None);
    };
    ensure!(
        flag == "--native-probe",
        "Unknown native measurement argument"
    );
    let directory = arguments
        .next()
        .context("--native-probe requires a fresh directory")?;
    ensure!(
        arguments.next().is_none(),
        "Unexpected native measurement arguments"
    );
    Ok(Some(PathBuf::from(directory)))
}

pub fn start(
    app: AppServices,
    workers: &crate::workers::Workers,
    directory: PathBuf,
) -> Result<()> {
    std::fs::create_dir(&directory).context("Create fresh measurement directory")?;
    let nonce = rand::random::<u64>();
    let request_name = format!("Local\\LyneProbeRequest-{}-{nonce}", std::process::id());
    let response_name = format!("Local\\LyneProbeResponse-{}-{nonce}", std::process::id());
    let request = Signal::create(Some(&request_name))?;
    let response = Signal::create(Some(&response_name))?;
    let cancel = Signal::create(None)?;
    let closing = cancel.clone();
    workers.on_shutdown(move || closing.notify());
    let ready_path = directory.join("ready.json");
    workers.spawn("lyne-measurement", move || {
        let run = || -> Result<()> {
            let signals = [cancel.0, request.0];
            loop {
                // SAFETY: Both Arc-owned events remain live until this worker returns.
                let result = unsafe { WaitForMultipleObjects(2, signals.as_ptr(), 0, INFINITE) };
                if result == WAIT_OBJECT_0 {
                    break;
                }
                if result != WAIT_OBJECT_0 + 1 {
                    bail!(
                        "Wait for measurement command: {}",
                        std::io::Error::last_os_error()
                    );
                }
                let mut bytes = Vec::new();
                std::fs::File::open(directory.join("request.json"))?
                    .take(65537)
                    .read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= 65536, "Measurement command too large");
                let request: Request = serde_json::from_slice(&bytes)?;
                let response_value = match execute(&app, request.command) {
                    Ok(value) => json!({"id": request.id, "result": value}),
                    Err(error) => json!({"id": request.id, "error": error.to_string()}),
                };
                std::fs::write(
                    directory.join("response.json"),
                    serde_json::to_vec(&response_value)?,
                )?;
                response.notify();
            }
            Ok(())
        };
        if let Err(error) = run() {
            log::error!("Native measurement worker: {error:#}");
        }
    })?;
    std::fs::write(
        ready_path,
        serde_json::to_vec(&json!({
            "protocol": 1,
            "pid": std::process::id(),
            "request_event": request_name,
            "response_event": response_name,
        }))?,
    )?;
    Ok(())
}

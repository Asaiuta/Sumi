//! Explicit measurement build only. Named kernel events wake an owned worker;
//! there is no socket, polling timer, fake player, or production transport path.
mod arguments;
pub use arguments::{arguments, no_activate_requested};

use anyhow::{Context, Result, bail, ensure};
use lyne_app::application::{AppServices, analysis::LibraryScanRequest};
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
    Settings,
    DownloadSettings {
        change: lyne_app::application::downloads::SettingsChange,
    },
    DownloadEnqueue {
        tracks: Vec<lyne_app::application::downloads::DownloadTrack>,
        quality: Option<String>,
    },
    DownloadPage {
        filter: lyne_app::application::downloads::Filter,
        offset: usize,
        limit: usize,
    },
    DownloadAction {
        id: i64,
        action: lyne_app::application::downloads::Action,
    },
    DownloadClear,
    DownloadProgress,
    Diagnostics,
    Catalog,
    LibraryRoots,
    WebdavSource {
        base_url: String,
    },
    ScanSettings {
        scan_on_startup: bool,
        watch_folders: bool,
    },
    Rescan {
        root_id: i64,
        mode: lyne_app::application::analysis::library::LibraryScanMode,
    },
    CancelScan {
        task_id: u64,
    },
    RemoveRoot {
        root_id: i64,
    },
    Lyrics,
    Scan {
        path: String,
    },
    Queue {
        media_ids: Vec<String>,
        start_media_id: String,
    },
    QueueFixture {
        count: usize,
        current_path: String,
    },
    QueueSnapshot,
    StartQueueFrameMeasure,
    StopQueueFrameMeasure,
    Play,
    Pause,
    Seek {
        position: f64,
    },
    RenderCounts,
    ResetRenderCounts,
    OpenPlayer,
    ClosePlayer,
    Hide,
    Quit,
}

pub struct Metadata {
    pub lyrics: Arc<std::sync::Mutex<crate::client::Lyrics>>,
    pub artwork: Arc<std::sync::Mutex<crate::client::Artwork>>,
}

fn execute(app: &AppServices, metadata: &Metadata, command: Command) -> Result<Value> {
    Ok(match command {
        Command::State => json!({"state": app.playback().snapshot()?.blocking_result()?}),
        Command::Settings => json!({"settings": app.settings().snapshot()?.blocking_result()?}),
        Command::DownloadSettings { change } => {
            json!({"settings": app.downloads().change_settings(change)?.blocking_result()?})
        }
        Command::DownloadEnqueue { tracks, quality } => {
            json!({"enqueued": app.downloads().enqueue(tracks, quality)?.blocking_result()?})
        }
        Command::DownloadPage {
            filter,
            offset,
            limit,
        } => json!({"page": app.downloads().page(filter, offset, limit)?.blocking_result()?}),
        Command::DownloadAction { id, action } => {
            app.downloads().action(id, action)?.blocking_result()?;
            json!({"ok":true})
        }
        Command::DownloadClear => {
            app.downloads().clear_completed()?.blocking_result()?;
            json!({"ok":true})
        }
        Command::DownloadProgress => json!({"progress":app.downloads().progress()?}),
        Command::RenderCounts => json!({"render_counts": crate::render_probe::snapshot()}),
        Command::ResetRenderCounts => {
            crate::render_probe::reset();
            json!({"reset": true})
        }
        Command::OpenPlayer | Command::ClosePlayer | Command::Hide | Command::Quit => {
            json!({"accepted": true})
        }
        Command::Diagnostics => {
            json!({"diagnostics": app.diagnostics().snapshot()?.blocking_result()?})
        }
        Command::Catalog => json!({"tracks": app.library().catalog()?.blocking_result()?.tracks}),
        Command::LibraryRoots => json!({
            "roots": app.library().roots()?.blocking_result()?,
            "tasks": app.analysis().tasks(Some(lyne_app::application::analysis::tasks::TaskKind::LibraryScan), 500)?.blocking_result()?,
            "settings": app.library().scan_settings()?.blocking_result()?,
        }),
        Command::WebdavSource { base_url } => {
            let source = app
                .webdav()
                .save(lyne_app::application::webdav::SaveSource {
                    source_key: "fixture".into(),
                    display_name: Some("WebDAV fixture".into()),
                    base_url,
                    username: None,
                    password: None,
                    make_default: true,
                })?
                .blocking_result()?;
            json!({"source": source})
        }
        Command::ScanSettings {
            scan_on_startup,
            watch_folders,
        } => json!({
            "settings": app.library().save_scan_settings(lyne_app::application::library::LibraryScanSettings { scan_on_startup, watch_folders })?.blocking_result()?,
        }),
        Command::Rescan { root_id, mode } => {
            json!({"task": app.analysis().rescan_library(root_id, mode)?.blocking_result()?})
        }
        Command::CancelScan { task_id } => {
            let canceled = app
                .analysis()
                .cancel(
                    task_id,
                    lyne_app::application::analysis::tasks::TaskKind::LibraryScan,
                )?
                .blocking_result()?;
            json!({"canceled": canceled == lyne_app::application::analysis::tasks::CancelResult::Canceled})
        }
        Command::RemoveRoot { root_id } => {
            app.library().delete_root(root_id)?.blocking_result()?;
            json!({"removed": root_id})
        }
        Command::Lyrics => {
            let lyrics = metadata
                .lyrics
                .lock()
                .expect("lyric snapshot poisoned")
                .clone();
            let artwork = metadata.artwork.lock().expect("artwork snapshot poisoned");
            json!({"lyrics": lyrics.lines, "source": lyrics.source, "format": lyrics.format,
                "track": lyrics.track, "revision": lyrics.revision, "error": lyrics.error.is_some(),
                "artwork_revision": artwork.revision, "artwork_bytes": artwork.bytes.len()})
        }
        Command::Scan { path } => {
            json!({"task": app.analysis().scan_library(LibraryScanRequest { path, display_name: None, source_key: None, mode: Default::default() })?.blocking_result()?})
        }
        Command::Queue {
            media_ids,
            start_media_id,
        } => {
            json!({"state": app.queue().replace_from_media(media_ids, Some(start_media_id))?.blocking_result()?.state})
        }
        Command::QueueFixture {
            count,
            current_path,
        } => {
            ensure!(
                (2..=10_000).contains(&count),
                "Queue fixture count must be between 2 and 10,000"
            );
            let sources = (0..count)
                .map(|index| lyne_app::application::queue::QueueSource {
                    path: if index == 0 {
                        current_path.clone()
                    } else {
                        format!("https://queue-fixture.invalid/track-{index:05}.mp3")
                    },
                    source_key: None,
                })
                .collect();
            app.queue().replace(sources)?.blocking_result()?;
            let entries = app.queue().entries()?.blocking_result()?;
            let first = entries.first().context("Queue fixture is empty")?;
            let current_entry_id = first.entry_id;
            let state = app
                .queue()
                .play(Some(current_entry_id), None)?
                .blocking_result()?;
            app.playback().pause()?.blocking_result()?;
            json!({"count": entries.len(), "current_entry_id": current_entry_id, "state": state})
        }
        Command::QueueSnapshot => {
            let entries = app.queue().entries()?.blocking_result()?;
            let head = entries
                .iter()
                .take(8)
                .map(|entry| {
                    json!({
                        "entry_id": entry.entry_id,
                        "source_path": entry.source_path,
                        "status": entry.status,
                    })
                })
                .collect::<Vec<_>>();
            json!({"count": entries.len(), "head": head})
        }
        Command::StartQueueFrameMeasure => {
            crate::render_probe::start_queue_frame_measure();
            json!({"started": true})
        }
        Command::StopQueueFrameMeasure => {
            let samples = crate::render_probe::stop_queue_frame_measure();
            let mut ordered = samples.clone();
            ordered.sort_unstable();
            let percentile = |percent| {
                ordered
                    .get((ordered.len().saturating_sub(1) * percent) / 100)
                    .copied()
            };
            json!({
                "sample_count": ordered.len(),
                "p50_us": percentile(50),
                "p95_us": percentile(95),
                "max_us": ordered.last().copied(),
                "frame_intervals_us": samples,
            })
        }
        Command::Play => json!({"state": app.playback().play()?.blocking_result()?}),
        Command::Pause => json!({"state": app.playback().pause()?.blocking_result()?}),
        Command::Seek { position } => {
            json!({"state": app.playback().seek(position)?.blocking_result()?})
        }
    })
}

pub fn directory_argument() -> Result<Option<PathBuf>> {
    Ok(arguments()?.directory)
}

pub fn start(
    app: AppServices,
    workers: &crate::workers::Workers,
    directory: PathBuf,
    actions: async_channel::Sender<crate::actions::Action>,
    metadata: Metadata,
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
                let action = match &request.command {
                    Command::OpenPlayer => Some(crate::actions::Action::Shortcut(
                        crate::shortcuts::Action::OpenPlayer,
                    )),
                    Command::ClosePlayer => Some(crate::actions::Action::Shortcut(
                        crate::shortcuts::Action::ClosePlayer,
                    )),
                    Command::Hide => Some(crate::actions::Action::HideWindow),
                    Command::Quit => Some(crate::actions::Action::Quit),
                    _ => None,
                };
                let response_value = match execute(&app, &metadata, request.command) {
                    Ok(value) => json!({"id": request.id, "result": value}),
                    Err(error) => json!({"id": request.id, "error": error.to_string()}),
                };
                std::fs::write(
                    directory.join("response.json"),
                    serde_json::to_vec(&response_value)?,
                )?;
                response.notify();
                if let Some(action) = action {
                    actions
                        .try_send(action)
                        .context("Enqueue measured desktop action")?;
                }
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
            "no_activate": no_activate_requested(),
            "request_event": request_name,
            "response_event": response_name,
        }))?,
    )?;
    Ok(())
}

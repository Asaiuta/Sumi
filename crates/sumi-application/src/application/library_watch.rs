//! Event-driven local-library maintenance. One OS watcher and one sleeping
//! supervisor reuse scan admission; neither file events nor idle roots own jobs.
use super::analysis::library_scheduler::ScanIntent;
use super::{AppError, AppServices, analysis::library::LibraryScanMode, state::AppState};
use crate::app_database::{LibraryRootScanStatus, LibraryRootSourceKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Notify;

#[cfg(test)]
mod tests;

const QUIET: Duration = Duration::from_millis(600);
const MAX_DELAY: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryScanSettings {
    pub scan_on_startup: bool,
    pub watch_folders: bool,
}

impl Default for LibraryScanSettings {
    fn default() -> Self {
        Self {
            scan_on_startup: true,
            watch_folders: true,
        }
    }
}

pub(crate) struct WatchState {
    settings: Mutex<LibraryScanSettings>,
    path: PathBuf,
    pub changed: Arc<Notify>,
    #[cfg(test)]
    ready: tokio::sync::watch::Sender<u64>,
}

impl WatchState {
    pub fn load(directory: &Path) -> Self {
        let path = directory.join("library-scan.json");
        let settings = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            settings: Mutex::new(settings),
            path,
            changed: Arc::new(Notify::new()),
            #[cfg(test)]
            ready: tokio::sync::watch::channel(0).0,
        }
    }
    pub fn settings(&self) -> LibraryScanSettings {
        *self.settings.lock()
    }
    pub fn save(&self, settings: LibraryScanSettings) -> Result<(), AppError> {
        let bytes =
            serde_json::to_vec_pretty(&settings).map_err(|e| AppError::Failed(e.to_string()))?;
        crate::atomic_file::write(&self.path, &bytes).map_err(AppError::Failed)?;
        *self.settings.lock() = settings;
        self.changed.notify_one();
        Ok(())
    }
}

#[derive(Clone)]
struct Dirty {
    first: Instant,
    last: Instant,
    intent: ScanIntent,
}
impl Dirty {
    fn deadline(&self) -> Instant {
        (self.last + QUIET).min(self.first + MAX_DELAY)
    }
}

#[derive(Default)]
struct Inbox {
    roots: Vec<(i64, PathBuf)>,
    // At most one entry per configured root, independent of event/file count.
    dirty: BTreeMap<i64, Dirty>,
    topology_changed: bool,
}
impl Inbox {
    fn mark(&mut self, id: i64, intent: impl Into<ScanIntent>, now: Instant) {
        let intent = intent.into();
        if let Some(entry) = self.dirty.get_mut(&id) {
            entry.last = now;
            entry.intent.merge(intent);
        } else {
            self.dirty.insert(
                id,
                Dirty {
                    first: now,
                    last: now,
                    intent,
                },
            );
        }
    }
    fn all(&mut self, mode: LibraryScanMode, now: Instant) {
        for index in 0..self.roots.len() {
            self.mark(self.roots[index].0, mode, now);
        }
    }
    fn event(&mut self, event: notify::Result<Event>, excluded: &Path) -> bool {
        let now = Instant::now();
        let event = match event {
            Ok(event) if !event.need_rescan() => event,
            _ => {
                self.all(LibraryScanMode::Full, now);
                self.topology_changed = true;
                return true;
            }
        };
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        let directory = matches!(
            event.kind,
            EventKind::Create(notify::event::CreateKind::Folder)
                | EventKind::Remove(notify::event::RemoveKind::Folder)
                // Windows does not retain the removed entry's type. A missing
                // album.v2 may be a directory, so its extension cannot exclude it.
                | EventKind::Remove(notify::event::RemoveKind::Any)
                | EventKind::Modify(notify::event::ModifyKind::Name(notify::event::RenameMode::From))
        );
        let mut changed = false;
        for path in &event.paths {
            if path.starts_with(excluded) {
                continue;
            }
            let mode = relevant_path(path);
            for index in 0..self.roots.len() {
                let (id, root) = &self.roots[index];
                let ancestor = root.starts_with(path);
                let visible_child = path.strip_prefix(root).is_ok_and(|p| !hidden_path(p));
                if ancestor || (visible_child && (mode.is_some() || directory)) {
                    let id = *id;
                    let mut intent = ScanIntent::from(mode.unwrap_or_default());
                    if is_cover_path(path)
                        && let Some(directory) = path.parent()
                    {
                        intent.force_cover_dir(directory);
                    }
                    self.mark(id, intent, now);
                    self.topology_changed |= ancestor;
                    changed = true;
                }
            }
        }
        changed
    }
}

fn hidden_path(path: &Path) -> bool {
    path.components()
        .any(|c| c.as_os_str().to_str().is_some_and(|s| s.starts_with('.')))
}

fn is_cover_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|extension| {
            ["jpg", "jpeg", "png", "webp"]
                .iter()
                .any(|e| extension.eq_ignore_ascii_case(e))
        })
}

fn relevant_path(path: &Path) -> Option<LibraryScanMode> {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ["jpg", "jpeg", "png", "webp", "cue"]
        .iter()
        .any(|e| extension.eq_ignore_ascii_case(e))
        || extension.is_empty()
        || path.is_dir()
        || super::analysis::library_worker::is_supported_media_path(path)
    {
        Some(LibraryScanMode::Incremental)
    } else {
        None
    }
}

struct Watches {
    watcher: Option<RecommendedWatcher>,
    paths: BTreeMap<PathBuf, bool>,
    stopped: std::sync::mpsc::Receiver<()>,
}

struct EventHandler {
    inbox: Arc<Mutex<Inbox>>,
    wake: Arc<Notify>,
    excluded: PathBuf,
    stopped: std::sync::mpsc::Sender<()>,
}
impl notify::EventHandler for EventHandler {
    fn handle_event(&mut self, event: notify::Result<Event>) {
        if self.inbox.lock().event(event, &self.excluded) {
            self.wake.notify_one();
        }
    }
}
impl Drop for EventHandler {
    fn drop(&mut self) {
        let _ = self.stopped.send(());
    }
}
impl Drop for Watches {
    fn drop(&mut self) {
        drop(self.watcher.take());
        // notify's Windows Drop only sends Stop. The callback's final drop is
        // the acknowledgement that native watches and in-flight callbacks exited.
        let _ = self.stopped.recv();
    }
}
impl Watches {
    fn reconcile(&mut self, roots: &[(i64, PathBuf)]) {
        let Some(watcher) = self.watcher.as_mut() else {
            return;
        };
        let mut wanted = BTreeMap::new();
        for (_, root) in roots {
            if root.is_dir() {
                wanted.insert(root.clone(), true);
            }
            // A parent watch detects root replacement/removal. For an offline
            // volume, keep the nearest available ancestor and retry on its event.
            if let Some(parent) = root.ancestors().skip(1).find(|p| p.is_dir()) {
                wanted.entry(parent.to_path_buf()).or_insert(false);
            }
        }
        for (path, recursive) in &self.paths {
            if wanted.get(path) != Some(recursive) {
                let _ = watcher.unwatch(path);
            }
        }
        let mut installed = BTreeMap::new();
        for (path, recursive) in wanted {
            if self.paths.get(&path) == Some(&recursive)
                || watcher
                    .watch(
                        &path,
                        if recursive {
                            RecursiveMode::Recursive
                        } else {
                            RecursiveMode::NonRecursive
                        },
                    )
                    .is_ok()
            {
                installed.insert(path, recursive);
            } else {
                log::warn!("Cannot watch library directory '{}'", path.display());
            }
        }
        self.paths = installed;
    }
}

pub(crate) fn spawn_supervisor(state: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        let services = AppServices::from_state(&state);
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let wake = Arc::new(Notify::new());
        let mut watches: Option<Watches> = None;
        let mut initial = true;
        let mut reconfigure = true;
        let mut roots = Vec::<super::library::LibraryRootRecord>::new();
        loop {
            if state.closing.is_cancelled() {
                break;
            }
            let settings = state.library_watch.settings();
            if reconfigure {
                let updated = match services.library().roots() {
                    Ok(ticket) => match ticket.result().await {
                        Ok(roots) => roots,
                        Err(error) => {
                            log::warn!("Could not load library roots for watcher: {error}");
                            tokio::select! {
                                _ = state.closing.cancelled() => break,
                                _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                            }
                            continue;
                        }
                    },
                    Err(error) => {
                        log::warn!("Could not start library root query for watcher: {error}");
                        tokio::select! {
                            _ = state.closing.cancelled() => break,
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                        }
                        continue;
                    }
                };
                roots = updated
                    .into_iter()
                    .filter(|r| r.source_kind == LibraryRootSourceKind::Local)
                    .collect();
                {
                    let mut inbox = inbox.lock();
                    inbox.roots = roots
                        .iter()
                        .map(|r| (r.root_id, PathBuf::from(&r.source_path)))
                        .collect();
                    inbox
                        .dirty
                        .retain(|id, _| roots.iter().any(|r| r.root_id == *id));
                    if !settings.watch_folders {
                        inbox.dirty.clear();
                    }
                    if initial && settings.scan_on_startup {
                        for root in &roots {
                            inbox.mark(
                                root.root_id,
                                LibraryScanMode::Incremental,
                                Instant::now() - QUIET,
                            );
                        }
                    }
                }
                initial = false;
                let watch_roots = if settings.watch_folders {
                    inbox.lock().roots.clone()
                } else {
                    Vec::new()
                };
                let callback_inbox = inbox.clone();
                let callback_wake = wake.clone();
                let excluded = state
                    .runtime_paths
                    .app_data_dir
                    .canonicalize()
                    .unwrap_or_else(|_| state.runtime_paths.app_data_dir.clone());
                watches = tokio::task::spawn_blocking(move || {
                    if watch_roots.is_empty() {
                        return None;
                    }
                    let mut watches = watches.or_else(|| {
                        let (stopped, received) = std::sync::mpsc::channel();
                        notify::recommended_watcher(EventHandler {
                            inbox: callback_inbox,
                            wake: callback_wake,
                            excluded,
                            stopped,
                        })
                        .map(|watcher| Watches {
                            watcher: Some(watcher),
                            paths: BTreeMap::new(),
                            stopped: received,
                        })
                        .map_err(|e| log::error!("Library watcher failed: {e}"))
                        .ok()
                    });
                    if let Some(watches) = &mut watches {
                        watches.reconcile(&watch_roots);
                    }
                    watches
                })
                .await
                .unwrap_or(None);
                #[cfg(test)]
                state.library_watch.ready.send_modify(|v| *v += 1);
                reconfigure = false;
            }

            let now = Instant::now();
            let due = {
                let mut inbox = inbox.lock();
                let due: BTreeMap<_, _> = inbox
                    .dirty
                    .iter()
                    .filter(|(_, d)| d.deadline() <= now)
                    .map(|(id, d)| (*id, d.clone()))
                    .collect();
                for id in due.keys() {
                    inbox.dirty.remove(id);
                }
                if !due.is_empty() {
                    reconfigure = std::mem::take(&mut inbox.topology_changed);
                }
                due
            };
            for root in &roots {
                if !due.contains_key(&root.root_id) {
                    continue;
                }
                let intent = due[&root.root_id].intent.clone();
                let result = match services
                    .analysis()
                    .rescan_library_intent(root.root_id, intent.clone())
                {
                    Ok(ticket) => ticket.result().await,
                    Err(error) => Err(error),
                };
                match result {
                    Err(AppError::Busy) => inbox.lock().mark(root.root_id, intent, Instant::now()),
                    Ok(_) | Err(AppError::Closing) => {}
                    Err(error) => {
                        log::warn!("Automatic scan of '{}' failed: {error}", root.source_path);
                        let owned = state.clone();
                        let id = root.root_id;
                        if let Ok(ticket) = state.control.submit(move || {
                            owned
                                .app_db
                                .update_library_root_scan_status(
                                    id,
                                    LibraryRootScanStatus::Error,
                                    None,
                                    None,
                                    None,
                                )
                                .map_err(AppError::Database)?;
                            owned.changes.publish(&[super::changes::Domain::Catalog]);
                            Ok(())
                        }) {
                            let _ = ticket.result().await;
                        }
                    }
                }
            }
            let deadline = {
                let inbox = inbox.lock();
                inbox.dirty.values().map(|d| d.deadline()).min()
            };
            if reconfigure {
                continue;
            }
            tokio::select! {
                biased;
                _ = state.closing.cancelled() => break,
                _ = state.library_watch.changed.notified() => { reconfigure = true; },
                _ = wake.notified() => {},
                _ = async {
                    if let Some(deadline) = deadline { tokio::time::sleep_until(deadline.into()).await; }
                    else { std::future::pending::<()>().await; }
                } => {},
            }
        }
        // Drop native handles off the executor and join before runtime shutdown.
        let _ = tokio::task::spawn_blocking(move || drop(watches)).await;
    })
}

//! Bounded scan intents. Mutations and dispatch run on the existing control lane;
//! waiting supervisors own no blocking thread and shutdown joins every worker.
use super::{
    library::LibraryScanMode,
    library_root::LibraryScanRoot,
    tasks::{self, StartedTask, TaskKind, TaskOwner, TaskStatus},
};
use crate::{
    app_database::LibraryRootScanStatus,
    application::{AppError, changes::Domain, playback::now_epoch_secs, state::AppState},
};
use parking_lot::Mutex;
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

#[cfg(test)]
mod tests;

pub(crate) const MAX_PENDING_SCANS: usize = 32;

/// Scheduler-owned refresh intent; public Full/Incremental retain their meaning.
#[derive(Clone, Debug)]
pub(crate) struct ScanIntent {
    pub(crate) mode: LibraryScanMode,
    force_cover_dirs: std::collections::BTreeSet<String>,
}

impl From<LibraryScanMode> for ScanIntent {
    fn from(mode: LibraryScanMode) -> Self {
        Self {
            mode,
            force_cover_dirs: Default::default(),
        }
    }
}

impl ScanIntent {
    pub(crate) fn force_cover_dir(&mut self, directory: &std::path::Path) {
        if self.mode == LibraryScanMode::Full {
            return;
        }
        self.force_cover_dirs.insert(Self::directory_key(directory));
        // Both event storms and same-root reruns retain bounded intent data.
        if self.force_cover_dirs.len() > 256
            || self.force_cover_dirs.iter().map(String::len).sum::<usize>() > 64 * 1024
        {
            self.mode = LibraryScanMode::Full;
            self.force_cover_dirs.clear();
        }
    }

    pub(crate) fn merge(&mut self, other: Self) {
        if self.mode == LibraryScanMode::Full || other.mode == LibraryScanMode::Full {
            self.mode = LibraryScanMode::Full;
            self.force_cover_dirs.clear();
            return;
        }
        for directory in other.force_cover_dirs {
            self.force_cover_dir(std::path::Path::new(&directory));
        }
    }

    pub(crate) fn forces_cover(&self, media: &std::path::Path) -> bool {
        media.parent().is_some_and(|directory| {
            self.force_cover_dirs
                .contains(&Self::directory_key(directory))
        })
    }

    fn directory_key(directory: &std::path::Path) -> String {
        let path = directory.to_string_lossy();
        let normalized = crate::library_catalog::path::normalize_media_path_for_id(&path)
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_string();
        if cfg!(windows) {
            normalized.to_lowercase()
        } else {
            normalized
        }
    }
}

/// Owns scan admission, queued/running roots, supervisor lifetime and worker limits.
pub(crate) struct LibraryScans {
    scheduler: Mutex<LibraryScanScheduler>,
    jobs: crate::application::jobs::Jobs,
    admission: Arc<Semaphore>,
    concurrency_limit: usize,
    max_workers: usize,
    cover_max_bytes: u64,
}

pub(crate) struct ScanCapacity {
    pub concurrency_limit: usize,
    pub available_permits: usize,
    pub max_workers: usize,
    pub cover_max_bytes: u64,
}

impl LibraryScans {
    pub(crate) fn new(
        handle: tokio::runtime::Handle,
        concurrency: usize,
        max_workers: usize,
        cover_max_bytes: u64,
    ) -> Self {
        let concurrency = concurrency.max(1);
        Self {
            scheduler: Mutex::default(),
            jobs: crate::application::jobs::Jobs::new(handle, concurrency + MAX_PENDING_SCANS),
            admission: Arc::new(Semaphore::new(concurrency)),
            concurrency_limit: concurrency,
            max_workers: max_workers.max(1),
            cover_max_bytes,
        }
    }

    pub(super) fn coalesce_or_check_capacity(
        &self,
        root: &LibraryScanRoot,
        intent: ScanIntent,
    ) -> Result<Option<StartedTask>, AppError> {
        let mut scheduler = self.scheduler.lock();
        if let Some(started) = scheduler.coalesce(root, intent) {
            return Ok(Some(started));
        }
        scheduler.check_capacity()?;
        Ok(None)
    }

    pub(super) fn running(&self, root_id: i64) -> bool {
        self.scheduler.lock().running(root_id)
    }

    pub(super) fn enqueue(
        &self,
        root: LibraryScanRoot,
        root_id: i64,
        started: StartedTask,
        intent: ScanIntent,
        dispatch: oneshot::Sender<Dispatch>,
    ) {
        self.scheduler
            .lock()
            .push(root, root_id, started, intent, dispatch);
    }

    pub(super) fn supervise(
        &self,
        operation: impl std::future::Future<Output = Result<(), AppError>> + Send + 'static,
    ) -> Result<crate::application::jobs::Ticket<()>, AppError> {
        self.jobs.spawn_drain(operation)
    }

    #[cfg(test)]
    pub(crate) fn hold_next_for_test(&self, before: impl FnOnce() + Send + 'static) {
        self.scheduler.lock().before_scan = Some(Box::new(before));
    }

    #[cfg(test)]
    pub(super) fn before_scan(&self) -> Option<Box<dyn FnOnce() + Send>> {
        self.scheduler.lock().before_scan.take()
    }

    pub(crate) fn active(&self, root_id: i64) -> bool {
        self.scheduler.lock().active(root_id)
    }

    pub(crate) fn max_workers(&self) -> usize {
        self.max_workers
    }
    pub(crate) fn cover_max_bytes(&self) -> u64 {
        self.cover_max_bytes
    }

    pub(crate) fn capacity(&self) -> ScanCapacity {
        ScanCapacity {
            concurrency_limit: self.concurrency_limit,
            available_permits: self.admission.available_permits(),
            max_workers: self.max_workers,
            cover_max_bytes: self.cover_max_bytes,
        }
    }

    pub(crate) fn close(&self) {
        self.admission.close();
        self.jobs.close();
    }

    pub(crate) async fn drain(&self) -> Result<(), AppError> {
        self.jobs.drain().await
    }

    fn dispatch(&self) {
        let mut scheduler = self.scheduler.lock();
        // Skip blocked same-root reruns so unrelated roots can use free slots.
        while let Some(index) = scheduler
            .pending
            .iter()
            .position(|scan| !scheduler.running(scan.root_id))
        {
            let Ok(permit) = self.admission.clone().try_acquire_owned() else {
                break;
            };
            let Some(scan) = scheduler.pending.remove(index) else {
                break;
            };
            let id = scan.started.task_id;
            let root_id = scan.root_id;
            if scan
                .dispatch
                .send(Dispatch {
                    permit,
                    intent: scan.intent,
                })
                .is_ok()
            {
                scheduler.running.push((id, root_id));
            }
        }
    }
}

struct PendingScan {
    root: LibraryScanRoot,
    root_id: i64,
    started: StartedTask,
    intent: ScanIntent,
    dispatch: oneshot::Sender<Dispatch>,
}

pub(super) struct Dispatch {
    pub permit: OwnedSemaphorePermit,
    pub intent: ScanIntent,
}

#[derive(Default)]
pub(crate) struct LibraryScanScheduler {
    pending: VecDeque<PendingScan>,
    running: Vec<(u64, i64)>,
    #[cfg(test)]
    pub(super) before_scan: Option<Box<dyn FnOnce() + Send>>,
}

impl LibraryScanScheduler {
    pub(super) fn coalesce(
        &mut self,
        root: &LibraryScanRoot,
        intent: ScanIntent,
    ) -> Option<StartedTask> {
        self.pending
            .iter_mut()
            .find(|scan| scan.root == *root)
            .map(|scan| {
                scan.intent.merge(intent);
                scan.started.clone()
            })
    }

    pub(super) fn check_capacity(&self) -> Result<(), AppError> {
        if self.pending.len() >= MAX_PENDING_SCANS {
            Err(AppError::Busy)
        } else {
            Ok(())
        }
    }

    pub(super) fn running(&self, root_id: i64) -> bool {
        self.running.iter().any(|(_, root)| *root == root_id)
    }

    pub(crate) fn active(&self, root_id: i64) -> bool {
        self.running(root_id) || self.pending.iter().any(|scan| scan.root_id == root_id)
    }

    pub(super) fn push(
        &mut self,
        root: LibraryScanRoot,
        root_id: i64,
        started: StartedTask,
        intent: ScanIntent,
        dispatch: oneshot::Sender<Dispatch>,
    ) {
        self.pending.push_back(PendingScan {
            root,
            root_id,
            started,
            intent,
            dispatch,
        });
    }

    fn remove_pending(&mut self, id: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|scan| scan.started.task_id != id);
        before != self.pending.len()
    }

    fn root_status(&self, root_id: i64) -> Option<LibraryRootScanStatus> {
        if self.running(root_id) {
            Some(LibraryRootScanStatus::Scanning)
        } else if self.pending.iter().any(|scan| scan.root_id == root_id) {
            Some(LibraryRootScanStatus::Queued)
        } else {
            None
        }
    }
}

pub(super) fn dispatch(state: &AppState) {
    if state.closing.is_cancelled() {
        return;
    }
    state.library_scans.dispatch();
}

/// Called after the task has been marked canceled. A running owner keeps the
/// root reserved until its blocking worker has exited, even if its reply is terminal.
pub(super) fn cancel_scan(state: &AppState, id: u64, root_id: i64) -> Result<(), AppError> {
    let status = {
        let mut scheduler = state.library_scans.scheduler.lock();
        scheduler.remove_pending(id);
        scheduler
            .root_status(root_id)
            .unwrap_or(LibraryRootScanStatus::Canceled)
    };
    state
        .app_db
        .update_library_root_scan_status(
            root_id,
            status,
            None,
            None,
            (status == LibraryRootScanStatus::Canceled).then(now_epoch_secs),
        )
        .map_err(AppError::Database)?;
    dispatch(state);
    Ok(())
}

/// Deleting a waiting root retires its intent. Running workers must first exit.
pub(crate) fn prepare_root_removal(state: &AppState, root_id: i64) -> Result<(), AppError> {
    let pending = {
        let scheduler = state.library_scans.scheduler.lock();
        if scheduler.running(root_id) {
            return Err(AppError::Conflict(
                "Library root cannot be deleted while a scan is in progress".into(),
            ));
        }
        scheduler
            .pending
            .iter()
            .find(|scan| scan.root_id == root_id)
            .map(|scan| scan.started.task_id)
    };
    if let Some(id) = pending {
        let token = state.analysis_tasks.token(id);
        if let Some(token) = token {
            token.cancel();
        }
        state.analysis_tasks.update(
            id,
            TaskStatus::Canceled,
            None,
            Some("Library root removed".into()),
        )?;
        cancel_scan(state, id, root_id)?;
    }
    Ok(())
}

/// The supervisor calls this only after joining the actual scan (including a panic).
pub(super) async fn finish(
    state: &Arc<AppState>,
    started: StartedTask,
    root_id: i64,
    result: Result<(), AppError>,
    permit: Option<OwnedSemaphorePermit>,
    owner: TaskOwner,
) -> Result<(), AppError> {
    let owned = state.clone();
    state
        .control
        .submit_wait(move || {
            let id = started.task_id;
            if permit.is_some() {
                // Join has completed even if the worker panicked. Keep this cleanup
                // in the supervisor so an unwind cannot strand the temporary set.
                super::library_worker::clear_library_scan_seen_set(&owned, id);
            }
            let (owned_root, status) = {
                let mut scheduler = owned.library_scans.scheduler.lock();
                let removed = scheduler.remove_pending(id)
                    || scheduler.running.iter().any(|(task, _)| *task == id);
                scheduler.running.retain(|(task, _)| *task != id);
                (removed, scheduler.root_status(root_id))
            };
            let terminal = match result {
                Ok(()) => Ok(()),
                Err(error) => owned.analysis_tasks.update(
                    id,
                    super::service::status_for_error(&error),
                    None,
                    Some(error.to_string()),
                ),
            };
            let task = owned.analysis_tasks.read(id, TaskKind::LibraryScan);
            let root_result = task.and_then(|task| {
                // A pending cancellation already retired ownership synchronously. Its
                // late supervisor must not overwrite a newer scan's completed root.
                if !owned_root {
                    return Ok(());
                }
                let status = status.unwrap_or(match task.status {
                    TaskStatus::Canceled => LibraryRootScanStatus::Canceled,
                    TaskStatus::Success => match &task.result {
                        Some(tasks::TaskResult::Library(progress))
                            if progress.partial_reason.is_some() =>
                        {
                            LibraryRootScanStatus::Partial
                        }
                        _ => LibraryRootScanStatus::Completed,
                    },
                    _ => LibraryRootScanStatus::Error,
                });
                owned
                    .app_db
                    .update_library_root_scan_status(
                        root_id,
                        status,
                        None,
                        None,
                        matches!(
                            status,
                            LibraryRootScanStatus::Canceled | LibraryRootScanStatus::Error
                        )
                        .then(now_epoch_secs),
                    )
                    .map_err(AppError::Database)
            });
            // TaskOwner also resolves a worker that returned without a terminal record.
            drop(owner);
            // Release capacity only after exit and terminal persistence, then wake existing waiters.
            drop(permit);
            dispatch(&owned);
            owned.changes.publish(&[Domain::Catalog]);
            terminal.and(root_result)
        })
        .await?
        .result()
        .await
}

//! Bounded scan intents. Mutations and dispatch run on the existing control lane;
//! waiting supervisors own no blocking thread and shutdown joins every worker.
use super::{
    library::LibraryScanMode,
    library_root::LibraryScanRoot,
    tasks::{self, StartedTask, TaskKind, TaskOwner, TaskStatus},
};
use crate::application::{changes::Domain, playback::now_epoch_secs, state::AppState, AppError};
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{oneshot, OwnedSemaphorePermit};

#[cfg(test)]
mod tests;

pub(crate) const MAX_PENDING_SCANS: usize = 32;

struct PendingScan {
    root: LibraryScanRoot,
    root_id: i64,
    started: StartedTask,
    mode: LibraryScanMode,
    dispatch: oneshot::Sender<Dispatch>,
}

pub(super) struct Dispatch {
    pub permit: OwnedSemaphorePermit,
    pub mode: LibraryScanMode,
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
        mode: LibraryScanMode,
    ) -> Option<StartedTask> {
        self.pending
            .iter_mut()
            .find(|scan| scan.root == *root)
            .map(|scan| {
                scan.mode = scan.mode.max(mode);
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
        mode: LibraryScanMode,
        dispatch: oneshot::Sender<Dispatch>,
    ) {
        self.pending.push_back(PendingScan {
            root,
            root_id,
            started,
            mode,
            dispatch,
        });
    }

    fn remove_pending(&mut self, id: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|scan| scan.started.task_id != id);
        before != self.pending.len()
    }

    fn root_status(&self, root_id: i64) -> Option<&'static str> {
        if self.running(root_id) {
            Some("scanning")
        } else if self.pending.iter().any(|scan| scan.root_id == root_id) {
            Some("queued")
        } else {
            None
        }
    }
}

pub(super) fn dispatch(state: &AppState) {
    if state.closing.is_cancelled() {
        return;
    }
    let mut scheduler = state.analysis.library_scans.lock();
    // Skip a blocked same-root rerun so it cannot idle another concurrency slot.
    while let Some(index) = scheduler
        .pending
        .iter()
        .position(|scan| !scheduler.running(scan.root_id))
    {
        let Ok(permit) = state
            .analysis
            .library_scan_semaphore
            .clone()
            .try_acquire_owned()
        else {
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
                mode: scan.mode,
            })
            .is_ok()
        {
            scheduler.running.push((id, root_id));
        }
    }
}

/// Called after the task has been marked canceled. A running owner keeps the
/// root reserved until its blocking worker has exited, even if its reply is terminal.
pub(super) fn cancel_scan(state: &AppState, id: u64, root_id: i64) -> Result<(), AppError> {
    let status = {
        let mut scheduler = state.analysis.library_scans.lock();
        scheduler.remove_pending(id);
        scheduler.root_status(root_id).unwrap_or("canceled")
    };
    state
        .app_db
        .update_library_root_scan_status(
            root_id,
            status,
            None,
            None,
            (status == "canceled").then(now_epoch_secs),
        )
        .map_err(AppError::Failed)?;
    dispatch(state);
    Ok(())
}

/// Deleting a waiting root retires its intent. Running workers must first exit.
pub(crate) fn prepare_root_removal(state: &AppState, root_id: i64) -> Result<(), AppError> {
    let pending = {
        let scheduler = state.analysis.library_scans.lock();
        if scheduler.running(root_id) {
            return Err(AppError::Conflict(
                crate::app_database::LIBRARY_ROOT_SCAN_IN_PROGRESS_ERROR.into(),
            ));
        }
        scheduler
            .pending
            .iter()
            .find(|scan| scan.root_id == root_id)
            .map(|scan| scan.started.task_id)
    };
    if let Some(id) = pending {
        let token = state.analysis.scan_task_cancels.lock().get(&id).cloned();
        if let Some(token) = token {
            token.cancel();
        }
        tasks::update(
            state,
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
                let mut scheduler = owned.analysis.library_scans.lock();
                let removed = scheduler.remove_pending(id)
                    || scheduler.running.iter().any(|(task, _)| *task == id);
                scheduler.running.retain(|(task, _)| *task != id);
                (removed, scheduler.root_status(root_id))
            };
            let terminal = match result {
                Ok(()) => Ok(()),
                Err(error) => tasks::update(
                    &owned,
                    id,
                    super::service::status_for_error(&error),
                    None,
                    Some(error.to_string()),
                ),
            };
            let task = tasks::read_task(&owned, id, TaskKind::LibraryScan);
            let root_result = task.and_then(|task| {
                // A pending cancellation already retired ownership synchronously. Its
                // late supervisor must not overwrite a newer scan's completed root.
                if !owned_root {
                    return Ok(());
                }
                let status = status.unwrap_or(match task.status {
                    TaskStatus::Canceled => "canceled",
                    TaskStatus::Success => match &task.result {
                        Some(tasks::TaskResult::Library(progress)) => {
                            progress.scan_status.as_deref().unwrap_or("completed")
                        }
                        _ => "completed",
                    },
                    _ => "error",
                });
                owned
                    .app_db
                    .update_library_root_scan_status(
                        root_id,
                        status,
                        None,
                        None,
                        matches!(status, "canceled" | "error").then(now_epoch_secs),
                    )
                    .map_err(AppError::Failed)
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

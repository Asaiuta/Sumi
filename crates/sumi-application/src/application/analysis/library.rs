use super::library_scheduler::ScanIntent;
use super::{
    AnalysisCancelToken, AnalysisService,
    library_root::{LibraryScanRoot, classify_library_scan_root},
    library_scheduler, library_worker, tasks,
};
use crate::{
    app_database::{LibraryRootScanStatus, LibraryRootSourceKind},
    application::{
        AppError, changes::Domain, jobs::Ticket, playback::now_epoch_secs, state::AppState,
    },
};
use std::sync::Arc;
use tasks::{LibraryScanProgress, StartedTask, TaskKind, TaskOwner, TaskResult, TaskStatus};

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Deserialize,
    serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum LibraryScanMode {
    #[default]
    Incremental,
    Full,
}

#[derive(Clone, serde::Deserialize)]
pub struct LibraryScanRequest {
    pub path: String,
    pub display_name: Option<String>,
    pub source_key: Option<String>,
    #[serde(default)]
    pub mode: LibraryScanMode,
}

impl AnalysisService {
    pub fn scan_library(&self, input: LibraryScanRequest) -> Result<Ticket<StartedTask>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let root = classify_library_scan_root(
                &input.path,
                input.source_key.as_deref(),
                cfg!(windows),
                crate::source_policy::validate_path,
            )
            .map_err(AppError::InvalidInput)?;
            admit_scan(&owned, root, input.display_name, input.mode.into())
        })
    }

    /// Resolve and admit on the same control lane as root deletion. Automatic
    /// rescans cannot resurrect a root removed while its event was debouncing.
    pub fn rescan_library(
        &self,
        root_id: i64,
        mode: LibraryScanMode,
    ) -> Result<Ticket<StartedTask>, AppError> {
        self.rescan_library_intent(root_id, mode.into())
    }

    pub(crate) fn rescan_library_intent(
        &self,
        root_id: i64,
        intent: ScanIntent,
    ) -> Result<Ticket<StartedTask>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let root = owned
                .app_db
                .library_root(root_id)
                .map_err(AppError::Database)?
                .ok_or_else(|| AppError::NotFound("Library root not found".into()))?;
            // Persisted identity is authoritative: reclassifying a stored DAV
            // path could normalize an older spelling into a different root ID.
            let identity = match root.source_kind {
                LibraryRootSourceKind::Local => LibraryScanRoot::Local {
                    path: root.source_path,
                },
                LibraryRootSourceKind::WebDav => LibraryScanRoot::WebDav {
                    path: root.source_path,
                    source_key: root.source_key.ok_or_else(|| {
                        AppError::InvalidInput("WebDAV root has no source".into())
                    })?,
                },
            };
            admit_scan(&owned, identity, Some(root.display_name), intent)
        })
    }
}

fn admit_scan(
    owned: &Arc<AppState>,
    root: LibraryScanRoot,
    display_name: Option<String>,
    intent: ScanIntent,
) -> Result<StartedTask, AppError> {
    if owned.closing.is_cancelled() {
        return Err(AppError::Closing);
    }
    if let Some(key) = root.source_key() {
        let source = owned
            .app_db
            .load_webdav_source_config(key)
            .map_err(AppError::Database)?
            .ok_or_else(|| {
                AppError::InvalidInput(format!("WebDAV source '{key}' was not found"))
            })?;
        if !source.config.is_configured() {
            return Err(AppError::InvalidInput(
                "WebDAV source is not configured".into(),
            ));
        }
    }
    if let Some(started) = owned
        .library_scans
        .coalesce_or_check_capacity(&root, intent.clone())?
    {
        return Ok(started);
    }
    let display_name = display_name.unwrap_or_else(|| {
        std::path::Path::new(root.path())
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(root.path())
            .to_string()
    });
    let existing = owned
        .app_db
        .library_root_by_identity(root.source_kind(), root.source_key(), root.path())
        .map_err(AppError::Database)?;
    let scanning = existing
        .as_ref()
        .is_some_and(|existing| owned.library_scans.running(existing.root_id));
    let root_id = owned
        .app_db
        .upsert_library_root(
            root.source_key(),
            root.path(),
            root.source_kind(),
            &display_name,
            if scanning {
                LibraryRootScanStatus::Scanning
            } else {
                LibraryRootScanStatus::Queued
            },
        )
        .map_err(AppError::Database)?;
    if existing.is_none() {
        owned.library_watch.changed.notify_one();
    }
    let progress = LibraryScanProgress {
        root_id,
        source_kind: root.source_kind().as_db_str().into(),
        source_key: root.source_key().map(str::to_string),
        display_name,
        scanned_files: 0,
        indexed_files: 0,
        removed_files: 0,
        scan_status: None,
        partial_reason: None,
    };
    let token = AnalysisCancelToken::new();
    let started = match owned.analysis_tasks.create(
        TaskKind::LibraryScan,
        root.path().into(),
        true,
        Some(TaskResult::Library(progress)),
        token.clone(),
    ) {
        Ok(started) => started,
        Err(error) => {
            if !scanning {
                owned
                    .app_db
                    .update_library_root_scan_status(
                        root_id,
                        LibraryRootScanStatus::Error,
                        None,
                        None,
                        None,
                    )
                    .map_err(AppError::Database)?;
            }
            return Err(error);
        }
    };
    let (send, receive) = tokio::sync::oneshot::channel();
    let worker_state = owned.clone();
    let worker_root = root.clone();
    let worker_task = started.clone();
    let owner = TaskOwner::new(owned.clone(), started.task_id);
    let admitted = owned.library_scans.supervise(async move {
        let permit = tokio::select! {
            biased;
            _ = worker_state.closing.cancelled() => None,
            received = receive => received.ok(),
        };
        let (permit, intent) = permit.map_or(
            (None, LibraryScanMode::Incremental.into()),
            |dispatch: library_scheduler::Dispatch| (Some(dispatch.permit), dispatch.intent),
        );
        let result = if permit.is_some() {
            let state = worker_state.clone();
            let id = worker_task.task_id;
            // Only dispatched requests allocate a blocking worker. The supervisor
            // always joins it, including during cancellation and runtime shutdown.
            tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                let before_scan = state.library_scans.before_scan();
                #[cfg(test)]
                if let Some(before_scan) = before_scan {
                    before_scan();
                }
                run_scan(&state, id, root_id, &worker_root, token, intent)
            })
            .await
            .unwrap_or_else(|error| {
                Err(AppError::Failed(format!(
                    "Library scan worker failed: {error}"
                )))
            })
        } else {
            Err(AppError::Cancelled)
        };
        let result =
            library_scheduler::finish(&worker_state, worker_task, root_id, result, permit, owner)
                .await;
        if let Err(error) = &result {
            log::error!("Finish library scan: {error}");
        }
        result
    });
    if let Err(error) = admitted {
        if !scanning {
            owned
                .app_db
                .update_library_root_scan_status(
                    root_id,
                    LibraryRootScanStatus::Error,
                    None,
                    None,
                    None,
                )
                .map_err(AppError::Database)?;
        }
        return Err(error);
    }
    owned
        .library_scans
        .enqueue(root, root_id, started.clone(), intent, send);
    library_scheduler::dispatch(owned);
    owned.changes.publish(&[Domain::Catalog]);
    Ok(started)
}

fn run_scan(
    state: &Arc<AppState>,
    id: u64,
    root_id: i64,
    root: &LibraryScanRoot,
    token: AnalysisCancelToken,
    intent: ScanIntent,
) -> Result<(), AppError> {
    token.check()?;
    let owned = state.clone();
    let admission_token = token.clone();
    let started_at = now_epoch_secs();
    tokio::runtime::Handle::current().block_on(async {
        state
            .control
            .submit_wait(move || {
                admission_token.check()?;
                if owned.closing.is_cancelled() {
                    return Err(AppError::Closing);
                }
                owned
                    .app_db
                    .update_library_root_scan_status(
                        root_id,
                        LibraryRootScanStatus::Scanning,
                        None,
                        Some(started_at),
                        None,
                    )
                    .map_err(AppError::Database)?;
                owned
                    .analysis_tasks
                    .update(id, TaskStatus::Scanning, None, None)?;
                owned.changes.publish(&[Domain::Catalog]);
                Ok(())
            })
            .await?
            .result()
            .await
    })?;
    let cue_encoding = state
        .app_db
        .library_root(root_id)
        .map_err(AppError::Database)?
        .and_then(|root| crate::cue_sheet::CueTextEncoding::parse(&root.cue_encoding))
        .unwrap_or_default();
    match root {
        LibraryScanRoot::Local { path } => library_worker::scan_local_library(
            state,
            id,
            root_id,
            path,
            token,
            intent,
            cue_encoding,
        ),
        LibraryScanRoot::WebDav { path, source_key } => library_worker::scan_webdav_library(
            state, id, started_at, root_id, path, source_key, token,
        ),
    }
}

pub(super) fn persist_library_scan_task(
    state: &Arc<AppState>,
    id: u64,
    scanned: u64,
    indexed: u64,
) {
    let update = || -> Result<(), AppError> {
        let task = state.analysis_tasks.read(id, TaskKind::LibraryScan)?;
        if let Some(TaskResult::Library(mut progress)) = task.result {
            progress.scanned_files = scanned;
            progress.indexed_files = indexed;
            state.analysis_tasks.update(
                id,
                TaskStatus::Scanning,
                Some(TaskResult::Library(progress)),
                None,
            )?;
        }
        Ok(())
    };
    if let Err(error) = update() {
        log::warn!("Persist library scan progress: {error}");
    }
}

pub(super) fn finalize_scan(
    state: &Arc<AppState>,
    root_id: i64,
    id: u64,
    token: &AnalysisCancelToken,
    partial_reason: Option<String>,
    scanned_files: u64,
) -> Result<crate::app_database::LibraryScanFinalizeRecord, AppError> {
    let owned = state.clone();
    let token = token.clone();
    tokio::runtime::Handle::current().block_on(async {
        state
            .control
            .submit_wait(move || {
                let _commit = token.commit()?;
                if owned.closing.is_cancelled() {
                    return Err(AppError::Closing);
                }
                let mut task = owned.analysis_tasks.read(id, TaskKind::LibraryScan)?;
                let finalize = if partial_reason.is_some() {
                    owned
                        .app_db
                        .finalize_partial_library_root_scan(root_id, id, now_epoch_secs())
                } else {
                    owned
                        .app_db
                        .finalize_library_root_scan(root_id, id, now_epoch_secs())
                }
                .map_err(AppError::Database)?;
                crate::application::playback::queue_order::reconcile_runtime_after_library_cleanup(
                    &owned,
                    &finalize.cleanup,
                );
                if let Some(TaskResult::Library(progress)) = &mut task.result {
                    progress.scanned_files = scanned_files;
                    progress.indexed_files = finalize.track_count;
                    progress.removed_files = finalize.cleanup.removed_media_count;
                    progress.scan_status = Some(
                        if partial_reason.is_some() {
                            LibraryRootScanStatus::Partial
                        } else {
                            LibraryRootScanStatus::Completed
                        }
                        .as_db_str()
                        .into(),
                    );
                    progress.partial_reason = partial_reason;
                }
                owned
                    .analysis_tasks
                    .update(id, TaskStatus::Success, task.result, None)?;
                owned.changes.publish(&[
                    Domain::Catalog,
                    Domain::Playlists,
                    Domain::Queue,
                    Domain::History,
                    Domain::Listening,
                    Domain::Likes,
                ]);
                Ok(finalize)
            })
            .await?
            .result()
            .await
    })
}

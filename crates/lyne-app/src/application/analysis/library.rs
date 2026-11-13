use super::{
    library_root::{classify_library_scan_root, LibraryScanRoot},
    library_worker, tasks, AnalysisCancelToken, AnalysisService,
};
use crate::application::{
    changes::Domain, jobs::Ticket, playback::now_epoch_secs, state::AppState, AppError,
};
use std::sync::Arc;
use tasks::{LibraryScanProgress, StartedTask, TaskKind, TaskOwner, TaskResult, TaskStatus};

#[derive(Clone, serde::Deserialize)]
pub struct LibraryScanRequest {
    pub path: String,
    pub display_name: Option<String>,
    pub source_key: Option<String>,
}

impl AnalysisService {
    pub fn scan_library(&self, input: LibraryScanRequest) -> Result<Ticket<StartedTask>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            if owned.closing.is_cancelled() {
                return Err(AppError::Closing);
            }
            let permit = owned
                .analysis
                .library_scan_semaphore
                .clone()
                .try_acquire_owned()
                .map_err(|_| AppError::Busy)?;
            let root = classify_library_scan_root(
                &input.path,
                input.source_key.as_deref(),
                cfg!(windows),
                crate::source_policy::validate_path,
            )
            .map_err(AppError::InvalidInput)?;
            if let Some(key) = root.source_key() {
                let source = owned
                    .app_db
                    .load_webdav_source_config(key)
                    .map_err(AppError::Failed)?
                    .ok_or_else(|| {
                        AppError::InvalidInput(format!("WebDAV source '{key}' was not found"))
                    })?;
                if !source.config.is_configured() {
                    return Err(AppError::InvalidInput(
                        "WebDAV source is not configured".into(),
                    ));
                }
            }
            // A canceled task still owns its root until its worker actually exits.
            let active = owned
                .analysis
                .scan_task_cancels
                .lock()
                .keys()
                .copied()
                .collect::<Vec<_>>();
            if owned.analysis.scan_tasks.lock().values().any(|task| {
                task.task_type == TaskKind::LibraryScan
                    && active.contains(&task.task_id)
                    && task.source_path == root.path()
            }) {
                return Err(AppError::Conflict(
                    "Library root already has an active scan".into(),
                ));
            }
            let display_name = input.display_name.unwrap_or_else(|| {
                std::path::Path::new(root.path())
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or(root.path())
                    .to_string()
            });
            let root_id = owned
                .app_db
                .upsert_library_root(
                    root.source_key(),
                    root.path(),
                    root.source_kind(),
                    &display_name,
                    "scanning",
                )
                .map_err(AppError::Failed)?;
            let started_at = now_epoch_secs();
            owned
                .app_db
                .update_library_root_scan_status(root_id, "scanning", None, Some(started_at), None)
                .map_err(AppError::Failed)?;
            let progress = LibraryScanProgress {
                root_id,
                source_kind: root.source_kind().into(),
                source_key: root.source_key().map(str::to_string),
                display_name,
                scanned_files: 0,
                indexed_files: 0,
                removed_files: 0,
                scan_status: None,
                partial_reason: None,
            };
            let token = AnalysisCancelToken::new();
            let started = match tasks::create_task(
                &owned,
                TaskKind::LibraryScan,
                root.path().into(),
                true,
                Some(TaskResult::Library(progress)),
                token.clone(),
            ) {
                Ok(started) => started,
                Err(error) => {
                    let _ = owned.app_db.update_library_root_scan_status(
                        root_id,
                        "error",
                        None,
                        None,
                        Some(now_epoch_secs()),
                    );
                    return Err(error);
                }
            };
            let id = started.task_id;
            let worker_state = owned.clone();
            let owner = TaskOwner::new(owned.clone(), id);
            let admitted = owned.analysis.scan_jobs.spawn_blocking(move |closing| {
                let _owner = owner;
                let _permit = permit;
                let result = closing.check().and_then(|_| {
                    token.check().map_err(|_| AppError::Cancelled)?;
                    tasks::update(&worker_state, id, TaskStatus::Scanning, None, None)?;
                    match &root {
                        LibraryScanRoot::Local { path } => library_worker::scan_local_library(
                            &worker_state,
                            id,
                            started_at,
                            root_id,
                            path,
                            token,
                        ),
                        LibraryScanRoot::WebDav { path, source_key } => {
                            library_worker::scan_webdav_library(
                                &worker_state,
                                id,
                                started_at,
                                root_id,
                                path,
                                source_key,
                                token,
                            )
                        }
                    }
                    .map_err(super::service::analysis_error)
                });
                if let Err(error) = result {
                    let terminal_state = worker_state.clone();
                    tokio::runtime::Handle::current().block_on(async {
                        worker_state
                            .control
                            .submit_wait(move || {
                                let status = super::service::status_for_error(&error);
                                terminal_state
                                    .app_db
                                    .update_library_root_scan_status(
                                        root_id,
                                        if status == TaskStatus::Canceled {
                                            "canceled"
                                        } else {
                                            "error"
                                        },
                                        None,
                                        None,
                                        Some(now_epoch_secs()),
                                    )
                                    .map_err(AppError::Failed)?;
                                tasks::update(
                                    &terminal_state,
                                    id,
                                    status,
                                    None,
                                    Some(error.to_string()),
                                )?;
                                terminal_state.changes.publish(&[Domain::Catalog]);
                                Ok(())
                            })
                            .await?
                            .result()
                            .await
                    })?;
                }
                library_worker::clear_library_scan_seen_set(&worker_state, id);
                Ok(())
            });
            if let Err(error) = admitted {
                owned
                    .app_db
                    .update_library_root_scan_status(
                        root_id,
                        "error",
                        None,
                        None,
                        Some(now_epoch_secs()),
                    )
                    .map_err(AppError::Failed)?;
                return Err(error);
            }
            owned.changes.publish(&[Domain::Catalog]);
            Ok(started)
        })
    }
}

pub(crate) fn library_root_has_active_scan(
    state: &AppState,
    root_id: i64,
) -> Result<bool, AppError> {
    let active = state
        .analysis
        .scan_task_cancels
        .lock()
        .keys()
        .copied()
        .collect::<Vec<_>>();
    for id in active {
        let task = tasks::read_task(state, id, TaskKind::LibraryScan);
        match task {
            Ok(task) if matches!(&task.result, Some(TaskResult::Library(progress)) if progress.root_id == root_id) => {
                return Ok(true)
            }
            Ok(_) | Err(AppError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

pub(super) fn persist_library_scan_task(
    state: &Arc<AppState>,
    id: u64,
    scanned: u64,
    indexed: u64,
) {
    let update = || -> Result<(), AppError> {
        let task = tasks::read_task(state, id, TaskKind::LibraryScan)?;
        if let Some(TaskResult::Library(mut progress)) = task.result {
            progress.scanned_files = scanned;
            progress.indexed_files = indexed;
            tasks::update(
                state,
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
) -> Result<crate::app_database::LibraryScanFinalizeRecord, String> {
    let owned = state.clone();
    let token = token.clone();
    tokio::runtime::Handle::current().block_on(async {
        state.control.submit_wait(move || {
            token.check().map_err(|_| AppError::Cancelled)?;
            if owned.closing.is_cancelled() { return Err(AppError::Closing); }
            let mut task = tasks::read_task(&owned, id, TaskKind::LibraryScan)?;
            let finalize = if partial_reason.is_some() {
                owned.app_db.finalize_partial_library_root_scan(root_id, id, now_epoch_secs())
            } else { owned.app_db.finalize_library_root_scan(root_id, id, now_epoch_secs()) }.map_err(AppError::Failed)?;
            crate::application::playback::queue_state::reconcile_runtime_after_library_cleanup(&owned, &finalize.cleanup);
            if let Some(TaskResult::Library(progress)) = &mut task.result {
                progress.scanned_files = scanned_files;
                progress.indexed_files = finalize.track_count;
                progress.removed_files = finalize.cleanup.removed_media_count;
                progress.scan_status = Some(if partial_reason.is_some() { "partial" } else { "completed" }.into());
                progress.partial_reason = partial_reason;
            }
            tasks::update(&owned, id, TaskStatus::Success, task.result, None)?;
            owned.changes.publish(&[Domain::Catalog, Domain::Playlists, Domain::Queue, Domain::History, Domain::Listening, Domain::Likes]);
            Ok(finalize)
        }).await?.result().await
    }).map_err(|e: AppError| e.to_string())
}

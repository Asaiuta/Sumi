//! Typed task state. JSON exists only at the SQLite/HTTP serialization boundary.
use super::{AnalysisCancelToken, AnalysisService};
use crate::app_database::StoredAnalysisTask;
use crate::application::{
    changes::Domain, jobs::Ticket, playback::now_epoch_secs, state::AppState, AppError,
};
use serde::{Deserialize, Serialize};
use std::sync::{atomic::Ordering, Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    ScanLoudness,
    LibraryScan,
}

impl TaskKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ScanLoudness => "scan_loudness",
            Self::LibraryScan => "library_scan",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Running,
    Scanning,
    Success,
    Error,
    Canceled,
    Timeout,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Success | Self::Error | Self::Canceled | Self::Timeout
        )
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Scanning => "scanning",
            Self::Success => "success",
            Self::Error => "error",
            Self::Canceled => "canceled",
            Self::Timeout => "timeout",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoudnessResult {
    pub track_id: String,
    pub file_path: String,
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    pub loudness_range: Option<f64>,
    pub track_gain_db: f64,
}

impl From<&crate::loudness_db::TrackLoudness> for LoudnessResult {
    fn from(track: &crate::loudness_db::TrackLoudness) -> Self {
        Self {
            track_id: track.source.cache_id().to_string(),
            file_path: track.source.display_label().to_string(),
            integrated_lufs: track.integrated_lufs,
            true_peak_dbtp: track.true_peak_dbtp,
            loudness_range: track.loudness_range,
            track_gain_db: track.track_gain_db,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibraryScanProgress {
    pub root_id: i64,
    #[serde(default)]
    pub source_kind: String,
    pub source_key: Option<String>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub scanned_files: u64,
    #[serde(default)]
    pub indexed_files: u64,
    #[serde(default)]
    pub removed_files: u64,
    pub scan_status: Option<String>,
    pub partial_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum TaskResult {
    Loudness(LoudnessResult),
    Library(LibraryScanProgress),
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskRecord {
    pub task_id: u64,
    pub task_type: TaskKind,
    pub source_path: String,
    pub store_result: bool,
    pub status: TaskStatus,
    pub created_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<TaskResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl TryFrom<StoredAnalysisTask> for TaskRecord {
    type Error = AppError;
    fn try_from(task: StoredAnalysisTask) -> Result<Self, AppError> {
        let task_type = match task.task_type.as_str() {
            "scan_loudness" => TaskKind::ScanLoudness,
            "library_scan" => TaskKind::LibraryScan,
            other => {
                return Err(AppError::Failed(format!(
                    "Unknown analysis task kind: {other}"
                )))
            }
        };
        let status = serde_json::from_value(serde_json::Value::String(task.status))
            .map_err(|e| AppError::Failed(format!("Invalid stored task status: {e}")))?;
        let result = task
            .result
            .map(|value| match task_type {
                TaskKind::ScanLoudness => serde_json::from_value(value).map(TaskResult::Loudness),
                TaskKind::LibraryScan => serde_json::from_value(value).map(TaskResult::Library),
            })
            .transpose()
            .map_err(|e| AppError::Failed(format!("Invalid stored task result: {e}")))?;
        Ok(Self {
            task_id: task.task_id,
            task_type,
            source_path: task.source_path,
            store_result: task.store_result,
            status,
            created_at_epoch_secs: task.created_at_epoch_secs,
            updated_at_epoch_secs: task.updated_at_epoch_secs,
            result,
            error: task.error,
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct StartedTask {
    pub task_id: u64,
    pub path: String,
    pub root_id: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelResult {
    Canceled,
    AlreadyFinished,
}

impl AnalysisService {
    pub fn task(&self, id: u64, kind: TaskKind) -> Result<Ticket<TaskRecord>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            read_task(&state, id, kind)
        })
    }

    pub fn tasks(
        &self,
        kind: Option<TaskKind>,
        limit: usize,
    ) -> Result<Ticket<Vec<TaskRecord>>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            let stored = state
                .app_db
                .recent_analysis_tasks_by_type(kind.map(TaskKind::as_str), limit.clamp(1, 500))
                .map_err(AppError::Failed)?;
            let current = state.analysis.scan_tasks.lock();
            stored
                .into_iter()
                .map(|task| match current.get(&task.task_id) {
                    Some(task) => Ok(task.clone()),
                    None => TaskRecord::try_from(task),
                })
                .collect()
        })
    }

    pub fn cancel(&self, id: u64, kind: TaskKind) -> Result<Ticket<CancelResult>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut records = owned.analysis.scan_tasks.lock();
            let mut task = match records.get(&id) {
                Some(task) if task.task_type == kind => task.clone(),
                _ => {
                    return match read_stored_task(&owned, id, kind) {
                        Ok(task) if task.status.is_terminal() => Ok(CancelResult::AlreadyFinished),
                        Ok(_) => Err(AppError::Conflict("Task has no running owner".into())),
                        Err(error) => Err(error),
                    }
                }
            };
            if task.status.is_terminal() {
                return Ok(CancelResult::AlreadyFinished);
            }
            if let Some(token) = owned.analysis.scan_task_cancels.lock().get(&id) {
                token.cancel();
            }
            task.status = TaskStatus::Canceled;
            task.error = Some("Canceled by client".into());
            task.updated_at_epoch_secs = now_epoch_secs();
            persist(&owned, &task)?;
            if let Some(TaskResult::Library(progress)) = &task.result {
                owned
                    .app_db
                    .update_library_root_scan_status(
                        progress.root_id,
                        "canceled",
                        None,
                        None,
                        Some(task.updated_at_epoch_secs),
                    )
                    .map_err(AppError::Failed)?;
            }
            records.insert(id, task);
            owned.changes.publish(&[Domain::Analysis, Domain::Catalog]);
            Ok(CancelResult::Canceled)
        })
    }
}

pub(crate) fn read_task(state: &AppState, id: u64, kind: TaskKind) -> Result<TaskRecord, AppError> {
    if let Some(task) = state.analysis.scan_tasks.lock().get(&id) {
        return if task.task_type == kind {
            Ok(task.clone())
        } else {
            Err(AppError::NotFound("Scan task not found".into()))
        };
    }
    read_stored_task(state, id, kind)
}

fn read_stored_task(state: &AppState, id: u64, kind: TaskKind) -> Result<TaskRecord, AppError> {
    state
        .app_db
        .get_analysis_task(id)
        .map_err(AppError::Failed)?
        .filter(|task| task.task_type == kind.as_str())
        .ok_or_else(|| AppError::NotFound("Scan task not found".into()))?
        .try_into()
}

pub(crate) fn create_task(
    state: &AppState,
    kind: TaskKind,
    path: String,
    store: bool,
    result: Option<TaskResult>,
    token: AnalysisCancelToken,
) -> Result<StartedTask, AppError> {
    cleanup(state);
    let task_id = state
        .analysis
        .scan_task_counter
        .fetch_add(1, Ordering::Relaxed)
        + 1;
    let now = now_epoch_secs();
    let root_id = match &result {
        Some(TaskResult::Library(progress)) => Some(progress.root_id),
        _ => None,
    };
    let task = TaskRecord {
        task_id,
        task_type: kind,
        source_path: path.clone(),
        store_result: store,
        status: TaskStatus::Queued,
        created_at_epoch_secs: now,
        updated_at_epoch_secs: now,
        result,
        error: None,
    };
    persist(state, &task)?;
    state.analysis.scan_tasks.lock().insert(task_id, task);
    state
        .analysis
        .scan_task_cancels
        .lock()
        .insert(task_id, token);
    state.changes.publish(&[Domain::Analysis]);
    Ok(StartedTask {
        task_id,
        path,
        root_id,
    })
}

pub(crate) fn update(
    state: &AppState,
    id: u64,
    status: TaskStatus,
    result: Option<TaskResult>,
    error: Option<String>,
) -> Result<(), AppError> {
    let mut tasks = state.analysis.scan_tasks.lock();
    let task = tasks
        .get_mut(&id)
        .ok_or_else(|| AppError::NotFound("Scan task not found".into()))?;
    if task.status.is_terminal() {
        return Ok(());
    }
    let mut next = task.clone();
    next.status = status;
    next.updated_at_epoch_secs = now_epoch_secs();
    if result.is_some() {
        next.result = result;
    }
    next.error = error;
    let persisted = persist(state, &next);
    if let Err(error) = &persisted {
        if !next.status.is_terminal() {
            return Err(error.clone());
        }
        // Disk failure must not strand an accepted task in Running in memory.
        next.error = Some(format!(
            "{}; task persistence failed: {error}",
            next.error.as_deref().unwrap_or("Task finished")
        ));
    }
    *task = next;
    state.changes.publish(&[Domain::Analysis]);
    persisted
}

pub(crate) fn persist(state: &AppState, task: &TaskRecord) -> Result<(), AppError> {
    let result = task
        .result
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| AppError::Failed(format!("Encode analysis task: {e}")))?;
    state
        .app_db
        .upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
            task_id: task.task_id,
            task_type: task.task_type.as_str(),
            source_path: &task.source_path,
            status: task.status.as_str(),
            store_result: task.store_result,
            created_at_epoch_secs: task.created_at_epoch_secs,
            updated_at_epoch_secs: task.updated_at_epoch_secs,
            result: result.as_ref(),
            error: task.error.as_deref(),
        })
        .map_err(AppError::Failed)
}

pub(crate) fn cleanup(state: &AppState) {
    let mut tasks = state.analysis.scan_tasks.lock();
    // Cancellation is a requested state. The token remains owned until the
    // actual worker exits, even if its reply has already become terminal.
    let active = state.analysis.scan_task_cancels.lock();
    let now = now_epoch_secs();
    tasks.retain(|id, task| {
        active.contains_key(id)
            || !task.status.is_terminal()
            || now.saturating_sub(task.updated_at_epoch_secs) <= state.analysis.scan_task_ttl_secs
    });
    let mut finished = tasks
        .iter()
        .filter(|(id, task)| task.status.is_terminal() && !active.contains_key(id))
        .map(|(id, task)| (*id, task.updated_at_epoch_secs))
        .collect::<Vec<_>>();
    finished.sort_unstable_by_key(|(id, time)| (*time, *id));
    let excess = tasks
        .len()
        .saturating_sub(state.analysis.scan_task_max_entries);
    for (id, _) in finished.into_iter().take(excess) {
        tasks.remove(&id);
    }
}

pub(crate) struct TaskOwner {
    state: Arc<AppState>,
    id: u64,
}
impl TaskOwner {
    pub(crate) fn new(state: Arc<AppState>, id: u64) -> Self {
        Self { state, id }
    }
}
impl Drop for TaskOwner {
    fn drop(&mut self) {
        // Also resolve unexpected unwinds; never leave an accepted task running.
        if let Err(error) = update(
            &self.state,
            self.id,
            TaskStatus::Error,
            None,
            Some("Analysis worker exited before completion".into()),
        ) {
            log::error!("{error}");
        }
        self.state
            .analysis
            .scan_task_cancels
            .lock()
            .remove(&self.id);
        cleanup(&self.state);
    }
}

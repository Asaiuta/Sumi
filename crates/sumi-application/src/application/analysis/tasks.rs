//! Typed task state. JSON exists only at the SQLite/HTTP serialization boundary.
use super::{AnalysisCancelToken, AnalysisService};
use crate::app_database::{AppDatabase, StoredAnalysisTask};
use crate::application::{
    AppError,
    changes::{Changes, Domain},
    jobs::Ticket,
    playback::now_epoch_secs,
    state::AppState,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    ScanLoudness,
    LibraryScan,
}

impl TaskKind {
    pub(crate) fn as_storage_str(self) -> &'static str {
        match self {
            Self::ScanLoudness => "scan_loudness",
            Self::LibraryScan => "library_scan",
        }
    }

    fn from_storage_str(value: &str) -> Option<Self> {
        match value {
            "scan_loudness" => Some(Self::ScanLoudness),
            "library_scan" => Some(Self::LibraryScan),
            _ => None,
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
    fn as_storage_str(self) -> &'static str {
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

    fn from_storage_str(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "scanning" => Some(Self::Scanning),
            "success" => Some(Self::Success),
            "error" => Some(Self::Error),
            "canceled" => Some(Self::Canceled),
            "timeout" => Some(Self::Timeout),
            _ => None,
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
        let task_type = TaskKind::from_storage_str(&task.task_type).ok_or_else(|| {
            AppError::Failed(format!("Unknown analysis task kind: {}", task.task_type))
        })?;
        let status = TaskStatus::from_storage_str(&task.status).ok_or_else(|| {
            AppError::Failed(format!("Invalid stored task status: {}", task.status))
        })?;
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

pub(crate) struct TaskRegistry {
    db: Arc<AppDatabase>,
    changes: Arc<Changes>,
    entries: Mutex<TaskEntries>,
    max_entries: usize,
    ttl_secs: u64,
}

struct TaskEntries {
    records: HashMap<u64, TaskRecord>,
    cancels: HashMap<u64, AnalysisCancelToken>,
    last_id: u64,
}

pub(crate) struct TaskRegistryStats {
    pub records: usize,
    #[cfg(test)]
    pub active: usize,
    pub max_entries: usize,
    pub ttl_secs: u64,
}

enum TaskCancellation {
    Canceled { root_id: Option<i64> },
    AlreadyFinished,
}

impl TaskRegistry {
    /// Construct under the application directory lease, before admitting work.
    pub(crate) fn new(
        db: Arc<AppDatabase>,
        changes: Arc<Changes>,
        max_entries: usize,
        ttl_secs: u64,
    ) -> Result<Self, AppError> {
        let last_id = db.recover_analysis_tasks().map_err(AppError::Database)?;
        let mut records = HashMap::new();
        match db.recent_analysis_tasks(max_entries) {
            Ok(stored) => {
                for task in stored {
                    match TaskRecord::try_from(task) {
                        Ok(task) => {
                            records.insert(task.task_id, task);
                        }
                        Err(error) => log::warn!("Cannot restore analysis task: {error}"),
                    }
                }
                if !records.is_empty() {
                    log::info!(
                        "Recovered {} persisted analysis task records",
                        records.len()
                    );
                }
            }
            Err(error) => log::warn!("Failed to restore persisted analysis tasks: {error}"),
        }
        let registry = Self {
            db,
            changes,
            entries: Mutex::new(TaskEntries {
                records,
                cancels: HashMap::new(),
                last_id,
            }),
            max_entries,
            ttl_secs,
        };
        registry.cleanup();
        Ok(registry)
    }

    pub(crate) fn read(&self, id: u64, kind: TaskKind) -> Result<TaskRecord, AppError> {
        if let Some(task) = self.entries.lock().records.get(&id) {
            return if task.task_type == kind {
                Ok(task.clone())
            } else {
                Err(AppError::NotFound("Scan task not found".into()))
            };
        }
        self.read_stored(id, kind)
    }

    fn recent(&self, kind: Option<TaskKind>, limit: usize) -> Result<Vec<TaskRecord>, AppError> {
        let stored = self
            .db
            .recent_analysis_tasks_by_type(kind.map(TaskKind::as_storage_str), limit.clamp(1, 500))
            .map_err(AppError::Database)?;
        let entries = self.entries.lock();
        stored
            .into_iter()
            .map(|task| match entries.records.get(&task.task_id) {
                Some(task) => Ok(task.clone()),
                None => TaskRecord::try_from(task),
            })
            .collect()
    }

    fn read_stored(&self, id: u64, kind: TaskKind) -> Result<TaskRecord, AppError> {
        self.db
            .get_analysis_task(id)
            .map_err(AppError::Database)?
            .filter(|task| task.task_type == kind.as_storage_str())
            .ok_or_else(|| AppError::NotFound("Scan task not found".into()))?
            .try_into()
    }

    pub(crate) fn create(
        &self,
        kind: TaskKind,
        path: String,
        store: bool,
        result: Option<TaskResult>,
        token: AnalysisCancelToken,
    ) -> Result<StartedTask, AppError> {
        let mut entries = self.entries.lock();
        self.prune(&mut entries);
        let task_id = entries.last_id + 1;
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
        self.persist(&task)?;
        entries.last_id = task_id;
        entries.records.insert(task_id, task);
        entries.cancels.insert(task_id, token);
        drop(entries);
        self.changes.publish(&[Domain::Analysis]);
        Ok(StartedTask {
            task_id,
            path,
            root_id,
        })
    }

    pub(crate) fn update(
        &self,
        id: u64,
        status: TaskStatus,
        result: Option<TaskResult>,
        error: Option<String>,
    ) -> Result<(), AppError> {
        let mut entries = self.entries.lock();
        let task = entries
            .records
            .get_mut(&id)
            .ok_or_else(|| AppError::NotFound("Scan task not found".into()))?;
        if task.status.is_terminal() {
            return Ok(());
        }
        let persisted = self.update_record(task, status, result, error);
        drop(entries);
        if persisted.is_ok() || status.is_terminal() {
            self.changes.publish(&[Domain::Analysis]);
        }
        persisted
    }

    fn cancel(&self, id: u64, kind: TaskKind) -> Result<TaskCancellation, AppError> {
        let mut entries = self.entries.lock();
        let token = entries.cancels.get(&id).cloned();
        let Some(task) = entries.records.get_mut(&id) else {
            drop(entries);
            return match self.read_stored(id, kind) {
                Ok(task) if task.status.is_terminal() => Ok(TaskCancellation::AlreadyFinished),
                Ok(_) => Err(AppError::Conflict("Task has no running owner".into())),
                Err(error) => Err(error),
            };
        };
        if task.task_type != kind {
            return Err(AppError::NotFound("Scan task not found".into()));
        }
        if task.status.is_terminal() {
            return Ok(TaskCancellation::AlreadyFinished);
        }
        let root_id = match &task.result {
            Some(TaskResult::Library(progress)) => Some(progress.root_id),
            _ => None,
        };
        // Reserve the terminal outcome before a worker can publish late progress.
        let persisted = self.update_record(
            task,
            TaskStatus::Canceled,
            None,
            Some("Canceled by client".into()),
        );
        drop(entries);
        // Workers may publish progress while holding the commit fence. Never
        // wait for that fence while holding the registry lock.
        if let Some(token) = token {
            token.cancel();
        }
        self.changes.publish(&[Domain::Analysis]);
        persisted?;
        Ok(TaskCancellation::Canceled { root_id })
    }

    fn update_record(
        &self,
        task: &mut TaskRecord,
        status: TaskStatus,
        result: Option<TaskResult>,
        error: Option<String>,
    ) -> Result<(), AppError> {
        let mut next = task.clone();
        next.status = status;
        next.updated_at_epoch_secs = now_epoch_secs();
        if result.is_some() {
            next.result = result;
        }
        next.error = error;
        let persisted = self.persist(&next);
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
        persisted
    }

    fn persist(&self, task: &TaskRecord) -> Result<(), AppError> {
        let result = task
            .result
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| AppError::Failed(format!("Encode analysis task: {error}")))?;
        self.db
            .upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
                task_id: task.task_id,
                task_type: task.task_type.as_storage_str(),
                source_path: &task.source_path,
                status: task.status.as_storage_str(),
                store_result: task.store_result,
                created_at_epoch_secs: task.created_at_epoch_secs,
                updated_at_epoch_secs: task.updated_at_epoch_secs,
                result: result.as_ref(),
                error: task.error.as_deref(),
            })
            .map_err(AppError::Database)
    }

    pub(crate) fn token(&self, id: u64) -> Option<AnalysisCancelToken> {
        self.entries.lock().cancels.get(&id).cloned()
    }

    pub(crate) fn cancel_all(&self) {
        let tokens = self
            .entries
            .lock()
            .cancels
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for token in tokens {
            token.cancel();
        }
    }

    pub(crate) fn release_owner(&self, id: u64) {
        let mut entries = self.entries.lock();
        entries.cancels.remove(&id);
        self.prune(&mut entries);
    }

    pub(crate) fn cleanup(&self) {
        self.prune(&mut self.entries.lock());
    }

    fn prune(&self, entries: &mut TaskEntries) {
        let now = now_epoch_secs();
        // A terminal reply does not mean the worker has exited. Keep its record
        // and cancellation handle until TaskOwner releases that worker.
        entries.records.retain(|id, task| {
            entries.cancels.contains_key(id)
                || !task.status.is_terminal()
                || now.saturating_sub(task.updated_at_epoch_secs) <= self.ttl_secs
        });
        let mut finished = entries
            .records
            .iter()
            .filter(|(id, task)| task.status.is_terminal() && !entries.cancels.contains_key(id))
            .map(|(id, task)| (*id, task.updated_at_epoch_secs))
            .collect::<Vec<_>>();
        finished.sort_unstable_by_key(|(id, time)| (*time, *id));
        let excess = entries.records.len().saturating_sub(self.max_entries);
        for (id, _) in finished.into_iter().take(excess) {
            entries.records.remove(&id);
        }
    }

    pub(crate) fn stats(&self) -> TaskRegistryStats {
        let entries = self.entries.lock();
        TaskRegistryStats {
            records: entries.records.len(),
            #[cfg(test)]
            active: entries.cancels.len(),
            max_entries: self.max_entries,
            ttl_secs: self.ttl_secs,
        }
    }
}

impl AnalysisService {
    pub fn task(&self, id: u64, kind: TaskKind) -> Result<Ticket<TaskRecord>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            state.analysis_tasks.read(id, kind)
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
            state.analysis_tasks.recent(kind, limit)
        })
    }

    pub fn cancel(&self, id: u64, kind: TaskKind) -> Result<Ticket<CancelResult>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state
            .control
            .submit(move || match owned.analysis_tasks.cancel(id, kind)? {
                TaskCancellation::AlreadyFinished => Ok(CancelResult::AlreadyFinished),
                TaskCancellation::Canceled { root_id } => {
                    if let Some(root_id) = root_id {
                        super::library_scheduler::cancel_scan(&owned, id, root_id)?;
                        owned.changes.publish(&[Domain::Catalog]);
                    }
                    Ok(CancelResult::Canceled)
                }
            })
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
        if let Err(error) = self.state.analysis_tasks.update(
            self.id,
            TaskStatus::Error,
            None,
            Some("Analysis worker exited before completion".into()),
        ) {
            log::error!("{error}");
        }
        self.state.analysis_tasks.release_owner(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::{TaskKind, TaskStatus};

    #[test]
    fn task_kind_storage_codec_round_trips_without_changing_serde_names() {
        for (kind, stored) in [
            (TaskKind::ScanLoudness, "scan_loudness"),
            (TaskKind::LibraryScan, "library_scan"),
        ] {
            assert_eq!(kind.as_storage_str(), stored);
            assert_eq!(TaskKind::from_storage_str(stored), Some(kind));
            assert_eq!(
                serde_json::to_string(&kind).unwrap(),
                format!("\"{stored}\"")
            );
        }
    }

    #[test]
    fn task_status_storage_codec_round_trips_without_changing_serde_names() {
        for (status, stored) in [
            (TaskStatus::Queued, "queued"),
            (TaskStatus::Running, "running"),
            (TaskStatus::Scanning, "scanning"),
            (TaskStatus::Success, "success"),
            (TaskStatus::Error, "error"),
            (TaskStatus::Canceled, "canceled"),
            (TaskStatus::Timeout, "timeout"),
        ] {
            assert_eq!(status.as_storage_str(), stored);
            assert_eq!(TaskStatus::from_storage_str(stored), Some(status));
            assert_eq!(
                serde_json::to_string(&status).unwrap(),
                format!("\"{stored}\"")
            );
        }
    }
}

use super::DownloadSettings;
use crate::stream_quality::{NcmQuality, QualityPreference, StreamQuality};
use crate::track_metadata::ProviderTrackMetadata;
use crate::TrackId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MAX_BATCH: usize = 200;
pub const MAX_PENDING: usize = 1000;
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum DownloadStorageError {
    #[error(transparent)]
    Database(#[from] crate::app_database::DbError),
    #[error("下载队列已满")]
    QueueFull,
    #[error("下载历史已满，请删除不再需要的失败任务")]
    HistoryFull,
}

impl From<DownloadStorageError> for crate::application::AppError {
    fn from(error: DownloadStorageError) -> Self {
        match error {
            DownloadStorageError::Database(error) => Self::Database(error),
            DownloadStorageError::QueueFull | DownloadStorageError::HistoryFull => {
                Self::Conflict(error.to_string())
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadTrack {
    pub track_id: TrackId,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub duration_secs: Option<f64>,
    #[serde(default)]
    pub download_max_level: Option<NcmQuality>,
    #[serde(default)]
    pub provider_metadata: ProviderTrackMetadata,
}

impl DownloadTrack {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.provider_metadata.matches_track(self.track_id) {
            return Err("Download provider metadata does not match the track identity".into());
        }
        if [&self.title, &self.artist, &self.album]
            .iter()
            .any(|v| v.len() > 4096 || v.contains('\0'))
            || self.cover_url.as_ref().is_some_and(|v| v.len() > 8192)
            || self.duration_secs.is_some_and(|v| !v.is_finite() || v < 0.)
        {
            return Err("Invalid download track metadata".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Status {
    Queued,
    Downloading,
    Paused,
    Done,
    Failed { message: String },
    Cancelled,
}
impl Status {
    pub(crate) fn text(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Done => "done",
            Self::Failed { .. } => "failed",
            Self::Cancelled => "cancelled",
        }
    }
    pub fn active(&self) -> bool {
        matches!(self, Self::Queued | Self::Downloading | Self::Paused)
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { message } => Some(message),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadJob {
    pub id: i64,
    pub track: DownloadTrack,
    pub quality: QualityPreference,
    pub actual_quality: Option<StreamQuality>,
    pub status: Status,
    pub user_id: Option<i64>,
    pub received: u64,
    pub total: Option<u64>,
    pub file_path: Option<PathBuf>,
    pub warning: Option<String>,
    pub(crate) generation: u64,
    pub(crate) settings: DownloadSettings,
    pub(crate) validator: Option<String>,
    /// Only files created or replaced by this job may be removed with it.
    pub(crate) owned_files: Vec<super::files::OwnedFile>,
    pub(crate) root_id: Option<i64>,
    #[serde(default)]
    pub(crate) publication: Option<super::files::Publication>,
}

/// A running worker can only retain its partial file or discard it on cancellation.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum StopIntent {
    #[default]
    Shutdown,
    Pause,
    Cancel,
}

impl StopIntent {
    pub(crate) fn from_action(action: Action) -> Result<Self, crate::application::AppError> {
        match action {
            Action::Pause => Ok(Self::Pause),
            Action::Cancel => Ok(Self::Cancel),
            _ => Err(crate::application::AppError::Conflict(
                "任务正在下载".into(),
            )),
        }
    }
}

pub(crate) enum IdleAction {
    Pause,
    Cancel,
    Restart,
    Remove,
}

impl DownloadJob {
    pub(crate) fn queued(
        track: DownloadTrack,
        settings: DownloadSettings,
        user: Option<i64>,
    ) -> Self {
        Self {
            id: 0,
            user_id: track.track_id.ncm().and(user),
            track,
            quality: settings.quality,
            actual_quality: None,
            status: Status::Queued,
            received: 0,
            total: None,
            file_path: None,
            warning: None,
            generation: 0,
            settings,
            validator: None,
            owned_files: vec![],
            root_id: None,
            publication: None,
        }
    }

    pub(crate) fn idle_action(
        &self,
        action: Action,
    ) -> Result<IdleAction, crate::application::AppError> {
        match (action, &self.status) {
            (Action::Pause, Status::Queued) => Ok(IdleAction::Pause),
            (Action::Cancel, Status::Queued | Status::Paused | Status::Failed { .. }) => {
                Ok(IdleAction::Cancel)
            }
            (Action::Resume, Status::Paused)
            | (Action::Retry, Status::Failed { .. } | Status::Cancelled) => Ok(IdleAction::Restart),
            (
                Action::Remove,
                Status::Done | Status::Failed { .. } | Status::Cancelled | Status::Paused,
            ) => Ok(IdleAction::Remove),
            _ => Err(crate::application::AppError::Conflict(
                "该操作不适用于当前下载状态".into(),
            )),
        }
    }

    pub(crate) fn invalidate_account(&mut self, user: Option<i64>) -> bool {
        if !matches!(self.status, Status::Queued | Status::Paused)
            || self.track.track_id.ncm().is_none()
            || self.user_id == user
        {
            return false;
        }
        self.fail("账号已切换，请在当前账号下重试".into());
        true
    }

    pub(crate) fn claim(&mut self) {
        self.status = Status::Downloading;
        self.generation += 1;
    }

    pub(crate) fn recover_interrupted(&mut self) {
        self.status = Status::Queued;
    }

    pub(crate) fn pause(&mut self) {
        self.status = Status::Paused;
    }

    pub(crate) fn cancel(&mut self) {
        self.status = Status::Cancelled;
        self.received = 0;
        self.total = None;
        self.validator = None;
    }

    pub(crate) fn restart(&mut self, user: Option<i64>) {
        self.user_id = self.track.track_id.ncm().and(user);
        self.status = Status::Queued;
    }

    pub(crate) fn stopped(&mut self, intent: StopIntent) {
        match intent {
            StopIntent::Shutdown => self.recover_interrupted(),
            StopIntent::Pause => self.pause(),
            StopIntent::Cancel => self.cancel(),
        }
    }

    pub(crate) fn fail(&mut self, message: String) {
        self.status = Status::Failed { message };
    }

    pub(crate) fn complete(&mut self) {
        self.status = Status::Done;
        self.publication = None;
    }

    pub(crate) fn retains_partial_file(&self) -> bool {
        !matches!(self.status, Status::Done | Status::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    Pending,
    Errors,
    Done,
}
impl Filter {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Pending => "status IN ('queued','downloading','paused')",
            Self::Errors => "status IN ('failed','cancelled')",
            Self::Done => "status='done'",
        }
    }
}

#[derive(Serialize)]
pub struct DownloadPage {
    pub jobs: Vec<DownloadJob>,
    pub total: usize,
    pub active: usize,
    pub completed: usize,
}
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Pause,
    Resume,
    Cancel,
    Retry,
    Remove,
}
#[derive(Default, Debug, Serialize)]
pub struct Enqueued {
    pub added: usize,
    pub existing: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub job_id: i64,
    pub received: u64,
    pub total: u64,
}

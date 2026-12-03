use crate::app_database::DownloadStorageError;
use crate::download::{Action, DownloadJob, IdleAction, Status, StopIntent};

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

impl StopIntent {
    pub(crate) fn from_action(action: Action) -> Result<Self, crate::application::AppError> {
        match action {
            Action::Pause => Ok(Self::Pause),
            Action::Cancel => Ok(Self::Cancel),
            _ => Err(crate::application::AppError::Conflict(
                "The task is downloading".into(),
            )),
        }
    }
}

impl DownloadJob {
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
                "This action is unavailable in the current download state".into(),
            )),
        }
    }
}

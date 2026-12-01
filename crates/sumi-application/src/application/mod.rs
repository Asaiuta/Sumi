//! Application services and lifetime ownership shared by executable adapters.

pub mod accounts;
pub mod analysis;
pub mod assets;
pub(crate) mod bootstrap;
pub mod cache;
pub mod catalog;
pub mod changes;
pub mod cloud_upload;
pub mod comments;
pub mod diagnostics;
pub mod downloads;
pub mod effects;
pub(crate) mod events;
pub mod jobs;
pub mod library;
pub(crate) mod library_watch;
pub mod lyrics;
pub mod messages;
pub mod ncm;
pub mod online;
pub(crate) mod ordered;
pub(crate) mod providers;
pub mod queue;
pub mod recognition;
pub(crate) mod restoration;
mod runtime;
pub mod settings;
pub(crate) mod settings_file;
pub(crate) mod state;
mod transfer_client;
pub mod webdav;

pub(crate) mod options;
pub use options::{AppOptions, RuntimeLimits};
pub use runtime::{AppRuntime, AppServices, RuntimePhase};

#[derive(Debug, Clone, thiserror::Error)]
pub enum AppError {
    #[error("Application is closing")]
    Closing,
    #[error("Application work queue is full")]
    Busy,
    #[error("Operation was cancelled")]
    Cancelled,
    #[error("{0}")]
    Timeout(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("State changed: {0}")]
    Conflict(String),
    #[error("Authentication required: {0}")]
    Unauthorized(String),
    #[error("Provider rate limited: {0}")]
    RateLimited(String),
    #[error("Provider failed: {0}")]
    Upstream(String),
    #[error(transparent)]
    Database(#[from] crate::app_database::DbError),
    #[error("{0}")]
    Failed(String),
    #[error("The outcome of the remote operation is unknown: {0}")]
    OutcomeUnknown(String),
    #[error("{0} worker terminated before replying")]
    WorkerTerminated(&'static str),
}

pub mod playback;
pub(crate) mod state_view;

impl From<ncm_api_rs::NcmError> for AppError {
    fn from(error: ncm_api_rs::NcmError) -> Self {
        use ncm_api_rs::NcmError;
        match error {
            NcmError::AuthRequired(message) => Self::Unauthorized(message),
            NcmError::InvalidParam(message) => Self::InvalidInput(message),
            NcmError::RateLimited(message) => Self::RateLimited(message),
            NcmError::Timeout(message) => Self::Timeout(message),
            NcmError::Api { msg, .. } => Self::Upstream(msg),
            other => Self::Upstream(other.to_string()),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support;

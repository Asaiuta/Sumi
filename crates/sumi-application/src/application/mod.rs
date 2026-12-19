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
pub mod control;
pub(crate) mod default_output_monitor;
pub(crate) mod device_watcher;
pub mod diagnostics;
pub(crate) mod downloaded_files;
pub mod downloads;
pub mod emby;
pub(crate) mod events;
pub mod jellyfin;
pub mod jobs;
pub mod lastfm_api;
pub mod lastfm_integration;
pub mod lastfm_service;
mod lastfm_settings;
pub use lastfm_settings::LastFmSettings;
pub mod library;
pub(crate) mod library_watch;
pub mod lyrics;
pub mod maintenance;
pub mod media_servers;
pub mod messages;
pub mod ncm;
pub mod network;
pub mod online;
pub(crate) mod ordered;
pub mod provider_accounts;
pub(crate) mod providers;
pub mod queue;
pub mod recognition;
pub(crate) mod restoration;
mod runtime;
pub mod settings;
pub(crate) mod settings_file;
pub(crate) mod state;
pub mod subsonic;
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
    #[error("NetEase session expired")]
    NcmSessionExpired,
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

impl From<sumi_ncm_api::NcmApiError> for AppError {
    fn from(error: sumi_ncm_api::NcmApiError) -> Self {
        use sumi_ncm_api::NcmApiError;
        if error.is_session_expired() {
            return Self::NcmSessionExpired;
        }
        match error {
            NcmApiError::Api {
                http_status,
                api_code,
                message,
            } if http_status == 429 || http_status == 503 || api_code == Some(503) => {
                Self::RateLimited(message)
            }
            NcmApiError::Api {
                http_status,
                api_code,
                message,
            } => Self::Upstream(format!(
                "NCM request rejected (HTTP {http_status}, code {api_code:?}): {message}"
            )),
            NcmApiError::ResponseTooLarge { .. }
            | NcmApiError::Transport(_)
            | NcmApiError::Decode(_)
            | NcmApiError::ResponseDecode { .. }
            | NcmApiError::Crypto(_)
            | NcmApiError::InvalidResponse => Self::Upstream(error.to_string()),
            NcmApiError::InvalidRequest(_) | NcmApiError::InvalidHeader(_) => {
                Self::Failed(error.to_string())
            }
        }
    }
}

#[cfg(test)]
mod ncm_error_tests {
    use super::AppError;
    use sumi_ncm_api::NcmApiError;

    #[test]
    fn unrecognized_upstream_code_is_not_reported_as_invalid_user_input() {
        let error = AppError::from(NcmApiError::Api {
            http_status: 200,
            api_code: Some(-460),
            message: "Unknown error".into(),
        });

        assert!(
            matches!(error, AppError::Upstream(message) if message.contains("code Some(-460)"))
        );
    }

    #[test]
    fn special_platform_response_code_remains_an_application_upstream_error() {
        let error = AppError::from(NcmApiError::Api {
            http_status: 200,
            api_code: Some(800),
            message: "web-log submission rejected".into(),
        });

        assert!(matches!(
            error,
            AppError::Upstream(message)
                if message.contains("code Some(800)")
                    && message.contains("web-log submission rejected")
        ));
    }

    #[test]
    fn ncm_response_decode_context_remains_an_upstream_error() {
        let source = serde_json::from_slice::<serde_json::Value>(&[]).unwrap_err();
        let error = AppError::from(NcmApiError::ResponseDecode {
            path: "/api/artist/top".into(),
            http_status: 403,
            content_type: Some("text/plain".into()),
            body_bytes: 0,
            source,
        });

        assert!(matches!(
            error,
            AppError::Upstream(message)
                if message.contains("/api/artist/top")
                    && message.contains("HTTP 403")
                    && message.contains("0 bytes")
        ));
    }
}

impl From<crate::app_database::ControlQueryError> for AppError {
    fn from(error: crate::app_database::ControlQueryError) -> Self {
        match error {
            crate::app_database::ControlQueryError::InvalidSearchBounds => {
                Self::InvalidInput("Search requires 1–200 characters and a limit of 1–100".into())
            }
            crate::app_database::ControlQueryError::Database(error) => Self::Database(error),
        }
    }
}

impl From<crate::app_database::CueSheetError> for AppError {
    fn from(error: crate::app_database::CueSheetError) -> Self {
        use crate::app_database::CueSheetError;
        match error {
            CueSheetError::Database(error) => Self::Database(error),
            CueSheetError::Validation(message) => Self::Conflict(message),
            CueSheetError::InvalidData(message) => Self::Failed(message),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support;

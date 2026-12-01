//! Shared conversion from application results to HTTP responses.

use actix_web::{http::StatusCode, HttpResponse};
use serde::Serialize;
use sumi_application::application::{jobs::Ticket, playback::PlaybackSnapshot, AppError};
use sumi_application::player::AudioDeviceInfo;

#[derive(Serialize)]
pub struct ApiResponse {
    pub(crate) status: String,
    pub(crate) message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<PlaybackSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) devices: Option<DevicesResponse>,
}

#[derive(Serialize)]
pub struct DevicesResponse {
    pub(crate) preferred: Vec<AudioDeviceInfo>,
    pub(crate) other: Vec<AudioDeviceInfo>,
    pub(crate) preferred_name: String,
}

impl ApiResponse {
    pub(crate) fn success(message: impl Into<String>) -> Self {
        Self {
            status: "success".into(),
            message: Some(message.into()),
            state: None,
            devices: None,
        }
    }

    pub(crate) fn success_with_state(message: impl Into<String>, state: PlaybackSnapshot) -> Self {
        Self {
            status: "success".into(),
            message: Some(message.into()),
            state: Some(state),
            devices: None,
        }
    }

    pub(crate) fn error(message: impl Into<String>) -> Self {
        Self {
            status: "error".into(),
            message: Some(message.into()),
            state: None,
            devices: None,
        }
    }
}

pub(crate) fn success_response(message: impl Into<String>) -> HttpResponse {
    HttpResponse::Ok().json(ApiResponse::success(message))
}

pub(crate) fn error_response(status: StatusCode, message: impl Into<String>) -> HttpResponse {
    HttpResponse::build(status).json(ApiResponse::error(message))
}

pub(crate) fn bad_request_response(message: impl Into<String>) -> HttpResponse {
    error_response(StatusCode::BAD_REQUEST, message)
}

pub(crate) fn unauthorized_response(message: impl Into<String>) -> HttpResponse {
    error_response(StatusCode::UNAUTHORIZED, message)
}

pub(crate) fn not_found_response(message: impl Into<String>) -> HttpResponse {
    error_response(StatusCode::NOT_FOUND, message)
}

pub(crate) fn too_many_requests_response(message: impl Into<String>) -> HttpResponse {
    error_response(StatusCode::TOO_MANY_REQUESTS, message)
}

pub(crate) fn internal_server_error_response(message: impl Into<String>) -> HttpResponse {
    error_response(StatusCode::INTERNAL_SERVER_ERROR, message)
}

pub(crate) async fn complete<T>(ticket: Result<Ticket<T>, AppError>) -> Result<T, AppError> {
    ticket?.result().await
}

pub(crate) fn application_error_response(error: AppError) -> HttpResponse {
    let status = match &error {
        AppError::InvalidInput(_) => StatusCode::BAD_REQUEST,
        AppError::Busy => StatusCode::TOO_MANY_REQUESTS,
        AppError::Closing => StatusCode::SERVICE_UNAVAILABLE,
        AppError::NotFound(_) => StatusCode::NOT_FOUND,
        AppError::Conflict(_) | AppError::Cancelled => StatusCode::CONFLICT,
        AppError::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
        AppError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
        AppError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        AppError::Upstream(_) | AppError::OutcomeUnknown(_) => StatusCode::BAD_GATEWAY,
        AppError::Database(_) | AppError::Failed(_) | AppError::WorkerTerminated(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    let message = match error {
        AppError::InvalidInput(message)
        | AppError::NotFound(message)
        | AppError::Conflict(message)
        | AppError::Timeout(message)
        | AppError::Unauthorized(message)
        | AppError::RateLimited(message)
        | AppError::Upstream(message)
        | AppError::Failed(message) => message,
        other => other.to_string(),
    };
    HttpResponse::build(status).json(serde_json::json!({"status": "error", "message": message}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncertain_remote_outcomes_are_gateway_failures() {
        assert_eq!(
            application_error_response(AppError::OutcomeUnknown(
                "operation may have committed".into()
            ))
            .status(),
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn busy_is_rate_limited_and_closing_is_unavailable() {
        assert_eq!(
            application_error_response(AppError::Busy).status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            application_error_response(AppError::Closing).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}

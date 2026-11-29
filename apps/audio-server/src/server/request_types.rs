//! Request / response DTOs for the HTTP handlers, plus the shared `ApiResponse`
//! envelope and the small `HttpResponse` helpers (success / bad_request / etc.)
//! that handler modules use to build status-correct payloads.
//!
//! Fields are kept at `pub(crate)` so sibling handler modules (`playback::*`,
//! `effects`, `webdav_handlers`, ...) can read/build them after the move,
//! matching the visibility they had implicitly when they shared a single file.

use actix_web::{http::StatusCode, HttpResponse};
use serde::{Deserialize, Serialize};
use sumi_app::application::playback::PlaybackSnapshot;

use sumi_app::player::AudioDeviceInfo;

#[derive(Deserialize)]
pub struct LoadRequest {
    pub(crate) path: String,
    pub(crate) autoplay: Option<bool>,
    pub(crate) source_key: Option<String>,
}

#[derive(Deserialize)]
pub struct WebDavSourceUpsertRequest {
    pub(crate) source_key: String,
    pub(crate) display_name: Option<String>,
    pub(crate) base_url: String,
    pub(crate) username: Option<String>,
    pub(crate) password: Option<String>,
    pub(crate) is_default: Option<bool>,
}

#[derive(Deserialize)]
pub struct WebDavDefaultRequest {
    pub(crate) source_key: String,
}

#[derive(Deserialize)]
pub struct WebDavBrowseRequest {
    pub(crate) path: Option<String>,
}

#[derive(Deserialize)]
pub struct SeekRequest {
    pub(crate) position: f64,
}

#[derive(Deserialize)]
pub struct VolumeRequest {
    pub(crate) volume: f32,
}

#[derive(Deserialize)]
pub struct ConfigureOutputRequest {
    pub(crate) device_id: Option<usize>,
    pub(crate) exclusive: Option<bool>,
}

#[derive(Deserialize)]
pub struct ConfigureUpsamplingRequest {
    pub(crate) target_samplerate: Option<u32>,
}

#[derive(Deserialize)]
pub struct SetEqRequest {
    pub(crate) bands: Option<std::collections::HashMap<String, f64>>,
    pub(crate) enabled: Option<bool>,
}

#[derive(Deserialize)]
pub struct SetEqTypeRequest {
    #[serde(rename = "type")]
    pub(crate) eq_type: String,
    /// Number of FIR taps (only used when eq_type is "FIR")
    /// Default: 1023, recommended range: 255-4095
    pub(crate) fir_taps: Option<usize>,
}

#[derive(Deserialize)]
pub struct ConfigureOptimizationsRequest {
    pub(crate) dither_enabled: Option<bool>,
}

#[derive(Deserialize)]
pub struct ConfigureNormalizationRequest {
    pub(crate) enabled: Option<bool>,
    pub(crate) target_lufs: Option<f64>,
    pub(crate) mode: Option<String>, // "track" / "album" / "streaming"
    pub(crate) album_gain_db: Option<f64>,
    pub(crate) preamp_db: Option<f64>,
}

#[derive(Deserialize)]
pub struct ScanBackgroundRequest {
    pub(crate) path: String,
    pub(crate) store: Option<bool>, // Whether to store in database (default: true)
    pub(crate) source_key: Option<String>,
}

#[derive(Deserialize)]
pub struct QueueNextRequest {
    pub(crate) path: String,
    pub(crate) source_key: Option<String>,
    pub(crate) entry_id: Option<i64>,
}

#[derive(Deserialize)]
pub struct LoadIrRequest {
    pub(crate) path: String,
}

#[derive(Deserialize)]
pub struct SetCrossfeedRequest {
    pub(crate) enabled: Option<bool>,
    pub(crate) mix: Option<f64>,
}

pub use sumi_app::application::effects::SaturationUpdate as SetSaturationRequest;

#[derive(Deserialize)]
pub struct SetDynamicLoudnessRequest {
    pub(crate) enabled: Option<bool>,
    pub(crate) strength: Option<f64>, // 0.0 - 1.0
}

#[derive(Deserialize)]
pub struct SetNoiseShaperCurveRequest {
    pub(crate) curve: String, // "Lipshitz5", "FWeighted9", "ModifiedE9", "ImprovedE9", "TpdfOnly"
}

#[derive(Deserialize)]
pub struct SetOutputBitsRequest {
    pub(crate) bits: u32, // 16, 24, or 32
}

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
    pub(crate) fn success(msg: impl Into<String>) -> Self {
        Self {
            status: "success".into(),
            message: Some(msg.into()),
            state: None,
            devices: None,
        }
    }

    pub(crate) fn success_with_state(msg: impl Into<String>, state: PlaybackSnapshot) -> Self {
        Self {
            status: "success".into(),
            message: Some(msg.into()),
            state: Some(state),
            devices: None,
        }
    }

    pub(crate) fn error(msg: impl Into<String>) -> Self {
        Self {
            status: "error".into(),
            message: Some(msg.into()),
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

pub(crate) async fn complete<T>(
    ticket: Result<sumi_app::application::jobs::Ticket<T>, sumi_app::application::AppError>,
) -> Result<T, sumi_app::application::AppError> {
    ticket?.result().await
}

pub(crate) fn application_error_response(error: sumi_app::application::AppError) -> HttpResponse {
    use sumi_app::application::AppError;
    let status = match &error {
        AppError::InvalidInput(_) => StatusCode::BAD_REQUEST,
        AppError::Busy => StatusCode::TOO_MANY_REQUESTS,
        AppError::Closing => StatusCode::SERVICE_UNAVAILABLE,
        AppError::NotFound(_) => StatusCode::NOT_FOUND,
        AppError::Conflict(_) | AppError::Cancelled => StatusCode::CONFLICT,
        AppError::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
        AppError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
        AppError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        AppError::Upstream(_) => StatusCode::BAD_GATEWAY,
        AppError::QueueEntryRead(_) | AppError::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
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
    use sumi_app::application::AppError;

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

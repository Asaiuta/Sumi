use super::request_types::{application_error_response, complete};
use actix_web::{http::StatusCode, web, HttpResponse};
use serde::Deserialize;
use sumi_app::application::AppServices;

use super::{bad_request_response, internal_server_error_response};
use sumi_app::audio_settings::{AudioSettingsCommitError, AudioSettingsSnapshot};
use sumi_app::settings::PersistentSettingsUpdate;

crate::server::http_contracts::define_http_routes! {
    GET "/audio_settings" => get_audio_settings,
    POST "/audio_settings/preview" => preview_audio_settings,
    POST "/audio_settings/commit" => commit_audio_settings,
    POST "/audio_settings/cancel" => cancel_audio_settings_preview,
}

async fn get_audio_settings(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.settings().snapshot()).await {
        Ok(snapshot) => settings_snapshot_response("Audio settings loaded", snapshot),
        Err(error) => application_error_response(error),
    }
}

#[derive(Deserialize)]
struct CommitAudioSettingsRequest {
    base_revision: Option<u64>,
    settings: PersistentSettingsUpdate,
    #[serde(default)]
    preview_session_id: Option<String>,
}

async fn commit_audio_settings(
    data: web::Data<AppServices>,
    body: web::Json<CommitAudioSettingsRequest>,
) -> HttpResponse {
    let result = complete(data.settings().commit(
        body.settings.clone(),
        body.base_revision,
        body.preview_session_id.clone(),
    ))
    .await;
    match result {
        Ok(Ok(snapshot)) => settings_snapshot_response("Audio settings committed", snapshot),
        Ok(Err(error)) => audio_settings_error_response(error),
        Err(error) => application_error_response(error),
    }
}

#[derive(Deserialize)]
struct PreviewAudioSettingsRequest {
    session_id: String,
    seq: u64,
    settings: PreviewAudioSettingsPatch,
}

#[derive(Deserialize)]
struct PreviewAudioSettingsPatch {
    volume: Option<f32>,
    eq_bands: Option<std::collections::HashMap<String, f64>>,
}

async fn preview_audio_settings(
    data: web::Data<AppServices>,
    body: web::Json<PreviewAudioSettingsRequest>,
) -> HttpResponse {
    use sumi_app::application::settings::PreviewPatch;
    let patch = match (&body.settings.volume, &body.settings.eq_bands) {
        (Some(volume), None) => PreviewPatch::Volume(*volume),
        (None, Some(bands)) => PreviewPatch::EqBands(bands.clone()),
        (None, None) => {
            return bad_request_response("Audio settings preview patch must contain one field")
        }
        (Some(_), Some(_)) => {
            return bad_request_response("Audio settings preview patch must contain only one field")
        }
    };
    let result = complete(
        data.settings()
            .preview(body.session_id.clone(), body.seq, patch),
    )
    .await;
    match result {
        Ok(result) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success",
            "message": if result.accepted { "Preview applied" } else { "Stale preview ignored" },
            "accepted": result.accepted,
            "session_id": body.session_id,
            "seq": body.seq,
            "snapshot": result.snapshot
        })),
        Err(error) => application_error_response(error),
    }
}

#[derive(Deserialize)]
struct CancelAudioSettingsPreviewRequest {
    session_id: String,
}

async fn cancel_audio_settings_preview(
    data: web::Data<AppServices>,
    body: web::Json<CancelAudioSettingsPreviewRequest>,
) -> HttpResponse {
    let result = complete(data.settings().cancel_preview(body.session_id.clone())).await;
    match result {
        Ok(snapshot) => settings_snapshot_response("Preview canceled", snapshot),
        Err(error) => application_error_response(error),
    }
}

fn settings_snapshot_response(message: &str, snapshot: AudioSettingsSnapshot) -> HttpResponse {
    HttpResponse::Ok().json(serde_json::json!({
        "status": "success",
        "message": message,
        "snapshot": snapshot
    }))
}

pub(crate) async fn commit_settings_update(
    data: &AppServices,
    update: sumi_app::config::EngineSettingsUpdate,
) -> Result<AudioSettingsSnapshot, HttpResponse> {
    match complete(data.settings().commit(update, None, None)).await {
        Ok(Ok(snapshot)) => Ok(snapshot),
        Ok(Err(error)) => Err(audio_settings_error_response(error)),
        Err(error) => Err(application_error_response(error)),
    }
}

pub(crate) fn audio_settings_error_response(error: AudioSettingsCommitError) -> HttpResponse {
    match error {
        AudioSettingsCommitError::Invalid(message) => bad_request_response(message),
        AudioSettingsCommitError::Persistence(message) => internal_server_error_response(message),
        AudioSettingsCommitError::Conflict { fields, snapshot } => {
            HttpResponse::build(StatusCode::CONFLICT).json(serde_json::json!({
                "status": "error",
                "message": format!("Audio settings conflict: {}", fields.join(", ")),
                "conflicting_fields": fields,
                "snapshot": snapshot
            }))
        }
    }
}

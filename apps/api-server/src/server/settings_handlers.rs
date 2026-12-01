use super::http_responses::{
    application_error_response, bad_request_response, complete, internal_server_error_response,
};
use actix_web::{http::StatusCode, web, HttpResponse};
use serde::Deserialize;
use sumi_application::application::settings::PreviewPatch;
use sumi_application::application::AppServices;

use sumi_application::audio_settings::{AudioSettingsCommitError, AudioSettingsSnapshot};
use sumi_application::config::EngineSettingsUpdate;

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
    settings: EngineSettingsUpdate,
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
    settings: PreviewPatch,
}

async fn preview_audio_settings(
    data: web::Data<AppServices>,
    body: web::Json<PreviewAudioSettingsRequest>,
) -> HttpResponse {
    let body = body.into_inner();
    let result = complete(data.settings().preview(
        body.session_id.clone(),
        body.seq,
        body.settings,
    ))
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
    update: sumi_application::config::EngineSettingsUpdate,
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

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{test, App};
    use sumi_application::application::{AppOptions, AppRuntime};

    #[actix_web::test]
    async fn complete_previews_and_transient_effects_preserve_committed_settings() {
        let directory =
            std::env::temp_dir().join(format!("sumi-settings-http-{}", rand::random::<u64>()));
        let (owner, readiness) = AppRuntime::launch(AppOptions::in_directory(&directory)).unwrap();
        let services = readiness.await.unwrap().unwrap();
        let before = services
            .settings()
            .snapshot()
            .unwrap()
            .result()
            .await
            .unwrap();
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(services.clone()))
                .configure(configure_routes)
                .configure(crate::server::effects::configure_routes),
        )
        .await;

        let response = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/audio_settings/preview")
                .set_json(serde_json::json!({
                    "session_id": "equalizer", "seq": 1,
                    "settings": {"kind": "equalizer", "value": {
                        "bands": [0, 0, 0, 0, 0, 3, 0, 0, 0, 0], "preamp_db": -2
                    }}
                }))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let preview: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(preview["accepted"], true);
        assert_eq!(preview["snapshot"]["effective"]["eq_preamp_db"], -2.0);
        assert_eq!(preview["snapshot"]["effective"]["eq_bands"]["1000"], 3.0);

        for settings in [
            serde_json::json!({"eq_bands": {"1000": 3}}),
            serde_json::json!({"kind": "equalizer", "value": {"bands": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]}}),
            serde_json::json!({"kind": "equalizer", "value": {"bands": [0], "preamp_db": -2}}),
        ] {
            let response = test::call_service(
                &app,
                test::TestRequest::post()
                    .uri("/audio_settings/preview")
                    .set_json(serde_json::json!({"session_id": "equalizer", "seq": 2, "settings": settings}))
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }

        for (patch, expected) in [
            (serde_json::json!({"threshold": 0.7}), StatusCode::OK),
            (
                serde_json::json!({"threshold": 0.4, "enabled": true}),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let response = test::call_service(
                &app,
                test::TestRequest::post()
                    .uri("/domain/dsp/saturation/transient")
                    .set_json(patch)
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), expected);
            if expected == StatusCode::OK {
                let receipt: serde_json::Value = test::read_body_json(response).await;
                assert_eq!(receipt["saturation"]["threshold"], 0.7);
            }
        }
        let saturation = services
            .effects()
            .saturation()
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(saturation.threshold, 0.7);
        let after = services
            .settings()
            .snapshot()
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(after.revision, before.revision);
        assert_eq!(
            after.state_revision,
            preview["snapshot"]["state_revision"].as_u64().unwrap()
        );
        assert_eq!(
            serde_json::to_value(after.desired).unwrap(),
            serde_json::to_value(before.desired).unwrap()
        );

        drop(app);
        drop(services);
        tokio::task::spawn_blocking(move || owner.shutdown())
            .await
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

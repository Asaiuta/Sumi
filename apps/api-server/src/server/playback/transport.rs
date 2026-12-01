//! HTTP envelopes and input parsing for the typed playback service.
use actix_web::{web, HttpResponse};

use super::types::PlaybackModeRequest;
use crate::server::http_requests::{LoadRequest, SeekRequest, VolumeRequest};
use crate::server::http_responses::{
    application_error_response, bad_request_response, complete, success_response, ApiResponse,
};
use sumi_application::application::{
    jobs::Ticket,
    playback::{LoadTrack, PlaybackSnapshot},
    AppError, AppServices,
};
use sumi_application::player::{RepeatMode, ShuffleMode};

async fn playback_response(
    ticket: Result<Ticket<PlaybackSnapshot>, AppError>,
    message: &str,
    error_prefix: &str,
) -> HttpResponse {
    match complete(ticket).await {
        Ok(snapshot) => HttpResponse::Ok().json(ApiResponse::success_with_state(message, snapshot)),
        Err(AppError::Failed(error)) if !error_prefix.is_empty() => {
            application_error_response(AppError::Failed(format!("{error_prefix}{error}")))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn load(
    data: web::Data<AppServices>,
    body: web::Json<LoadRequest>,
) -> HttpResponse {
    let autoplay = body.autoplay.unwrap_or(false);
    playback_response(
        data.playback().load(LoadTrack {
            path: body.path.clone(),
            source_key: body.source_key.clone(),
            autoplay,
        }),
        if autoplay {
            "Track playback requested"
        } else {
            "Track loaded"
        },
        "Failed to load: ",
    )
    .await
}

pub(super) async fn play(data: web::Data<AppServices>) -> HttpResponse {
    playback_response(
        data.playback().play(),
        "Playback started",
        "Playback failed: ",
    )
    .await
}

pub(super) async fn pause(data: web::Data<AppServices>) -> HttpResponse {
    playback_response(data.playback().pause(), "Playback paused", "Pause failed: ").await
}

pub(super) async fn stop(data: web::Data<AppServices>) -> HttpResponse {
    playback_response(data.playback().stop(), "Playback stopped", "").await
}

pub(super) async fn seek(
    data: web::Data<AppServices>,
    body: web::Json<SeekRequest>,
) -> HttpResponse {
    playback_response(
        data.playback().seek(body.position),
        "Seek successful",
        "Seek failed: ",
    )
    .await
}

pub(super) async fn set_repeat_mode(
    data: web::Data<AppServices>,
    body: web::Json<PlaybackModeRequest>,
) -> HttpResponse {
    let Some(mode) = RepeatMode::parse(&body.mode) else {
        return bad_request_response("Invalid repeat mode. Use: off, one, all");
    };
    playback_response(data.playback().repeat(mode), "Repeat mode updated", "").await
}

pub(super) async fn set_shuffle_mode(
    data: web::Data<AppServices>,
    body: web::Json<PlaybackModeRequest>,
) -> HttpResponse {
    let Some(mode) = ShuffleMode::parse(&body.mode) else {
        return bad_request_response("Invalid shuffle mode. Use: off, on, heartbeat");
    };
    playback_response(data.playback().shuffle(mode), "Shuffle mode updated", "").await
}

pub(super) async fn get_state(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.playback().snapshot()).await {
        Ok(snapshot) => HttpResponse::Ok().json(ApiResponse {
            status: "success".into(),
            message: None,
            state: Some(snapshot),
            devices: None,
        }),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_queue_status(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.playback().queue_status()).await {
        Ok(queue) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "queue": queue}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn set_volume(
    data: web::Data<AppServices>,
    body: web::Json<VolumeRequest>,
) -> HttpResponse {
    let result = crate::server::settings_handlers::commit_settings_update(
        &data,
        sumi_application::config::EngineSettingsUpdate {
            volume: Some(body.volume),
            ..Default::default()
        },
    )
    .await;
    match result {
        Ok(_) => success_response("Volume set"),
        Err(error) => error,
    }
}

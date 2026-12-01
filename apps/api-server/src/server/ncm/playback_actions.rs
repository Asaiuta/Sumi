use super::requests::*;
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

pub(super) async fn resolve_ncm_track(
    data: web::Data<AppServices>,
    body: web::Json<ResolveNcmTrackRequest>,
) -> HttpResponse {
    match complete(data.ncm().resolve_track(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "track": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn play_ncm_track(
    data: web::Data<AppServices>,
    body: web::Json<ResolveNcmTrackRequest>,
) -> HttpResponse {
    match complete(data.ncm().play_track(body.into_inner().into())).await {
        Ok(value) => HttpResponse::Ok().json(
            serde_json::json!({"status":"success", "track": value.track, "state": value.state}),
        ),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn enqueue_ncm_track(
    data: web::Data<AppServices>,
    body: web::Json<ResolveNcmTrackRequest>,
) -> HttpResponse {
    match complete(data.ncm().enqueue_track(body.into_inner().into())).await {
        Ok(track) => match complete(data.queue().entries()).await {
            Ok(queue) => HttpResponse::Ok()
                .json(serde_json::json!({"status":"success", "track": track, "queue": queue})),
            Err(error) => application_error_response(error),
        },
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn resolve_ncm_track_supplement(
    data: web::Data<AppServices>,
    body: web::Json<ResolveNcmTrackSupplementRequest>,
) -> HttpResponse {
    match complete(data.ncm().track_supplement(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "supplement": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn resolve_ncm_track_lyrics(
    data: web::Data<AppServices>,
    body: web::Json<ResolveNcmTrackLyricsRequest>,
) -> HttpResponse {
    match complete(data.ncm().track_lyrics(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "lyrics": value}))
        }
        Err(error) => application_error_response(error),
    }
}

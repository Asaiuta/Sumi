use super::requests::*;
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

#[derive(serde::Deserialize)]
pub(super) struct AccountQuery {
    user_id: u64,
}

pub(super) async fn list_ncm_daily_song_tracks(
    data: web::Data<AppServices>,
    account: web::Query<AccountQuery>,
) -> HttpResponse {
    match complete(data.ncm().daily_tracks(account.user_id)).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_song_detail_tracks(
    data: web::Data<AppServices>,
    body: web::Json<SongDetailTracksRequest>,
) -> HttpResponse {
    match complete(data.ncm().song_details(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_personal_fm_tracks(
    data: web::Data<AppServices>,
    account: web::Query<AccountQuery>,
) -> HttpResponse {
    match complete(data.ncm().personal_fm(account.user_id)).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_heartbeat_tracks(
    data: web::Data<AppServices>,
    body: web::Json<HeartbeatTracksRequest>,
) -> HttpResponse {
    match complete(data.ncm().heartbeat(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn trash_ncm_personal_fm_track(
    data: web::Data<AppServices>,
    body: web::Json<PersonalFmTrashRequest>,
) -> HttpResponse {
    match complete(data.ncm().trash_personal_fm(body.into_inner().into())).await {
        Ok(()) => HttpResponse::Ok().json(serde_json::json!({"status":"success", })),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn dislike_ncm_daily_song(
    data: web::Data<AppServices>,
    body: web::Json<DailySongDislikeRequest>,
) -> HttpResponse {
    match complete(data.ncm().dislike_daily_song(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "track": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_album_tracks(
    data: web::Data<AppServices>,
    body: web::Json<EntityTracksRequest>,
) -> HttpResponse {
    match complete(data.ncm_catalog().album_tracks(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_artist_tracks(
    data: web::Data<AppServices>,
    body: web::Json<EntityTracksRequest>,
) -> HttpResponse {
    match complete(data.ncm_catalog().artist_tracks(body.into_inner().into())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value.tracks, "has_more": value.has_more})),
        Err(error) => application_error_response(error),
    }
}

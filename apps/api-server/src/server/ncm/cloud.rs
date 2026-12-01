use super::requests::*;
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

pub(super) async fn list_ncm_likelist_ids(
    data: web::Data<AppServices>,
    body: web::Json<LikelistRequest>,
) -> HttpResponse {
    match complete(data.ncm_cloud().liked_song_ids(body.into_inner().into())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "ids": value})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_cloud_tracks(
    data: web::Data<AppServices>,
    body: web::Json<CloudTracksRequest>,
) -> HttpResponse {
    match complete(data.ncm_cloud().cloud_tracks(body.into_inner().into())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value.tracks, "count": value.count, "size_bytes": value.size_bytes, "max_size_bytes": value.max_size_bytes})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn delete_ncm_cloud_track(
    data: web::Data<AppServices>,
    body: web::Json<CloudDeleteRequest>,
) -> HttpResponse {
    match complete(
        data.ncm_cloud()
            .delete_cloud_track(body.into_inner().into()),
    )
    .await
    {
        Ok(()) => HttpResponse::Ok().json(serde_json::json!({"status":"success", })),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn match_ncm_cloud_track(
    data: web::Data<AppServices>,
    body: web::Json<CloudMatchRequest>,
) -> HttpResponse {
    match complete(data.ncm_cloud().match_cloud_track(body.into_inner().into())).await {
        Ok(()) => HttpResponse::Ok().json(serde_json::json!({"status":"success", })),
        Err(error) => application_error_response(error),
    }
}

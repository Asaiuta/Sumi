use crate::server::request_types::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_app::application::{ncm::types::*, AppServices};

pub(super) async fn search_ncm_tracks(
    data: web::Data<AppServices>,
    body: web::Json<SearchTracksRequest>,
) -> HttpResponse {
    match complete(data.ncm().search_tracks(body.into_inner())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn search_ncm_playlists(
    data: web::Data<AppServices>,
    body: web::Json<SearchTracksRequest>,
) -> HttpResponse {
    match complete(data.ncm().search_playlists(body.into_inner())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "playlists": value}))
        }
        Err(error) => application_error_response(error),
    }
}

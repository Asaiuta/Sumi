use super::requests::*;
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

pub(super) async fn list_ncm_user_playlists(
    data: web::Data<AppServices>,
    body: web::Json<UserPlaylistsRequest>,
) -> HttpResponse {
    match complete(
        data.ncm_playlists()
            .user_playlists(body.into_inner().into()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "playlists": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_ncm_playlist_detail(
    data: web::Data<AppServices>,
    body: web::Json<PlaylistDetailRequest>,
) -> HttpResponse {
    match complete(
        data.ncm_playlists()
            .playlist_detail(body.into_inner().into()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "playlist": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_playlist_tracks(
    data: web::Data<AppServices>,
    body: web::Json<PlaylistTracksRequest>,
) -> HttpResponse {
    match complete(
        data.ncm_playlists()
            .playlist_tracks(body.into_inner().into()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn update_ncm_playlist_tracks(
    data: web::Data<AppServices>,
    body: web::Json<PlaylistTrackUpdateRequest>,
) -> HttpResponse {
    match complete(
        data.ncm_playlists()
            .update_playlist_tracks(body.into_inner().into()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "updated_count": value}))
        }
        Err(error) => application_error_response(error),
    }
}

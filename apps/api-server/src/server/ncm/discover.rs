use super::requests::*;
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

pub(super) async fn get_ncm_home_feed(
    data: web::Data<AppServices>,
    body: web::Json<HomeFeedRequest>,
) -> HttpResponse {
    match complete(data.ncm_catalog().home_feed(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "feed": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_playlists(
    data: web::Data<AppServices>,
    body: web::Json<DiscoverPlaylistsRequest>,
) -> HttpResponse {
    match complete(data.ncm_catalog().discover_playlists(body.into_inner().into())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "items": value.items, "has_more": value.has_more})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_albums(
    data: web::Data<AppServices>,
    body: web::Json<DiscoverAlbumsRequest>,
) -> HttpResponse {
    match complete(data.ncm_catalog().discover_albums(body.into_inner().into())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "items": value.items, "has_more": value.has_more})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_artists(
    data: web::Data<AppServices>,
    body: web::Json<DiscoverArtistsRequest>,
) -> HttpResponse {
    match complete(
        data.ncm_catalog()
            .discover_artists(body.into_inner().into()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "items": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_toplists(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.ncm_catalog().discover_toplists()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "toplists": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_songs(
    data: web::Data<AppServices>,
    body: web::Json<DiscoverSongsRequest>,
) -> HttpResponse {
    match complete(data.ncm_catalog().discover_songs(body.into_inner().into())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_ncm_discover_playlist_categories(
    data: web::Data<AppServices>,
) -> HttpResponse {
    match complete(data.ncm_catalog().playlist_categories()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "categories": value}))
        }
        Err(error) => application_error_response(error),
    }
}

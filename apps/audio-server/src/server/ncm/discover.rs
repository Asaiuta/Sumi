use crate::server::request_types::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use lyne_app::application::{ncm::types::*, AppServices};

pub(super) async fn get_ncm_home_feed(
    data: web::Data<AppServices>,
    body: web::Json<HomeFeedRequest>,
) -> HttpResponse {
    match complete(data.ncm().home_feed(body.into_inner())).await {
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
    match complete(data.ncm().discover_playlists(body.into_inner())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "items": value.items, "has_more": value.has_more})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_albums(
    data: web::Data<AppServices>,
    body: web::Json<DiscoverAlbumsRequest>,
) -> HttpResponse {
    match complete(data.ncm().discover_albums(body.into_inner())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "items": value.items, "has_more": value.has_more})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_artists(
    data: web::Data<AppServices>,
    body: web::Json<DiscoverArtistsRequest>,
) -> HttpResponse {
    match complete(data.ncm().discover_artists(body.into_inner())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "items": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_ncm_discover_toplists(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.ncm().discover_toplists()).await {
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
    match complete(data.ncm().discover_songs(body.into_inner())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_ncm_discover_playlist_categories(
    data: web::Data<AppServices>,
) -> HttpResponse {
    match complete(data.ncm().playlist_categories()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "categories": value}))
        }
        Err(error) => application_error_response(error),
    }
}

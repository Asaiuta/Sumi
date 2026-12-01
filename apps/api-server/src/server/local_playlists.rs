//! Persisted local playlist CRUD; playback queue mutations live in playback.
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use serde::Deserialize;
use sumi_application::application::AppServices;

#[derive(Deserialize)]
struct LocalPlaylistPath {
    playlist_id: String,
}

#[derive(Deserialize)]
struct LocalPlaylistCreateRequest {
    name: String,
    description: Option<String>,
}

#[derive(Deserialize)]
struct LocalPlaylistUpdateRequest {
    name: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
struct LocalPlaylistItemsRequest {
    media_ids: Vec<String>,
}

async fn list_local_playlists(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().playlists()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlists": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn create_local_playlist(
    data: web::Data<AppServices>,
    body: web::Json<LocalPlaylistCreateRequest>,
) -> HttpResponse {
    match complete(
        data.library()
            .create_playlist(body.name.clone(), body.description.clone()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlist": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn update_local_playlist(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
    body: web::Json<LocalPlaylistUpdateRequest>,
) -> HttpResponse {
    match complete(data.library().update_playlist(
        path.playlist_id.clone(),
        body.name.clone(),
        body.description.clone(),
    ))
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlist": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn delete_local_playlist(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
) -> HttpResponse {
    match complete(data.library().delete_playlist(path.playlist_id.clone())).await {
        Ok(()) => HttpResponse::Ok().json(serde_json::json!({"status": "success"})),
        Err(error) => application_error_response(error),
    }
}

async fn get_local_playlist(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
) -> HttpResponse {
    match complete(data.library().playlist(path.playlist_id.clone())).await {
        Ok(detail) => HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlist": detail.playlist, "items": detail.items})),
        Err(error) => application_error_response(error),
    }
}

async fn add_local_playlist_items(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
    body: web::Json<LocalPlaylistItemsRequest>,
) -> HttpResponse {
    match complete(
        data.library()
            .add_playlist_items(path.playlist_id.clone(), body.media_ids.clone()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "added_count": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn remove_local_playlist_items(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
    body: web::Json<LocalPlaylistItemsRequest>,
) -> HttpResponse {
    match complete(
        data.library()
            .remove_playlist_items(path.playlist_id.clone(), body.media_ids.clone()),
    )
    .await
    {
        Ok(value) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "removed_count": value})),
        Err(error) => application_error_response(error),
    }
}

crate::server::http_contracts::define_http_routes! {
    GET "/domain/local_playlists" => list_local_playlists,
    POST "/domain/local_playlists" => create_local_playlist,
    PATCH "/domain/local_playlists/{playlist_id}" => update_local_playlist,
    DELETE "/domain/local_playlists/{playlist_id}" => delete_local_playlist,
    GET "/domain/local_playlists/{playlist_id}" => get_local_playlist,
    POST "/domain/local_playlists/{playlist_id}/items" => add_local_playlist_items,
    POST "/domain/local_playlists/{playlist_id}/items/remove" => remove_local_playlist_items,
}

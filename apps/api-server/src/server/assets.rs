//! Cover bytes and current lyrics HTTP contracts.
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use serde::Deserialize;
use sumi_application::application::AppServices;

use sumi_application::application::assets::CoverArt;

#[derive(Deserialize)]
struct MediaPath {
    media_id: String,
}

#[derive(Deserialize)]
struct MediaCoverArtQuery {
    media_id: String,
}

async fn get_library_track_cover_art(
    data: web::Data<AppServices>,
    path: web::Path<i64>,
) -> HttpResponse {
    match complete(data.assets().track_cover(path.into_inner())).await {
        Ok(cover) => cover_response(cover),
        Err(error) => application_error_response(error),
    }
}

async fn get_media_cover_art(
    data: web::Data<AppServices>,
    path: web::Path<MediaPath>,
) -> HttpResponse {
    get_media_cover_art_by_id(&data, &path.media_id).await
}

async fn get_media_cover_art_by_query(
    data: web::Data<AppServices>,
    query: web::Query<MediaCoverArtQuery>,
) -> HttpResponse {
    get_media_cover_art_by_id(&data, &query.media_id).await
}

async fn resolve_current_lyrics(
    data: web::Data<AppServices>,
    body: web::Json<sumi_application::application::assets::CurrentLyricsRequest>,
) -> HttpResponse {
    match complete(data.assets().current_lyrics(
        body.into_inner(),
        sumi_application::application::assets::LyricsRequestControl::default(),
    ))
    .await
    {
        Ok(value) => HttpResponse::Ok().json(
            crate::server::lyrics::CurrentLyricsResponse::success(value.lyrics, value.source),
        ),
        Err(error) => application_error_response(error),
    }
}

async fn get_media_cover_art_by_id(data: &web::Data<AppServices>, media_id: &str) -> HttpResponse {
    match complete(data.assets().cover(media_id.to_string())).await {
        Ok(cover) => cover_response(cover),
        Err(error) => application_error_response(error),
    }
}
fn cover_response(cover: CoverArt) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Content-Type", cover.mime_type))
        .insert_header(("Content-Length", cover.bytes.len().to_string()))
        .insert_header(("X-Cover-Art-Id", cover.id))
        .body(cover.bytes.to_vec())
}

crate::server::http_contracts::define_http_routes! {
    GET "/domain/library/tracks/{track_key}/cover_art" => get_library_track_cover_art,
    GET "/domain/media_items/{media_id}/cover_art" => get_media_cover_art,
    GET "/domain/media_items/cover_art" => get_media_cover_art_by_query,
    POST "/domain/current_lyrics" => resolve_current_lyrics,
}

use crate::server::request_types::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_app::application::{assets::CoverArt, AppServices};

pub(super) async fn get_media_cover_art_by_id(
    data: &web::Data<AppServices>,
    media_id: &str,
) -> HttpResponse {
    match complete(data.assets().cover(media_id.to_string())).await {
        Ok(cover) => cover_response(cover),
        Err(error) => application_error_response(error),
    }
}
pub(super) fn cover_response(cover: CoverArt) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Content-Type", cover.mime_type))
        .insert_header(("Content-Length", cover.bytes.len().to_string()))
        .insert_header(("X-Cover-Art-Id", cover.id))
        .body(cover.bytes.to_vec())
}

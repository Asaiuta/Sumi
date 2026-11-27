use crate::server::request_types::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use serde::Deserialize;
use sumi_app::application::AppServices;

#[derive(Deserialize)]
pub(super) struct LocalLikeRequest {
    media_id: String,
    liked: bool,
}

pub(super) async fn get_local_likes(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().likes()).await {
        Ok(ids) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "media_ids":ids}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn set_local_like(
    data: web::Data<AppServices>,
    body: web::Json<LocalLikeRequest>,
) -> HttpResponse {
    match complete(data.library().set_liked(body.media_id.clone(), body.liked)).await {
        Ok(ids) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "media_ids":ids}))
        }
        Err(error) => application_error_response(error),
    }
}

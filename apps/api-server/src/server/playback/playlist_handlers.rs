use super::types::PlaylistLoadRequest;
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

pub(super) async fn load_playlist(
    data: web::Data<AppServices>,
    body: web::Json<PlaylistLoadRequest>,
) -> HttpResponse {
    match complete(data.queue().load_playlist(body.path.clone(), body.mode)).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "count":value.entries.len(), "tracks":value.entries, "rejected":value.rejected})),
        Err(error) => application_error_response(error),
    }
}

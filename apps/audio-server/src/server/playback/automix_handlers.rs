use crate::server::request_types::complete;
use actix_web::{web, HttpResponse};
use sumi_app::application::{analysis::automix::AutomixRequest, jobs::Cancellation, AppServices};
pub(super) async fn analyze_automix_track(
    data: web::Data<AppServices>,
    body: web::Json<AutomixRequest>,
) -> HttpResponse {
    match complete(data.analysis().automix(body.into_inner(), Cancellation::default())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "source":value.source, "analysis":value.analysis})),
        Err(error) => super::analysis_error_response(error),
    }
}

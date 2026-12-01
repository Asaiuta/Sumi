use crate::server::http_responses::application_error_response;
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

crate::server::http_contracts::define_http_routes! {
    GET "/diagnostics/runtime" => get_runtime_diagnostics,
}

async fn get_runtime_diagnostics(data: web::Data<AppServices>) -> HttpResponse {
    let result = async { data.diagnostics().snapshot()?.result().await }.await;
    match result {
        Ok(snapshot) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success", "snapshot": snapshot,
        })),
        Err(error) => application_error_response(error),
    }
}

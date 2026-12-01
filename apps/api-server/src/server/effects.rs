use super::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::{effects::TransientSaturationPatch, AppServices};

crate::server::http_contracts::define_http_routes! {
    GET "/domain/dsp/crossfeed" => get_crossfeed,
    GET "/domain/dsp/saturation" => get_saturation,
    POST "/domain/dsp/saturation/transient" => patch_transient_saturation,
    GET "/domain/dsp/dynamic_loudness" => get_dynamic_loudness,
    GET "/domain/dsp/noise_shaper_curve" => get_noise_shaper_curve,
}

async fn get_crossfeed(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().crossfeed()).await {
        Ok(settings) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "crossfeed": settings}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn patch_transient_saturation(
    data: web::Data<AppServices>,
    body: web::Json<TransientSaturationPatch>,
) -> HttpResponse {
    match complete(data.effects().patch_transient_saturation(body.into_inner())).await {
        Ok(settings) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "saturation": settings})),
        Err(error) => application_error_response(error),
    }
}

async fn get_saturation(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().saturation()).await {
        Ok(settings) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "saturation": settings})),
        Err(error) => application_error_response(error),
    }
}

async fn get_dynamic_loudness(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().dynamic_loudness()).await {
        Ok(settings) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "dynamic_loudness": settings})),
        Err(error) => application_error_response(error),
    }
}

async fn get_noise_shaper_curve(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().noise_shaper()).await {
        Ok(settings) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "noise_shaper": settings})),
        Err(error) => application_error_response(error),
    }
}

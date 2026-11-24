use super::request_types::{application_error_response, complete};
use super::settings_handlers::audio_settings_error_response;
use super::{bad_request_response, success_response};
use crate::server::request_types::{
    ApiResponse, ConfigureOptimizationsRequest, SetCrossfeedRequest, SetDynamicLoudnessRequest,
    SetEqRequest, SetEqTypeRequest, SetNoiseShaperCurveRequest, SetOutputBitsRequest,
    SetSaturationRequest,
};
use actix_web::{web, HttpResponse};
use sumi_app::application::AppServices;

crate::server::http_contracts::define_http_routes! {
    POST "/domain/dsp/eq" => set_eq,
    POST "/domain/dsp/eq_type" => set_eq_type,
    POST "/domain/output/optimizations" => configure_optimizations,
    GET "/domain/dsp/crossfeed" => get_crossfeed,
    POST "/domain/dsp/crossfeed" => set_crossfeed,
    GET "/domain/dsp/saturation" => get_saturation,
    POST "/domain/dsp/saturation" => set_saturation,
    GET "/domain/dsp/dynamic_loudness" => get_dynamic_loudness,
    POST "/domain/dsp/dynamic_loudness" => set_dynamic_loudness,
    GET "/domain/dsp/noise_shaper_curve" => get_noise_shaper_curve,
    POST "/domain/dsp/noise_shaper_curve" => set_noise_shaper_curve,
    POST "/domain/output/bits" => configure_output_bits,
}

async fn set_eq(data: web::Data<AppServices>, body: web::Json<SetEqRequest>) -> HttpResponse {
    match complete(
        data.effects()
            .set_equalizer(body.bands.clone(), body.enabled),
    )
    .await
    {
        Ok(Ok(_)) => success_response("EQ updated"),
        Ok(Err(error)) => audio_settings_error_response(error),
        Err(error) => application_error_response(error),
    }
}

async fn set_eq_type(
    data: web::Data<AppServices>,
    body: web::Json<SetEqTypeRequest>,
) -> HttpResponse {
    let eq_type_upper = body.eq_type.to_uppercase();
    if !matches!(eq_type_upper.as_str(), "IIR" | "FIR") {
        return bad_request_response(format!(
            "Unknown EQ type: '{}'. Supported types: IIR, FIR",
            body.eq_type
        ));
    }
    let update = sumi_app::config::EngineSettingsUpdate {
        eq_type: Some(eq_type_upper.clone()),
        fir_taps: (eq_type_upper == "FIR").then_some(body.fir_taps.unwrap_or(1023)),
        ..sumi_app::config::EngineSettingsUpdate::default()
    };
    match crate::server::settings_handlers::commit_settings_update(&data, update).await {
        Ok(_) => HttpResponse::Ok().json(ApiResponse::success(format!(
            "EQ type set to {}",
            eq_type_upper
        ))),
        Err(error) => error,
    }
}

async fn configure_optimizations(
    data: web::Data<AppServices>,
    body: web::Json<ConfigureOptimizationsRequest>,
) -> HttpResponse {
    if let Some(dither_enabled) = body.dither_enabled {
        let update = sumi_app::config::EngineSettingsUpdate {
            dither_enabled: Some(dither_enabled),
            ..sumi_app::config::EngineSettingsUpdate::default()
        };
        if let Err(error) =
            crate::server::settings_handlers::commit_settings_update(&data, update).await
        {
            return error;
        }
    }
    success_response("Optimizations updated")
}

async fn set_crossfeed(
    data: web::Data<AppServices>,
    body: web::Json<SetCrossfeedRequest>,
) -> HttpResponse {
    let update = sumi_app::config::EngineSettingsUpdate {
        crossfeed_enabled: body.enabled,
        crossfeed_mix: body.mix,
        ..sumi_app::config::EngineSettingsUpdate::default()
    };
    if !update.is_empty() {
        if let Err(error) =
            crate::server::settings_handlers::commit_settings_update(&data, update).await
        {
            return error;
        }
    }
    success_response("Crossfeed updated")
}

async fn get_crossfeed(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().crossfeed()).await {
        Ok(settings) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "crossfeed": settings}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn set_saturation(
    data: web::Data<AppServices>,
    body: web::Json<SetSaturationRequest>,
) -> HttpResponse {
    match complete(data.effects().set_saturation(body.into_inner())).await {
        Ok(Ok(_)) => success_response("Saturation updated"),
        Ok(Err(error)) => audio_settings_error_response(error),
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

async fn set_dynamic_loudness(
    data: web::Data<AppServices>,
    body: web::Json<SetDynamicLoudnessRequest>,
) -> HttpResponse {
    if let Some(strength) = body.strength {
        if !(0.0..=1.0).contains(&strength) {
            return bad_request_response("Strength must be between 0.0 and 1.0");
        }
    }
    let update = sumi_app::config::EngineSettingsUpdate {
        dynamic_loudness_enabled: body.enabled,
        dynamic_loudness_strength: body.strength,
        ..sumi_app::config::EngineSettingsUpdate::default()
    };
    if !update.is_empty() {
        if let Err(error) =
            crate::server::settings_handlers::commit_settings_update(&data, update).await
        {
            return error;
        }
    }
    success_response("Dynamic Loudness updated")
}

async fn get_dynamic_loudness(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().dynamic_loudness()).await {
        Ok(settings) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "dynamic_loudness": settings})),
        Err(error) => application_error_response(error),
    }
}

async fn set_noise_shaper_curve(
    data: web::Data<AppServices>,
    body: web::Json<SetNoiseShaperCurveRequest>,
) -> HttpResponse {
    let curve = match body.curve.to_ascii_lowercase().as_str() {
        "lipshitz5" => sumi_app::processor::NoiseShaperCurve::Lipshitz5,
        "fweighted9" => sumi_app::processor::NoiseShaperCurve::FWeighted9,
        "modifiede9" => sumi_app::processor::NoiseShaperCurve::ModifiedE9,
        "improvede9" => sumi_app::processor::NoiseShaperCurve::ImprovedE9,
        "tpdfonly" => sumi_app::processor::NoiseShaperCurve::TpdfOnly,
        _ => {
            return bad_request_response(format!(
                "Unknown noise shaper curve '{}'. Supported: Lipshitz5, FWeighted9, ModifiedE9, ImprovedE9, TpdfOnly",
                body.curve
            ));
        }
    };

    let update = sumi_app::config::EngineSettingsUpdate {
        noise_shaper_curve: Some(format!("{:?}", curve)),
        ..sumi_app::config::EngineSettingsUpdate::default()
    };
    if let Err(error) =
        crate::server::settings_handlers::commit_settings_update(&data, update).await
    {
        return error;
    }
    match complete(data.effects().noise_shaper()).await {
        Ok(settings) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success", "message": format!("Noise shaper curve set to {:?}", curve), "noise_shaper": settings
        })),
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

async fn configure_output_bits(
    data: web::Data<AppServices>,
    body: web::Json<SetOutputBitsRequest>,
) -> HttpResponse {
    if body.bits != 16 && body.bits != 24 && body.bits != 32 {
        return bad_request_response("Invalid bit depth. Supported: 16, 24, 32");
    }

    let update = sumi_app::config::EngineSettingsUpdate {
        output_bits: Some(body.bits),
        ..sumi_app::config::EngineSettingsUpdate::default()
    };
    if let Err(error) =
        crate::server::settings_handlers::commit_settings_update(&data, update).await
    {
        return error;
    }
    HttpResponse::Ok().json(serde_json::json!({
        "status": "success",
        "message": format!("Output bit depth set to {} bits", body.bits)
    }))
}

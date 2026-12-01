use actix_web::{web, HttpRequest, HttpResponse};

use super::types::ConfigureResamplingRequest;
use crate::server::http_requests::{
    ConfigureNormalizationRequest, ConfigureOutputRequest, ConfigureUpsamplingRequest,
    LoadIrRequest,
};
use crate::server::http_responses::{
    application_error_response, bad_request_response, complete, ApiResponse, DevicesResponse,
};
use sumi_application::application::AppServices;

pub(super) async fn list_devices(data: web::Data<AppServices>, _req: HttpRequest) -> HttpResponse {
    let devices = match complete(data.effects().devices()).await {
        Ok(devices) => devices,
        Err(error) => return application_error_response(error),
    };

    let response = DevicesResponse {
        preferred: devices.clone(),
        other: vec![],
        preferred_name: if cfg!(windows) { "WASAPI" } else { "CoreAudio" }.into(),
    };

    HttpResponse::Ok().json(ApiResponse {
        status: "success".into(),
        message: None,
        state: None,
        devices: Some(response),
    })
}

pub(super) async fn configure_output(
    data: web::Data<AppServices>,
    body: web::Json<ConfigureOutputRequest>,
) -> HttpResponse {
    let update = sumi_application::config::EngineSettingsUpdate {
        device_id: Some(body.device_id),
        exclusive_mode: body.exclusive,
        ..sumi_application::config::EngineSettingsUpdate::default()
    };
    if let Err(error) =
        crate::server::settings_handlers::commit_settings_update(&data, update).await
    {
        return error;
    }

    let state_response = match complete(data.playback().snapshot()).await {
        Ok(snapshot) => snapshot,
        Err(error) => return application_error_response(error),
    };
    HttpResponse::Ok().json(ApiResponse::success_with_state(
        "Output configured",
        state_response,
    ))
}

pub(super) async fn configure_upsampling(
    data: web::Data<AppServices>,
    body: web::Json<ConfigureUpsamplingRequest>,
) -> HttpResponse {
    const MIN_SAMPLE_RATE: u32 = 8000;
    const MAX_SAMPLE_RATE: u32 = 384000;

    if let Some(sr) = body.target_samplerate {
        if sr == 0 {
            return bad_request_response(
                "Sample rate cannot be 0. Use null to disable upsampling.",
            );
        }
        if sr < MIN_SAMPLE_RATE {
            return bad_request_response(format!(
                "Sample rate {} Hz is too low. Minimum: {} Hz.",
                sr, MIN_SAMPLE_RATE
            ));
        }
        if sr > MAX_SAMPLE_RATE {
            return bad_request_response(format!(
                "Sample rate {} Hz is too high. Maximum: {} Hz.",
                sr, MAX_SAMPLE_RATE
            ));
        }
    }

    let update = sumi_application::config::EngineSettingsUpdate {
        target_samplerate: Some(body.target_samplerate),
        ..sumi_application::config::EngineSettingsUpdate::default()
    };
    if let Err(error) =
        crate::server::settings_handlers::commit_settings_update(&data, update).await
    {
        return error;
    }

    let msg = match body.target_samplerate {
        Some(sr) => format!("Upsampling set to {} Hz", sr),
        None => "Upsampling disabled".into(),
    };

    HttpResponse::Ok().json(ApiResponse::success(&msg))
}

pub(super) async fn configure_resampling(
    data: web::Data<AppServices>,
    body: web::Json<ConfigureResamplingRequest>,
) -> HttpResponse {
    let update = sumi_application::config::EngineSettingsUpdate {
        resample_quality: body.quality.clone(),
        preemptive_resample: body.preemptive_resample,
        ..sumi_application::config::EngineSettingsUpdate::default()
    };
    if let Err(error) =
        crate::server::settings_handlers::commit_settings_update(&data, update).await
    {
        return error;
    }

    let state_response = match complete(data.playback().snapshot()).await {
        Ok(snapshot) => snapshot,
        Err(error) => return application_error_response(error),
    };
    HttpResponse::Ok().json(ApiResponse::success_with_state(
        "Resampling settings updated",
        state_response,
    ))
}

pub(super) async fn configure_normalization(
    data: web::Data<AppServices>,
    body: web::Json<ConfigureNormalizationRequest>,
) -> HttpResponse {
    let update = sumi_application::config::EngineSettingsUpdate {
        loudness_enabled: body.enabled,
        target_lufs: body.target_lufs,
        loudness_mode: body.mode.clone(),
        preamp_db: body.preamp_db,
        ..sumi_application::config::EngineSettingsUpdate::default()
    };
    if !update.is_empty() {
        if let Err(error) =
            crate::server::settings_handlers::commit_settings_update(&data, update).await
        {
            return error;
        }
    }

    let services = data;
    if let Some(gain) = body.album_gain_db {
        if let Err(error) = complete(services.effects().album_gain(gain)).await {
            return application_error_response(error);
        }
    }
    let state_response = match complete(services.playback().snapshot()).await {
        Ok(snapshot) => snapshot,
        Err(error) => return application_error_response(error),
    };
    HttpResponse::Ok().json(ApiResponse::success_with_state(
        "Normalization configured",
        state_response,
    ))
}

pub(super) async fn load_ir(
    data: web::Data<AppServices>,
    body: web::Json<LoadIrRequest>,
) -> HttpResponse {
    match complete(data.effects().load_ir(body.path.clone())).await {
        Ok(()) => HttpResponse::Ok().json(ApiResponse::success("IR loaded")),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn unload_ir(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().unload_ir()).await {
        Ok(()) => HttpResponse::Ok().json(ApiResponse::success("IR unloaded")),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_loading_status(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().loading()).await {
        Ok(loading) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "loading": loading}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_ir_status(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().ir_loaded()).await {
        Ok(loaded) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "ir": {"loaded": loaded}})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_device_config_domain(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().device_config()).await {
        Ok(config) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "device_config": config})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_dsp_configs_domain(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.effects().stored_dsp_configs()).await {
        Ok(configs) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "dsp_configs": configs})),
        Err(error) => application_error_response(error),
    }
}

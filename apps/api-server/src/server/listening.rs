//! Listening history, sessions and statistics HTTP contracts.
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use serde::Deserialize;
use sumi_application::application::AppServices;

#[derive(Deserialize)]
struct HistoryQuery {
    limit: Option<usize>,
}

async fn get_playback_history(
    data: web::Data<AppServices>,
    query: web::Query<HistoryQuery>,
) -> HttpResponse {
    match complete(data.library().history(query.limit.unwrap_or(50))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "history": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_playback_sessions(
    data: web::Data<AppServices>,
    query: web::Query<HistoryQuery>,
) -> HttpResponse {
    match complete(data.library().sessions(query.limit.unwrap_or(50))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "sessions": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_listening_summary(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().listening_summary()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "summary": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_listening_activity(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().listening_activity()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "activity": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_top_listened_tracks(
    data: web::Data<AppServices>,
    query: web::Query<HistoryQuery>,
) -> HttpResponse {
    match complete(data.library().top_tracks(query.limit.unwrap_or(6))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_recent_playback_tracks(
    data: web::Data<AppServices>,
    query: web::Query<HistoryQuery>,
) -> HttpResponse {
    match complete(data.library().recent_tracks(query.limit.unwrap_or(1000))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn clear_playback_history(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().clear_history()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "removed": value}))
        }
        Err(error) => application_error_response(error),
    }
}

crate::server::http_contracts::define_http_routes! {
    GET "/domain/playback_history" => get_playback_history,
    GET "/domain/playback_sessions" => get_playback_sessions,
    GET "/domain/listening/summary" => get_listening_summary,
    GET "/domain/listening/activity" => get_listening_activity,
    GET "/domain/listening/top_tracks" => get_top_listened_tracks,
    GET "/domain/playback_history/tracks" => get_recent_playback_tracks,
    POST "/domain/playback_history/clear" => clear_playback_history,
}

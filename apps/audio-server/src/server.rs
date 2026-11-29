//! HTTP/WebSocket Server
//!
//! REST/WebSocket surface for the standalone server binary and the benchmark
//! tooling; the desktop application calls the engine in-process instead.

use actix_cors::Cors;
use actix_web::http::header;
use actix_web::{dev::ServerHandle, middleware, web, App, HttpResponse, HttpServer};
pub use audio_runtime_paths::ENV_AUDIO_API_TOKEN;
use parking_lot::Mutex;
use std::sync::Arc;
use sumi_app::application::AppServices;

/// Local control-plane state shared by auth, WebSocket upgrade, and shutdown.
/// Domain handlers use AppServices and do not carry server lifecycle
/// fields they do not use.
pub struct ServerControlState {
    /// Per-run bearer token supplied by the server operator. Validated by
    /// the auth middleware on every HTTP route and by the WebSocket handshake.
    pub api_token: Arc<String>,
    /// Local-only graceful shutdown handle
    pub shutdown_handle: Mutex<Option<ServerHandle>>,
}

mod diagnostics;
mod effects;
pub mod http_contracts;
mod lyrics;
pub(crate) mod ncm;
pub(crate) mod online_settings;
pub(crate) mod playback;
mod request_trace;
mod request_types;
pub(crate) mod settings_handlers;
mod webdav_handlers;
pub(crate) mod ws_events;
pub(crate) mod ws_handlers;

pub mod auth;

pub(crate) use request_types::*;

// ============ Route Handlers ============

async fn shutdown_server(control: web::Data<Arc<ServerControlState>>) -> HttpResponse {
    let handle = control.shutdown_handle.lock().clone();
    if let Some(handle) = handle {
        actix_web::rt::spawn(async move {
            handle.stop(true).await;
        });
        HttpResponse::Ok().json(serde_json::json!({ "status": "shutting_down" }))
    } else {
        HttpResponse::ServiceUnavailable()
            .json(serde_json::json!({ "status": "shutdown_handle_unavailable" }))
    }
}

// ============ Server Entry Point ============

pub async fn run_server(
    port: u16,
    options: sumi_app::application::AppOptions,
) -> std::io::Result<()> {
    let api_token = std::env::var(ENV_AUDIO_API_TOKEN).unwrap_or_default();
    if api_token.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{} is not set. The optional server requires a per-run bearer token. \
                 Set the env var before launch.",
                ENV_AUDIO_API_TOKEN
            ),
        ));
    }
    let api_token = Arc::new(api_token);
    let allowed_origins = options.limits.allowed_origins.clone();
    let (application, services) =
        tokio::task::spawn_blocking(move || sumi_app::application::AppRuntime::start(options))
            .await
            .map_err(|error| std::io::Error::other(format!("Application startup join: {error}")))?
            .map_err(|error| std::io::Error::other(error.to_string()))?;
    let server_result = serve(port, services, allowed_origins, api_token).await;
    let shutdown_result = tokio::task::spawn_blocking(move || application.shutdown())
        .await
        .map_err(|error| std::io::Error::other(format!("Application shutdown join: {error}")))?
        .map_err(|error| std::io::Error::other(error.to_string()));
    if let Err(error) = &shutdown_result {
        log::error!("Application shutdown failed: {error}");
    }
    server_result.and(shutdown_result)
}

async fn serve(
    port: u16,
    state: AppServices,
    allowed_origins: Vec<String>,
    api_token: Arc<String>,
) -> std::io::Result<()> {
    let server_control = Arc::new(ServerControlState {
        api_token: Arc::clone(&api_token),
        shutdown_handle: Mutex::new(None),
    });

    log::info!("Starting Audio Engine on http://127.0.0.1:{}", port);
    log::info!("Allowed UI origins: {}", allowed_origins.join(", "));
    let cors_wildcard_origin = allowed_origins.iter().any(|origin| origin == "*");
    if cors_wildcard_origin {
        log::warn!(
            "Allowed origins contain \"*\" (match-any); disabling CORS credential support \
             to avoid credentialed responses for arbitrary origins"
        );
    }
    log::info!(
        "Bearer auth enabled (token length={}, env={})",
        api_token.len(),
        ENV_AUDIO_API_TOKEN
    );
    let server_state = state;
    let server_control_state = Arc::clone(&server_control);
    let cors_allowed_origins = allowed_origins.clone();
    let auth_token = Arc::clone(&api_token);
    let request_trace = request_trace::RequestTrace::new();
    let server = HttpServer::new(move || {
        let allowed_origins = cors_allowed_origins.clone();
        // Default Logger format, except the raw request line (`%r`) is replaced by a
        // redacted method + path + version: `?token=<secret>` (used by cover-art
        // `<img>` URLs) must never be persisted into log files.
        let access_log = middleware::Logger::new(
            "%a \"%{request_line}xi\" %s %b %{request_id}xi \"%{Referer}i\" \"%{User-Agent}i\" %T",
        )
        .custom_request_replace("request_line", |req| {
            format!(
                "{} {} {:?}",
                req.method(),
                auth::redacted_path_and_query(req.uri()),
                req.version()
            )
        })
        .custom_request_replace("request_id", |req| {
            request_trace::request_id(req.request()).unwrap_or_else(|| "-".to_owned())
        });
        let cors = Cors::default()
            .allowed_origin_fn(move |origin, _request_head| {
                origin
                    .to_str()
                    .map(|value| {
                        allowed_origins
                            .iter()
                            .any(|allowed| allowed == "*" || allowed.eq_ignore_ascii_case(value))
                    })
                    .unwrap_or(false)
            })
            .allowed_methods(vec!["GET", "POST", "PATCH", "DELETE", "OPTIONS"])
            .allowed_headers(vec![
                header::CONTENT_TYPE,
                header::AUTHORIZATION,
                header::COOKIE,
            ])
            .expose_headers(vec![
                header::SET_COOKIE,
                header::HeaderName::from_static("x-request-id"),
            ])
            .max_age(3600);
        // A "*" allowlist entry matches every origin; combining that with
        // credential support would hand credentialed responses to any site.
        let cors = if cors_wildcard_origin {
            cors
        } else {
            cors.supports_credentials()
        };
        App::new()
            .app_data(web::Data::new(server_state.clone()))
            .app_data(web::Data::new(Arc::clone(&server_control_state)))
            // RequestTrace is outermost: access logging sees its request extension,
            // and auth/CORS short-circuits still receive the response header.
            .wrap(auth::BearerAuth::new(Arc::clone(&auth_token)))
            .wrap(access_log)
            .wrap(cors)
            .wrap(request_trace.clone())
            .configure(http_contracts::configure_routes)
    })
    .bind(("127.0.0.1", port))?
    .shutdown_timeout(5)
    .run();

    {
        let mut shutdown_handle = server_control.shutdown_handle.lock();
        *shutdown_handle = Some(server.handle());
    }

    // Ready means the listener has actually bound.
    println!("RUST_AUDIO_ENGINE_READY");
    server.await
}

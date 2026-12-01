//! WebSocket authentication and HTTP upgrade. Connection work is owned by session.
mod events;
mod session;
mod telemetry;

use super::auth::{bearer_header, constant_time_eq, query_token};
use super::http_responses::unauthorized_response;
use super::ServerControlState;
use actix_web::http::header;
use actix_web::{web, HttpRequest, HttpResponse};
use std::sync::Arc;
use sumi_application::application::AppServices;

#[derive(Default, serde::Deserialize)]
struct Subscription {
    #[serde(default)]
    spectrum: bool,
}

crate::server::http_contracts::define_http_routes! {
    GET "/ws" => websocket,
}

/// Validate the per-run bearer token presented during a WebSocket upgrade.
///
/// Browsers cannot attach `Authorization` headers to WebSocket handshakes, so we
/// accept any of:
/// 1. `Authorization: Bearer <token>` (programmatic / non-browser clients)
/// 2. `Sec-WebSocket-Protocol: bearer.<token>` (browser-friendly subprotocol)
/// 3. `?token=<token>` query parameter (last-resort fallback)
///
/// Returns the matched subprotocol entry (so the server can echo it back) when
/// authentication came from `Sec-WebSocket-Protocol`, or `None` otherwise.
fn authenticate_ws(req: &HttpRequest, expected: &str) -> Result<Option<String>, ()> {
    if let Some(provided) = bearer_header(req.headers().get(header::AUTHORIZATION)) {
        if constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
            return Ok(None);
        }
    }
    if let Some(protocols) = req
        .headers()
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|h| h.to_str().ok())
    {
        for entry in protocols.split(',') {
            let trimmed = entry.trim();
            if let Some(provided) = trimmed.strip_prefix("bearer.") {
                if constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
                    return Ok(Some(trimmed.to_string()));
                }
            }
        }
    }
    if let Some(provided) = query_token(req.uri().query()) {
        if constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
            return Ok(None);
        }
    }
    Err(())
}

async fn websocket(
    req: HttpRequest,
    stream: web::Payload,
    data: web::Data<AppServices>,
    control: web::Data<Arc<ServerControlState>>,
) -> Result<HttpResponse, actix_web::Error> {
    let chosen_protocol = match authenticate_ws(&req, &control.api_token) {
        Ok(protocol) => protocol,
        Err(_) => return Ok(unauthorized_response("unauthorized")),
    };
    let subscription = web::Query::<Subscription>::from_query(req.query_string())
        .map_err(actix_web::error::ErrorBadRequest)?
        .into_inner();
    let connection = session::Connection::new(data.get_ref().clone(), subscription.spectrum)
        .map_err(actix_web::error::ErrorServiceUnavailable)?;
    let (mut response, session, incoming) = actix_ws::handle(&req, stream)?;
    if let Some(protocol) = chosen_protocol {
        let value =
            header::HeaderValue::from_str(&protocol).map_err(actix_web::error::ErrorBadRequest)?;
        response
            .headers_mut()
            .insert(header::SEC_WEBSOCKET_PROTOCOL, value);
    }
    actix_rt::spawn(connection.run(session, incoming));
    Ok(response)
}

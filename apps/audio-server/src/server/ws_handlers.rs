use actix_web::http::header;
use actix_web::{web, HttpRequest, HttpResponse};
use actix_ws::{self, Message};
use lyne_app::application::AppServices;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, oneshot};
use tokio::time::interval;

use super::auth::{bearer_header, constant_time_eq, query_token};
use super::request_types::unauthorized_response;
use super::ws_events;
use super::ServerControlState;

use lyne_app::application::diagnostics::{
    WS_IDLE_AFTER_TICKS, WS_IDLE_SLEEP_MS, WS_TICK_INTERVAL_MS,
};
use lyne_app::application::messages::Event;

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
    let expected_token = Arc::clone(&control.api_token);
    let chosen_protocol = match authenticate_ws(&req, &expected_token) {
        Ok(protocol) => protocol,
        Err(_) => {
            log::warn!("WebSocket upgrade rejected: missing or invalid bearer token");
            return Ok(unauthorized_response("unauthorized"));
        }
    };

    let subscription = web::Query::<Subscription>::from_query(req.query_string())
        .map_err(actix_web::error::ErrorBadRequest)?
        .into_inner();

    let (mut response, mut session, mut msg_stream) = actix_ws::handle(&req, stream)?;

    if let Some(protocol) = chosen_protocol {
        if let Ok(value) = actix_web::http::header::HeaderValue::from_str(&protocol) {
            response
                .headers_mut()
                .insert(header::SEC_WEBSOCKET_PROTOCOL, value);
        }
    }

    let monitor = data
        .playback()
        .monitor()
        .map_err(actix_web::error::ErrorServiceUnavailable)?;
    let mut event_rx = data
        .playback()
        .events()
        .map_err(actix_web::error::ErrorServiceUnavailable)?;
    let settings = data
        .settings()
        .subscribe()
        .map_err(actix_web::error::ErrorServiceUnavailable)?;
    let initial_settings = settings.borrow().clone();
    let (close_tx, mut close_rx) = oneshot::channel::<()>();

    let mut session_for_recv = session.clone();
    actix_rt::spawn(async move {
        while let Some(Ok(msg)) = msg_stream.recv().await {
            match msg {
                Message::Close(_) => {
                    let _ = session_for_recv.close(None).await;
                    let _ = close_tx.send(());
                    return;
                }
                Message::Ping(bytes) => {
                    let _ = session_for_recv.pong(&bytes).await;
                }
                Message::Text(_) | Message::Binary(_) => {}
                _ => {}
            }
        }
    });

    actix_rt::spawn(async move {
        if session
            .text(ws_events::audio_settings_changed(&initial_settings).to_string())
            .await
            .is_err()
        {
            return;
        }
        let mut timer = interval(Duration::from_millis(WS_TICK_INTERVAL_MS));
        let mut last_spectrum: Vec<f32> = Vec::new();
        let mut idle_ticks: u32 = 0;
        let mut last_load_progress: u64 = 0;
        let mut last_preload_sent = false;

        loop {
            tokio::select! {
                _ = &mut close_rx => {
                    break;
                }
                event = event_rx.recv() => {
                    match event {
                        Ok(payload) => {
                            let position = matches!(payload, Event::Position { .. });
                            if handle_broadcast_ws_event(&mut session, payload, &mut last_preload_sent).await.is_err() {
                                break;
                            }
                            if position {
                                monitor.record_websocket_delivery(false);
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            log::warn!("WebSocket client skipped {} backend event(s)", skipped);
                            let snapshot = settings.borrow().clone();
                            if session.text(ws_events::audio_settings_changed(&snapshot).to_string()).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = timer.tick() => {
                    let Ok(telemetry) = monitor.read(subscription.spectrum) else { break; };
                    let is_playing = telemetry.playing;
                    let is_loading = telemetry.loading;
                    if is_loading {
                        let progress = telemetry.load_progress;
                        if progress != last_load_progress {
                            last_load_progress = progress;
                            let msg = ws_events::loading_progress(progress);
                            if session.text(msg.to_string()).await.is_err() {
                                break;
                            }
                        }
                    }

                    if !is_playing && !is_loading {
                        idle_ticks += 1;
                        if idle_ticks > WS_IDLE_AFTER_TICKS {
                            tokio::time::sleep(Duration::from_millis(WS_IDLE_SLEEP_MS)).await;
                            continue;
                        }
                    } else {
                        idle_ticks = 0;
                    }

                    let needs_preload_now = telemetry.needs_preload;
                    if needs_preload_now && !last_preload_sent {
                        let msg = ws_events::needs_preload(telemetry.remaining_secs);
                        if session.text(msg.to_string()).await.is_err() {
                            break;
                        }
                        last_preload_sent = true;
                    }
                    if !needs_preload_now && last_preload_sent {
                        last_preload_sent = false;
                    }

                    if !subscription.spectrum {
                        continue;
                    }
                    let Some(spectrum) = telemetry.spectrum else { continue; };
                    let spectrum = spectrum.data.as_slice();
                    if spectrum == last_spectrum.as_slice() && !is_playing {
                        continue;
                    }
                    last_spectrum.clear();
                    last_spectrum.extend_from_slice(spectrum);

                    let msg = ws_events::spectrum_data(spectrum);

                    if session.text(msg.to_string()).await.is_err() {
                        break;
                    }
                    monitor.record_websocket_delivery(true);
                }
            }
        }
    });

    Ok(response)
}

async fn handle_broadcast_ws_event(
    session: &mut actix_ws::Session,
    payload: Event,
    last_preload_sent: &mut bool,
) -> Result<(), ()> {
    if matches!(payload, Event::PreloadReset) {
        *last_preload_sent = false;
        return Ok(());
    }
    let Some(payload) = ws_events::from_application(&payload) else {
        return Ok(());
    };
    session.text(payload.to_string()).await.map_err(|_| ())
}

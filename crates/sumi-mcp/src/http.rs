use super::tools::Tools;
use anyhow::Result;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{body::Incoming, service::service_fn, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use rmcp::transport::streamable_http_server::{
    session::never::NeverSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use std::{convert::Infallible, net::TcpListener, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const MAX_CONNECTIONS: usize = 8;
const MAX_BODY: usize = 64 * 1024;
const MAX_RESULT: usize = 256 * 1024;
type Endpoint = StreamableHttpService<Tools, NeverSessionManager>;

pub(super) async fn serve(
    listener: TcpListener,
    tools: Tools,
    key: String,
    stop: CancellationToken,
) -> Result<()> {
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let mut config = StreamableHttpServerConfig::default();
    config.legacy_session_mode = false;
    config.json_response = true;
    config.sse_keep_alive = None;
    config.sse_retry = None;
    config.max_request_body_bytes = MAX_BODY;
    config.allowed_hosts = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    config.allowed_origins = vec![
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
    ];
    config.cancellation_token = stop.child_token();
    let work = tools.work.clone();
    let endpoint = StreamableHttpService::new(
        move || Ok(tools.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let key: Arc<str> = key.into();
    let mut connections = JoinSet::new();
    let accept_result = loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break Ok(()),
            Some(_) = connections.join_next(), if !connections.is_empty() => {},
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                let (socket, peer) = match accepted {
                    Ok(accepted) => accepted,
                    Err(error) => break Err(error.into()),
                };
                if !peer.ip().is_loopback() { continue; }
                let endpoint = endpoint.clone();
                let key = key.clone();
                connections.spawn(async move {
                    let service = service_fn(move |request| handle(request, endpoint.clone(), key.clone()));
                    // No indefinite idle connections or per-client replay/session storage.
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder.keep_alive(false).max_buf_size(16 * 1024)
                        .timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(5));
                    match tokio::time::timeout(
                        Duration::from_secs(15),
                        builder.serve_connection(TokioIo::new(socket), service),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => log::debug!("MCP connection closed: {error}"),
                        Err(_) => log::debug!("MCP connection reached its time limit"),
                    }
                });
            }
        }
    };
    stop.cancel();
    drop(listener);
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    let mut work = std::mem::take(
        &mut *work
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP work unavailable"))?,
    );
    let mut result = accept_result;
    while let Some(completed) = work.join_next().await {
        if let Err(error) = completed {
            result = Err(error.into());
        }
    }
    result
}

fn reply(status: StatusCode, message: &'static str) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from_static(message.as_bytes())));
    *response.status_mut() = status;
    response
}
async fn handle(
    request: Request<Incoming>,
    endpoint: Endpoint,
    key: Arc<str>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    if request.uri().path() != "/mcp" || request.uri().query().is_some() {
        return Ok(reply(StatusCode::NOT_FOUND, "Not found"));
    }
    let mut keys = request.headers().get_all("x-mcp-key").iter();
    let authenticated = keys
        .next()
        .is_some_and(|value| bool::from(value.as_bytes().ct_eq(key.as_bytes())));
    if !authenticated || keys.next().is_some() {
        return Ok(reply(StatusCode::UNAUTHORIZED, "MCP access key required"));
    }
    // A stateless endpoint cannot resume a previous session.
    if request.headers().contains_key("mcp-session-id") {
        return Ok(reply(
            StatusCode::BAD_REQUEST,
            "This endpoint is stateless; omit Mcp-Session-Id",
        ));
    }
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        let response = endpoint.handle(request).await;
        let (parts, body) = response.into_parts();
        let bytes = Limited::new(body, MAX_RESULT)
            .collect()
            .await
            .map_err(|_| ())?
            .to_bytes();
        Ok::<_, ()>(Response::from_parts(parts, Full::new(bytes)))
    })
    .await;
    Ok(match result {
        Ok(Ok(response)) => response,
        Ok(Err(())) => reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            "MCP response limit exceeded",
        ),
        Err(_) => reply(
            StatusCode::GATEWAY_TIMEOUT,
            "Operation completion unknown; query state before retrying a write",
        ),
    })
}

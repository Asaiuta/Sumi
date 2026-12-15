//! Jellyfin API adapter and opaque playback-session models.
//!
//! The adapter owns bearer tokens and per-playback identifiers. Public models
//! intentionally do not implement Serialize; diagnostics redact session data.

use rand::{RngCore, rngs::OsRng};
use reqwest::{
    Client, Method, Url,
    header::{HeaderName, HeaderValue},
};
use serde::Serialize;
use serde_json::Value;
use std::{fmt, time::Duration};
use tokio::time::timeout;

const CLIENT_NAME: &str = "Sumi";
const DEVICE_NAME: &str = "Sumi Desktop";
const DEVICE_ID: &str = "sumi-desktop";
const CLIENT_VERSION: &str = "0.1";
const MAX_ENDPOINT_BYTES: usize = 2_048;
const MAX_USERNAME_BYTES: usize = 256;
const MAX_PASSWORD_BYTES: usize = 4_096;
const MAX_ID_BYTES: usize = 256;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JellyfinError {
    InvalidEndpoint,
    InvalidInput,
    InvalidCredentials,
    ClientBuild,
    Transport,
    HttpStatus(u16),
    ResponseTooLarge,
    InvalidResponse,
    ServerRejected,
    RandomUnavailable,
    InvalidSession,
}

impl fmt::Debug for JellyfinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HttpStatus(status) => f
                .debug_tuple("JellyfinError::HttpStatus")
                .field(status)
                .finish(),
            Self::InvalidEndpoint => f.write_str("JellyfinError::InvalidEndpoint"),
            Self::InvalidInput => f.write_str("JellyfinError::InvalidInput"),
            Self::InvalidCredentials => f.write_str("JellyfinError::InvalidCredentials"),
            Self::ClientBuild => f.write_str("JellyfinError::ClientBuild"),
            Self::Transport => f.write_str("JellyfinError::Transport"),
            Self::ResponseTooLarge => f.write_str("JellyfinError::ResponseTooLarge"),
            Self::InvalidResponse => f.write_str("JellyfinError::InvalidResponse"),
            Self::ServerRejected => f.write_str("JellyfinError::ServerRejected"),
            Self::RandomUnavailable => f.write_str("JellyfinError::RandomUnavailable"),
            Self::InvalidSession => f.write_str("JellyfinError::InvalidSession"),
        }
    }
}

impl fmt::Display for JellyfinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidEndpoint => "Invalid Jellyfin endpoint",
            Self::InvalidInput => "Invalid Jellyfin request input",
            Self::InvalidCredentials => "Invalid Jellyfin credentials",
            Self::ClientBuild => "Could not build Jellyfin HTTP client",
            Self::Transport => "Jellyfin request failed",
            Self::HttpStatus(_) => "Jellyfin server returned an HTTP error",
            Self::ResponseTooLarge => "Jellyfin response exceeded its size limit",
            Self::InvalidResponse => "Invalid Jellyfin response",
            Self::ServerRejected => "Jellyfin server rejected the request",
            Self::RandomUnavailable => "Could not create a playback session identifier",
            Self::InvalidSession => "Jellyfin session belongs to a different server revision",
        })
    }
}

impl std::error::Error for JellyfinError {}

/// Opaque Jellyfin access token. It is never serialized and Debug is redacted.
#[derive(Clone)]
struct AccessToken(String);

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken([REDACTED])")
    }
}

/// Authenticated server identity bound to one persisted configuration revision.
#[derive(Clone)]
pub struct JellyfinSession {
    token: AccessToken,
    user_id: String,
    server_id: String,
    revision: u64,
}

impl JellyfinSession {
    pub fn user_id(&self) -> &str {
        &self.user_id
    }
    pub fn server_id(&self) -> &str {
        &self.server_id
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn stream_authentication(
        &self,
    ) -> Result<crate::decoder::HttpRequestAuth, JellyfinError> {
        crate::decoder::HttpRequestAuth::header("X-Emby-Token", &self.token.0)
            .map_err(|_| JellyfinError::InvalidCredentials)
    }
}

impl fmt::Debug for JellyfinSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JellyfinSession")
            .field("token", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("server_id", &self.server_id)
            .field("revision", &self.revision)
            .finish()
    }
}

/// Opaque play occurrence. The `PlaySessionId` and token stay process-local.
#[derive(Clone)]
pub struct JellyfinPlaybackSession {
    token: AccessToken,
    user_id: String,
    item_id: String,
    play_session_id: String,
    server_id: String,
    revision: u64,
}

impl JellyfinPlaybackSession {
    pub fn item_id(&self) -> &str {
        &self.item_id
    }
    pub fn server_id(&self) -> &str {
        &self.server_id
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn user_id(&self) -> &str {
        &self.user_id
    }
}

impl fmt::Debug for JellyfinPlaybackSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JellyfinPlaybackSession")
            .field("token", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("item_id", &self.item_id)
            .field("play_session_id", &"[REDACTED]")
            .field("server_id", &self.server_id)
            .field("revision", &self.revision)
            .finish()
    }
}

/// Validated position update. Not serializable, so raw tokens and URLs cannot
/// accidentally enter config, queue or backup JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JellyfinPlaybackTick {
    position_ticks: u64,
    paused: bool,
}

impl JellyfinPlaybackTick {
    pub fn new(position_ticks: u64, paused: bool) -> Self {
        Self {
            position_ticks,
            paused,
        }
    }
    pub fn position_ticks(&self) -> u64 {
        self.position_ticks
    }
    pub fn is_paused(&self) -> bool {
        self.paused
    }
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct AuthenticateRequest<'a> {
    username: &'a str,
    pw: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct PlaybackStartRequest<'a> {
    item_id: &'a str,
    play_session_id: &'a str,
    can_seek: bool,
    position_ticks: u64,
    is_paused: bool,
    is_muted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct PlaybackTickRequest<'a> {
    item_id: &'a str,
    play_session_id: &'a str,
    position_ticks: u64,
    is_paused: bool,
    is_muted: bool,
}

pub struct JellyfinApi {
    client: Client,
    base_url: Url,
    server_id: String,
    revision: u64,
}

impl fmt::Debug for JellyfinApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JellyfinApi")
            .field("base_url", &self.base_url.origin().ascii_serialization())
            .field("server_id", &self.server_id)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

impl JellyfinApi {
    pub fn new(base_url: &str, server_id: &str, revision: u64) -> Result<Self, JellyfinError> {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| JellyfinError::ClientBuild)?;
        Self::with_client(base_url, server_id, revision, client)
    }

    pub fn with_client(
        base_url: &str,
        server_id: &str,
        revision: u64,
        client: Client,
    ) -> Result<Self, JellyfinError> {
        let base_url = parse_base_url(base_url)?;
        validate_field(server_id, MAX_ID_BYTES)?;
        if revision == 0 {
            return Err(JellyfinError::InvalidInput);
        }
        Ok(Self {
            client,
            base_url,
            server_id: server_id.to_owned(),
            revision,
        })
    }

    pub async fn authenticate(
        &self,
        username: &str,
        password: &str,
    ) -> Result<JellyfinSession, JellyfinError> {
        validate_field(username, MAX_USERNAME_BYTES)
            .map_err(|_| JellyfinError::InvalidCredentials)?;
        validate_field(password, MAX_PASSWORD_BYTES)
            .map_err(|_| JellyfinError::InvalidCredentials)?;
        let url = self.endpoint(&["Users", "AuthenticateByName"])?;
        let auth = HeaderValue::from_str(&format!(
            "MediaBrowser Client=\"{CLIENT_NAME}\", Device=\"{DEVICE_NAME}\", DeviceId=\"{DEVICE_ID}\", Version=\"{CLIENT_VERSION}\""
        )).map_err(|_| JellyfinError::InvalidInput)?;
        let response = self
            .send_json(Method::POST, url)
            .header("X-Emby-Authorization", auth)
            .json(&AuthenticateRequest {
                username,
                pw: password,
            })
            .send()
            .await
            .map_err(|_| JellyfinError::Transport)?;
        let value = parse_json_response(response).await?;
        let token = value
            .get("AccessToken")
            .and_then(Value::as_str)
            .filter(|v| validate_field(v, 16 * 1024).is_ok())
            .ok_or(JellyfinError::InvalidResponse)?;
        let user = value
            .get("User")
            .and_then(Value::as_object)
            .ok_or(JellyfinError::InvalidResponse)?;
        let user_id = user
            .get("Id")
            .and_then(Value::as_str)
            .filter(|v| validate_field(v, MAX_ID_BYTES).is_ok())
            .ok_or(JellyfinError::InvalidResponse)?;
        let server_id = value
            .get("ServerId")
            .and_then(Value::as_str)
            .filter(|v| validate_field(v, MAX_ID_BYTES).is_ok())
            .unwrap_or(&self.server_id);
        Ok(JellyfinSession {
            token: AccessToken(token.to_owned()),
            user_id: user_id.to_owned(),
            server_id: server_id.to_owned(),
            revision: self.revision,
        })
    }

    pub(crate) fn stream_url(&self, item_id: &str) -> Result<Url, JellyfinError> {
        validate_field(item_id, MAX_ID_BYTES)?;
        self.endpoint(&["Audio", item_id, "stream"])
    }

    pub async fn start_playback(
        &self,
        session: &JellyfinSession,
        item_id: &str,
        position_ticks: u64,
    ) -> Result<JellyfinPlaybackSession, JellyfinError> {
        self.validate_session(session)?;
        validate_field(item_id, MAX_ID_BYTES)?;
        let play_session_id = random_id()?;
        let url = self.endpoint(&["Sessions", "Playing"])?;
        let body = PlaybackStartRequest {
            item_id,
            play_session_id: &play_session_id,
            can_seek: true,
            position_ticks,
            is_paused: false,
            is_muted: false,
        };
        self.send_session_json(session, Method::POST, url, &body)
            .await?;
        Ok(JellyfinPlaybackSession {
            token: session.token.clone(),
            user_id: session.user_id.clone(),
            item_id: item_id.to_owned(),
            play_session_id,
            server_id: session.server_id.clone(),
            revision: session.revision,
        })
    }

    pub async fn report_progress(
        &self,
        session: &JellyfinPlaybackSession,
        tick: JellyfinPlaybackTick,
    ) -> Result<(), JellyfinError> {
        self.validate_playback_session(session)?;
        let url = self.endpoint(&["Sessions", "Playing", "Progress"])?;
        let body = PlaybackTickRequest {
            item_id: &session.item_id,
            play_session_id: &session.play_session_id,
            position_ticks: tick.position_ticks,
            is_paused: tick.paused,
            is_muted: false,
        };
        self.send_session_json(
            &JellyfinSession {
                token: session.token.clone(),
                user_id: session.user_id.clone(),
                server_id: session.server_id.clone(),
                revision: session.revision,
            },
            Method::POST,
            url,
            &body,
        )
        .await
    }

    pub async fn stop_playback(
        &self,
        session: &JellyfinPlaybackSession,
        tick: JellyfinPlaybackTick,
    ) -> Result<(), JellyfinError> {
        self.validate_playback_session(session)?;
        let url = self.endpoint(&["Sessions", "Playing", "Stopped"])?;
        let body = PlaybackTickRequest {
            item_id: &session.item_id,
            play_session_id: &session.play_session_id,
            position_ticks: tick.position_ticks,
            is_paused: tick.paused,
            is_muted: false,
        };
        self.send_session_json(
            &JellyfinSession {
                token: session.token.clone(),
                user_id: session.user_id.clone(),
                server_id: session.server_id.clone(),
                revision: session.revision,
            },
            Method::POST,
            url,
            &body,
        )
        .await
    }

    fn validate_session(&self, session: &JellyfinSession) -> Result<(), JellyfinError> {
        if session.server_id != self.server_id || session.revision != self.revision {
            Err(JellyfinError::InvalidSession)
        } else {
            Ok(())
        }
    }

    fn validate_playback_session(
        &self,
        session: &JellyfinPlaybackSession,
    ) -> Result<(), JellyfinError> {
        if session.server_id != self.server_id || session.revision != self.revision {
            Err(JellyfinError::InvalidSession)
        } else {
            Ok(())
        }
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url, JellyfinError> {
        let mut url = self.base_url.clone();
        let mut path = url
            .path_segments_mut()
            .map_err(|_| JellyfinError::InvalidEndpoint)?;
        path.pop_if_empty();
        for segment in segments {
            path.push(segment);
        }
        drop(path);
        Ok(url)
    }

    fn send_json(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        self.client
            .request(method, url)
            .timeout(REQUEST_TIMEOUT)
            .header("X-Emby-Authorization", media_browser_header())
    }

    async fn send_session_json<T: Serialize>(
        &self,
        session: &JellyfinSession,
        method: Method,
        url: Url,
        body: &T,
    ) -> Result<(), JellyfinError> {
        let token = HeaderValue::from_str(&session.token.0)
            .map_err(|_| JellyfinError::InvalidCredentials)?;
        let response = timeout(
            REQUEST_TIMEOUT,
            self.client
                .request(method, url)
                .timeout(REQUEST_TIMEOUT)
                .header(HeaderName::from_static("x-emby-token"), token)
                .header("X-Emby-Authorization", media_browser_header())
                .json(body)
                .send(),
        )
        .await
        .map_err(|_| JellyfinError::Transport)?
        .map_err(|_| JellyfinError::Transport)?;
        consume_success(response).await
    }
}

fn media_browser_header() -> HeaderValue {
    HeaderValue::from_static(
        "MediaBrowser Client=\"Sumi\", Device=\"Sumi Desktop\", DeviceId=\"sumi-desktop\", Version=\"0.1\"",
    )
}

fn parse_base_url(raw: &str) -> Result<Url, JellyfinError> {
    if raw.len() > MAX_ENDPOINT_BYTES || raw.contains(['?', '#', '\\']) {
        return Err(JellyfinError::InvalidEndpoint);
    }
    let mut url = Url::parse(raw).map_err(|_| JellyfinError::InvalidEndpoint)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(JellyfinError::InvalidEndpoint);
    }
    let path = url.path().to_owned();
    if path
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(JellyfinError::InvalidEndpoint);
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path().trim_end_matches('/')));
    }
    Ok(url)
}

fn validate_field(value: &str, max: usize) -> Result<(), JellyfinError> {
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        Err(JellyfinError::InvalidInput)
    } else {
        Ok(())
    }
}

fn random_id() -> Result<String, JellyfinError> {
    let mut bytes = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| JellyfinError::RandomUnavailable)?;
    Ok(hex::encode(bytes))
}

async fn parse_json_response(response: reqwest::Response) -> Result<Value, JellyfinError> {
    let status = response.status();
    let body = read_bounded(response).await?;
    if !status.is_success() {
        return Err(JellyfinError::HttpStatus(status.as_u16()));
    }
    serde_json::from_slice(&body).map_err(|_| JellyfinError::InvalidResponse)
}

async fn consume_success(response: reqwest::Response) -> Result<(), JellyfinError> {
    let status = response.status();
    let _ = read_bounded(response).await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(JellyfinError::HttpStatus(status.as_u16()))
    }
}

async fn read_bounded(mut response: reqwest::Response) -> Result<Vec<u8>, JellyfinError> {
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
    {
        return Err(JellyfinError::ResponseTooLarge);
    }
    let mut bytes = Vec::new();
    loop {
        let chunk = timeout(REQUEST_TIMEOUT, response.chunk())
            .await
            .map_err(|_| JellyfinError::Transport)?
            .map_err(|_| JellyfinError::Transport)?;
        let Some(chunk) = chunk else { break };
        if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(bytes.len()) {
            return Err(JellyfinError::ResponseTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    fn fixture(responses: Vec<(u16, String)>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let n = socket.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..n]);
                    if request.windows(4).any(|w| w == b"\r\n\r\n") {
                        let headers_end =
                            request.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                        let headers =
                            String::from_utf8_lossy(&request[..headers_end]).to_ascii_lowercase();
                        let content_length = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if request.len() >= headers_end + content_length {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8_lossy(&request).into_owned());
                let status_text = if status == 200 { "OK" } else { "Error" };
                write!(socket, "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                socket.write_all(body.as_bytes()).unwrap();
            }
            requests
        });
        (format!("http://{address}/jellyfin/"), handle)
    }

    fn client(url: &str) -> JellyfinApi {
        JellyfinApi::with_client(
            url,
            "srv-1",
            4,
            Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn login_and_playback_ticks_use_distinct_endpoints_and_redacted_models() {
        let (url, server) = fixture(vec![
            (
                200,
                r#"{"AccessToken":"access-secret","ServerId":"srv-1","User":{"Id":"user"}}"#.into(),
            ),
            (204, String::new()),
            (204, String::new()),
            (204, String::new()),
        ]);
        let api = client(&url);
        let session = api.authenticate("alice", "password-secret").await.unwrap();
        assert!(!format!("{session:?}").contains("access-secret"));
        assert_eq!(session.revision(), 4);
        let playback = api.start_playback(&session, "item-7", 42).await.unwrap();
        let rendered = format!("{playback:?}");
        assert!(!rendered.contains("access-secret"));
        let tick = JellyfinPlaybackTick::new(1234, false);
        api.report_progress(&playback, tick).await.unwrap();
        api.stop_playback(&playback, JellyfinPlaybackTick::new(2000, true))
            .await
            .unwrap();
        let requests = server.join().unwrap();
        assert!(requests[0].contains("/jellyfin/Users/AuthenticateByName"));
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("x-emby-authorization: mediabrowser")
        );
        assert!(requests[0].contains("password-secret"));
        assert!(requests[1].contains("/jellyfin/Sessions/Playing "));
        assert!(
            requests[1]
                .to_ascii_lowercase()
                .contains("x-emby-token: access-secret")
        );
        assert!(requests[2].contains("/jellyfin/Sessions/Playing/Progress"));
        assert!(requests[3].contains("/jellyfin/Sessions/Playing/Stopped"));
    }

    #[tokio::test]
    async fn session_revision_mismatch_fails_before_network() {
        let (url, server) = fixture(vec![(
            200,
            r#"{"AccessToken":"token","ServerId":"srv","User":{"Id":"u"}}"#.into(),
        )]);
        let api = client(&url);
        let session = api.authenticate("u", "p").await.unwrap();
        let newer = JellyfinApi::with_client(&url, "srv-1", 5, Client::new()).unwrap();
        assert!(matches!(
            newer.start_playback(&session, "item", 0).await,
            Err(JellyfinError::InvalidSession)
        ));
        let _ = server.join().unwrap();
    }

    #[tokio::test]
    async fn response_body_is_bounded() {
        let huge = "oversized-jellyfin-body".repeat(MAX_RESPONSE_BYTES / 16 + 1);
        let (url, server) = fixture(vec![(200, huge)]);
        let error = client(&url).authenticate("u", "p").await.unwrap_err();
        assert_eq!(error, JellyfinError::ResponseTooLarge);
        assert!(!error.to_string().contains("oversized-jellyfin-body"));
        let _ = server.join().unwrap();
    }
}

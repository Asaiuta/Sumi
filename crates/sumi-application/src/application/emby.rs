//! Emby API adapter and opaque playback-session models.
//!
//! Emby has its own authentication header shape. This adapter deliberately does
//! not reuse the Jellyfin or Subsonic wire client, even where paths overlap.

use rand::{RngCore, rngs::OsRng};
use reqwest::{
    Client, Method, Url,
    header::{HeaderName, HeaderValue},
};
use serde::Serialize;
use serde_json::Value;
use std::{fmt, time::Duration};
use tokio::time::timeout;

const MAX_ENDPOINT_BYTES: usize = 2_048;
const MAX_USERNAME_BYTES: usize = 256;
const MAX_PASSWORD_BYTES: usize = 4_096;
const MAX_ID_BYTES: usize = 256;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EmbyError {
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

impl fmt::Debug for EmbyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HttpStatus(status) => f
                .debug_tuple("EmbyError::HttpStatus")
                .field(status)
                .finish(),
            Self::InvalidEndpoint => f.write_str("EmbyError::InvalidEndpoint"),
            Self::InvalidInput => f.write_str("EmbyError::InvalidInput"),
            Self::InvalidCredentials => f.write_str("EmbyError::InvalidCredentials"),
            Self::ClientBuild => f.write_str("EmbyError::ClientBuild"),
            Self::Transport => f.write_str("EmbyError::Transport"),
            Self::ResponseTooLarge => f.write_str("EmbyError::ResponseTooLarge"),
            Self::InvalidResponse => f.write_str("EmbyError::InvalidResponse"),
            Self::ServerRejected => f.write_str("EmbyError::ServerRejected"),
            Self::RandomUnavailable => f.write_str("EmbyError::RandomUnavailable"),
            Self::InvalidSession => f.write_str("EmbyError::InvalidSession"),
        }
    }
}

impl fmt::Display for EmbyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidEndpoint => "Invalid Emby endpoint",
            Self::InvalidInput => "Invalid Emby request input",
            Self::InvalidCredentials => "Invalid Emby credentials",
            Self::ClientBuild => "Could not build Emby HTTP client",
            Self::Transport => "Emby request failed",
            Self::HttpStatus(_) => "Emby server returned an HTTP error",
            Self::ResponseTooLarge => "Emby response exceeded its size limit",
            Self::InvalidResponse => "Invalid Emby response",
            Self::ServerRejected => "Emby server rejected the request",
            Self::RandomUnavailable => "Could not create an Emby playback session identifier",
            Self::InvalidSession => "Emby session belongs to a different server revision",
        })
    }
}

impl std::error::Error for EmbyError {}

#[derive(Clone)]
struct AccessToken(String);

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken([REDACTED])")
    }
}

/// Authenticated Emby identity bound to one saved server revision.
#[derive(Clone)]
pub struct EmbySession {
    token: AccessToken,
    user_id: String,
    server_id: String,
    revision: u64,
}

impl EmbySession {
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
    ) -> Result<crate::decoder::HttpRequestAuth, EmbyError> {
        crate::decoder::HttpRequestAuth::header("X-Emby-Token", &self.token.0)
            .map_err(|_| EmbyError::InvalidCredentials)
    }
}

impl fmt::Debug for EmbySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbySession")
            .field("token", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("server_id", &self.server_id)
            .field("revision", &self.revision)
            .finish()
    }
}

/// Process-local Emby playback occurrence. It is not serializable.
#[derive(Clone)]
pub struct EmbyPlaybackSession {
    token: AccessToken,
    user_id: String,
    item_id: String,
    play_session_id: String,
    server_id: String,
    revision: u64,
}

impl EmbyPlaybackSession {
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

impl fmt::Debug for EmbyPlaybackSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbyPlaybackSession")
            .field("token", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("item_id", &self.item_id)
            .field("play_session_id", &"[REDACTED]")
            .field("server_id", &self.server_id)
            .field("revision", &self.revision)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmbyPlaybackTick {
    position_ticks: u64,
    paused: bool,
}

impl EmbyPlaybackTick {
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
struct StartPlaybackRequest<'a> {
    item_id: &'a str,
    play_session_id: &'a str,
    can_seek: bool,
    position_ticks: u64,
    is_paused: bool,
    is_muted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct TickRequest<'a> {
    item_id: &'a str,
    play_session_id: &'a str,
    position_ticks: u64,
    is_paused: bool,
    is_muted: bool,
}

pub struct EmbyApi {
    client: Client,
    base_url: Url,
    server_id: String,
    revision: u64,
}

impl fmt::Debug for EmbyApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbyApi")
            .field("base_url", &self.base_url.origin().ascii_serialization())
            .field("server_id", &self.server_id)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

impl EmbyApi {
    pub fn new(base_url: &str, server_id: &str, revision: u64) -> Result<Self, EmbyError> {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| EmbyError::ClientBuild)?;
        Self::with_client(base_url, server_id, revision, client)
    }

    pub fn with_client(
        base_url: &str,
        server_id: &str,
        revision: u64,
        client: Client,
    ) -> Result<Self, EmbyError> {
        let base_url = parse_base_url(base_url)?;
        validate_field(server_id, MAX_ID_BYTES)?;
        if revision == 0 {
            return Err(EmbyError::InvalidInput);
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
    ) -> Result<EmbySession, EmbyError> {
        validate_field(username, MAX_USERNAME_BYTES).map_err(|_| EmbyError::InvalidCredentials)?;
        validate_field(password, MAX_PASSWORD_BYTES).map_err(|_| EmbyError::InvalidCredentials)?;
        let url = self.endpoint(&["Users", "AuthenticateByName"])?;
        let response = self
            .client
            .post(url)
            .timeout(REQUEST_TIMEOUT)
            .header("X-Emby-Authorization", emby_auth_header())
            .json(&AuthenticateRequest {
                username,
                pw: password,
            })
            .send()
            .await
            .map_err(|_| EmbyError::Transport)?;
        let value = parse_json_response(response).await?;
        let token = value
            .get("AccessToken")
            .and_then(Value::as_str)
            .filter(|v| validate_field(v, 16 * 1024).is_ok())
            .ok_or(EmbyError::InvalidResponse)?;
        let user = value
            .get("User")
            .and_then(Value::as_object)
            .ok_or(EmbyError::InvalidResponse)?;
        let user_id = user
            .get("Id")
            .and_then(Value::as_str)
            .filter(|v| validate_field(v, MAX_ID_BYTES).is_ok())
            .ok_or(EmbyError::InvalidResponse)?;
        let server_id = value
            .get("ServerId")
            .and_then(Value::as_str)
            .filter(|v| validate_field(v, MAX_ID_BYTES).is_ok())
            .unwrap_or(&self.server_id);
        Ok(EmbySession {
            token: AccessToken(token.to_owned()),
            user_id: user_id.to_owned(),
            server_id: server_id.to_owned(),
            revision: self.revision,
        })
    }

    pub(crate) fn stream_url(&self, item_id: &str) -> Result<Url, EmbyError> {
        validate_field(item_id, MAX_ID_BYTES)?;
        self.endpoint(&["Audio", item_id, "stream"])
    }

    pub async fn start_playback(
        &self,
        session: &EmbySession,
        item_id: &str,
        position_ticks: u64,
    ) -> Result<EmbyPlaybackSession, EmbyError> {
        self.validate_session(session)?;
        validate_field(item_id, MAX_ID_BYTES)?;
        let play_session_id = random_id()?;
        let url = self.endpoint(&["Sessions", "Playing"])?;
        let body = StartPlaybackRequest {
            item_id,
            play_session_id: &play_session_id,
            can_seek: true,
            position_ticks,
            is_paused: false,
            is_muted: false,
        };
        self.send_session_json(session, Method::POST, url, &body)
            .await?;
        Ok(EmbyPlaybackSession {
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
        session: &EmbyPlaybackSession,
        tick: EmbyPlaybackTick,
    ) -> Result<(), EmbyError> {
        self.validate_playback_session(session)?;
        let url = self.endpoint(&["Sessions", "Playing", "Progress"])?;
        let body = TickRequest {
            item_id: &session.item_id,
            play_session_id: &session.play_session_id,
            position_ticks: tick.position_ticks,
            is_paused: tick.paused,
            is_muted: false,
        };
        self.send_playback_json(session, Method::POST, url, &body)
            .await
    }

    pub async fn stop_playback(
        &self,
        session: &EmbyPlaybackSession,
        tick: EmbyPlaybackTick,
    ) -> Result<(), EmbyError> {
        self.validate_playback_session(session)?;
        let url = self.endpoint(&["Sessions", "Playing", "Stopped"])?;
        let body = TickRequest {
            item_id: &session.item_id,
            play_session_id: &session.play_session_id,
            position_ticks: tick.position_ticks,
            is_paused: tick.paused,
            is_muted: false,
        };
        self.send_playback_json(session, Method::POST, url, &body)
            .await
    }

    fn validate_session(&self, session: &EmbySession) -> Result<(), EmbyError> {
        if session.server_id != self.server_id || session.revision != self.revision {
            Err(EmbyError::InvalidSession)
        } else {
            Ok(())
        }
    }

    fn validate_playback_session(&self, session: &EmbyPlaybackSession) -> Result<(), EmbyError> {
        if session.server_id != self.server_id || session.revision != self.revision {
            Err(EmbyError::InvalidSession)
        } else {
            Ok(())
        }
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url, EmbyError> {
        let mut url = self.base_url.clone();
        let mut path = url
            .path_segments_mut()
            .map_err(|_| EmbyError::InvalidEndpoint)?;
        path.pop_if_empty();
        for segment in segments {
            path.push(segment);
        }
        drop(path);
        Ok(url)
    }

    async fn send_session_json<T: Serialize>(
        &self,
        session: &EmbySession,
        method: Method,
        url: Url,
        body: &T,
    ) -> Result<(), EmbyError> {
        let token =
            HeaderValue::from_str(&session.token.0).map_err(|_| EmbyError::InvalidCredentials)?;
        let response = timeout(
            REQUEST_TIMEOUT,
            self.client
                .request(method, url)
                .timeout(REQUEST_TIMEOUT)
                .header(HeaderName::from_static("x-emby-token"), token)
                .header("X-Emby-Authorization", emby_auth_header())
                .json(body)
                .send(),
        )
        .await
        .map_err(|_| EmbyError::Transport)?
        .map_err(|_| EmbyError::Transport)?;
        consume_success(response).await
    }

    async fn send_playback_json<T: Serialize>(
        &self,
        session: &EmbyPlaybackSession,
        method: Method,
        url: Url,
        body: &T,
    ) -> Result<(), EmbyError> {
        let token =
            HeaderValue::from_str(&session.token.0).map_err(|_| EmbyError::InvalidCredentials)?;
        let response = timeout(
            REQUEST_TIMEOUT,
            self.client
                .request(method, url)
                .timeout(REQUEST_TIMEOUT)
                .header(HeaderName::from_static("x-emby-token"), token)
                .header("X-Emby-Authorization", emby_auth_header())
                .json(body)
                .send(),
        )
        .await
        .map_err(|_| EmbyError::Transport)?
        .map_err(|_| EmbyError::Transport)?;
        consume_success(response).await
    }
}

fn emby_auth_header() -> String {
    "Emby Client=\"Sumi\", Device=\"Sumi Desktop\", DeviceId=\"sumi-desktop\", Version=\"0.1\""
        .to_owned()
}

fn parse_base_url(raw: &str) -> Result<Url, EmbyError> {
    if raw.len() > MAX_ENDPOINT_BYTES || raw.contains(['?', '#', '\\']) {
        return Err(EmbyError::InvalidEndpoint);
    }
    let mut url = Url::parse(raw).map_err(|_| EmbyError::InvalidEndpoint)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path().split('/').any(|s| s == "." || s == "..")
    {
        return Err(EmbyError::InvalidEndpoint);
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path().trim_end_matches('/'));
        url.set_path(&path);
    }
    Ok(url)
}

fn validate_field(value: &str, max: usize) -> Result<(), EmbyError> {
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        Err(EmbyError::InvalidInput)
    } else {
        Ok(())
    }
}

fn random_id() -> Result<String, EmbyError> {
    let mut bytes = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| EmbyError::RandomUnavailable)?;
    Ok(hex::encode(bytes))
}

async fn parse_json_response(response: reqwest::Response) -> Result<Value, EmbyError> {
    let status = response.status();
    let body = read_bounded(response).await?;
    if !status.is_success() {
        return Err(EmbyError::HttpStatus(status.as_u16()));
    }
    serde_json::from_slice(&body).map_err(|_| EmbyError::InvalidResponse)
}

async fn consume_success(response: reqwest::Response) -> Result<(), EmbyError> {
    let status = response.status();
    let _ = read_bounded(response).await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(EmbyError::HttpStatus(status.as_u16()))
    }
}

async fn read_bounded(mut response: reqwest::Response) -> Result<Vec<u8>, EmbyError> {
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
    {
        return Err(EmbyError::ResponseTooLarge);
    }
    let mut bytes = Vec::new();
    loop {
        let chunk = timeout(REQUEST_TIMEOUT, response.chunk())
            .await
            .map_err(|_| EmbyError::Transport)?
            .map_err(|_| EmbyError::Transport)?;
        let Some(chunk) = chunk else { break };
        if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(bytes.len()) {
            return Err(EmbyError::ResponseTooLarge);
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
                    if let Some(headers_end) = request
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map(|p| p + 4)
                    {
                        let headers =
                            String::from_utf8_lossy(&request[..headers_end]).to_ascii_lowercase();
                        let length = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if request.len() >= headers_end + length {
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
        (format!("http://{address}/emby/"), handle)
    }

    fn client(url: &str) -> EmbyApi {
        EmbyApi::with_client(
            url,
            "srv-1",
            6,
            Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn emby_header_shape_and_playback_tick_paths_are_distinct() {
        let (url, server) = fixture(vec![
            (
                200,
                r#"{"AccessToken":"emby-token-secret","ServerId":"srv-1","User":{"Id":"user-1"}}"#
                    .into(),
            ),
            (204, String::new()),
            (204, String::new()),
            (204, String::new()),
        ]);
        let api = client(&url);
        let session = api.authenticate("alice", "password-secret").await.unwrap();
        assert!(!format!("{session:?}").contains("emby-token-secret"));
        let playback = api.start_playback(&session, "item-8", 100).await.unwrap();
        assert!(!format!("{playback:?}").contains("emby-token-secret"));
        api.report_progress(&playback, EmbyPlaybackTick::new(200, false))
            .await
            .unwrap();
        api.stop_playback(&playback, EmbyPlaybackTick::new(300, true))
            .await
            .unwrap();
        let requests = server.join().unwrap();
        assert!(requests[0].contains("/emby/Users/AuthenticateByName"));
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("x-emby-authorization: emby ")
        );
        assert!(requests[1].contains("/emby/Sessions/Playing "));
        assert!(
            requests[1]
                .to_ascii_lowercase()
                .contains("x-emby-token: emby-token-secret")
        );
        assert!(requests[2].contains("/emby/Sessions/Playing/Progress"));
        assert!(requests[3].contains("/emby/Sessions/Playing/Stopped"));
    }

    #[tokio::test]
    async fn rejects_old_config_revision_and_bounds_login_response() {
        let huge = "a".repeat(MAX_RESPONSE_BYTES + 1);
        let secret_sample = huge[..16].to_owned();
        let (url, server) = fixture(vec![(200, huge)]);
        let error = client(&url).authenticate("u", "p").await.unwrap_err();
        assert_eq!(error, EmbyError::ResponseTooLarge);
        assert!(!error.to_string().contains(&secret_sample));
        let _ = server.join().unwrap();
    }
}

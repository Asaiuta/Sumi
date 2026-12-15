//! Last.fm Web Service API adapter, independent of application state.

use md5::{Digest, Md5};
use reqwest::{Client, Response, Url};
use serde_json::Value;
use std::{collections::BTreeMap, fmt};

const API_ENDPOINT: &str = "https://ws.audioscrobbler.com/2.0/";
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_FIELD_BYTES: usize = 16 * 1024;

/// Credentials used to sign Last.fm API methods.
#[derive(Clone)]
pub struct LastFmCredentials {
    api_key: String,
    shared_secret: String,
}

impl LastFmCredentials {
    pub(crate) fn api_key(&self) -> &str {
        &self.api_key
    }

    pub fn new(
        api_key: impl Into<String>,
        shared_secret: impl Into<String>,
    ) -> Result<Self, LastFmError> {
        let api_key = api_key.into();
        let shared_secret = shared_secret.into();
        validate_field(&api_key)?;
        validate_field(&shared_secret)?;
        Ok(Self {
            api_key,
            shared_secret,
        })
    }
}

impl fmt::Debug for LastFmCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LastFmCredentials")
            .field("api_key", &"[REDACTED]")
            .field("shared_secret", &"[REDACTED]")
            .finish()
    }
}

/// A Last.fm API adapter. Timeouts and HTTP behavior are inherited from `client`.
pub struct LastFmApi {
    client: Client,
    credentials: LastFmCredentials,
    endpoint: Url,
}

impl LastFmApi {
    pub fn new(client: Client, credentials: LastFmCredentials) -> Self {
        Self {
            client,
            credentials,
            endpoint: Url::parse(API_ENDPOINT).expect("Last.fm endpoint is a valid URL"),
        }
    }

    /// Fetches an authorization token. `auth.getToken` is a public unsigned method.
    pub async fn get_token(&self) -> Result<AuthorizationToken, LastFmError> {
        let response = self
            .post(unsigned_parameters(&self.credentials, "auth.getToken"))
            .await?;
        let token = response
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| validate_field(token).is_ok())
            .ok_or(LastFmError::InvalidResponse)?;
        Ok(AuthorizationToken(token.to_owned()))
    }

    /// Exchanges an authorized token for a session. The token is never included in errors.
    pub async fn get_session(
        &self,
        token: &AuthorizationToken,
    ) -> Result<LastFmSession, LastFmError> {
        let mut parameters = unsigned_parameters(&self.credentials, "auth.getSession");
        parameters.insert("token".into(), token.0.clone());
        let response = self.post_signed(parameters).await?;
        let session = response
            .get("session")
            .and_then(Value::as_object)
            .ok_or(LastFmError::InvalidResponse)?;
        let name = session
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| validate_field(name).is_ok())
            .ok_or(LastFmError::InvalidResponse)?;
        let key = session
            .get("key")
            .and_then(Value::as_str)
            .filter(|key| validate_field(key).is_ok())
            .ok_or(LastFmError::InvalidResponse)?;
        Ok(LastFmSession {
            name: name.to_owned(),
            key: key.to_owned(),
        })
    }

    pub async fn update_now_playing(
        &self,
        session: &LastFmSession,
        track: &TrackMetadata,
    ) -> Result<(), LastFmError> {
        let mut parameters =
            authorized_parameters(&self.credentials, session, "track.updateNowPlaying");
        append_track_parameters(&mut parameters, track)?;
        let response = self.post_signed(parameters).await?;
        if response.get("nowplaying").is_some_and(Value::is_object) {
            Ok(())
        } else {
            Err(LastFmError::InvalidResponse)
        }
    }

    pub async fn scrobble(
        &self,
        session: &LastFmSession,
        scrobble: &Scrobble,
    ) -> Result<ScrobbleResult, LastFmError> {
        if scrobble.timestamp < 0 {
            return Err(LastFmError::InvalidInput);
        }
        let mut parameters = authorized_parameters(&self.credentials, session, "track.scrobble");
        append_track_parameters(&mut parameters, &scrobble.track)?;
        parameters.insert("timestamp".into(), scrobble.timestamp.to_string());
        let response = self.post_signed(parameters).await?;
        let scrobbles = response
            .get("scrobbles")
            .and_then(Value::as_object)
            .ok_or(LastFmError::InvalidResponse)?;
        let attributes = scrobbles
            .get("@attr")
            .and_then(Value::as_object)
            .ok_or(LastFmError::InvalidResponse)?;
        let accepted = read_count(
            attributes
                .get("accepted")
                .ok_or(LastFmError::InvalidResponse)?,
        )
        .ok_or(LastFmError::InvalidResponse)?;
        let ignored = read_count(
            attributes
                .get("ignored")
                .ok_or(LastFmError::InvalidResponse)?,
        )
        .ok_or(LastFmError::InvalidResponse)?;
        Ok(ScrobbleResult { accepted, ignored })
    }

    pub async fn love(
        &self,
        session: &LastFmSession,
        artist: &str,
        track: &str,
    ) -> Result<(), LastFmError> {
        self.set_loved(session, artist, track, "track.love").await
    }

    pub async fn unlove(
        &self,
        session: &LastFmSession,
        artist: &str,
        track: &str,
    ) -> Result<(), LastFmError> {
        self.set_loved(session, artist, track, "track.unlove").await
    }

    async fn set_loved(
        &self,
        session: &LastFmSession,
        artist: &str,
        track: &str,
        method: &str,
    ) -> Result<(), LastFmError> {
        validate_field(artist)?;
        validate_field(track)?;
        let mut parameters = authorized_parameters(&self.credentials, session, method);
        parameters.insert("artist".into(), artist.to_owned());
        parameters.insert("track".into(), track.to_owned());
        let response = self.post_signed(parameters).await?;
        if response.get("status").and_then(Value::as_str) == Some("ok") {
            Ok(())
        } else {
            Err(LastFmError::InvalidResponse)
        }
    }

    async fn post_signed(
        &self,
        mut parameters: BTreeMap<String, String>,
    ) -> Result<Value, LastFmError> {
        let signature = sign_parameters(&parameters, &self.credentials.shared_secret);
        parameters.insert("api_sig".into(), signature);
        self.post(parameters).await
    }

    async fn post(&self, parameters: BTreeMap<String, String>) -> Result<Value, LastFmError> {
        let response = self
            .client
            .post(self.endpoint.clone())
            .form(&parameters)
            .send()
            .await
            .map_err(|_| LastFmError::Transport)?;
        decode_response(response).await
    }

    #[cfg(test)]
    fn at_endpoint(client: Client, credentials: LastFmCredentials, endpoint: Url) -> Self {
        Self {
            client,
            credentials,
            endpoint,
        }
    }
}

impl fmt::Debug for LastFmApi {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LastFmApi")
            .field("client", &"[injected HTTP client]")
            .field("credentials", &self.credentials)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

/// Token returned by `auth.getToken`; its value is redacted from `Debug` output.
pub struct AuthorizationToken(String);

impl AuthorizationToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AuthorizationToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorizationToken")
            .field("token", &"[REDACTED]")
            .finish()
    }
}

/// Session returned by `auth.getSession`; its key is redacted from `Debug` output.
pub struct LastFmSession {
    name: String,
    key: String,
}

impl LastFmSession {
    pub(crate) fn from_stored(name: String, key: String) -> Result<Self, LastFmError> {
        validate_field(&name)?;
        validate_field(&key)?;
        Ok(Self { name, key })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn session_key(&self) -> &str {
        &self.key
    }
}

impl fmt::Debug for LastFmSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LastFmSession")
            .field("name", &self.name)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackMetadata {
    pub artist: String,
    pub track: String,
    pub album: Option<String>,
    pub context: Option<String>,
    pub track_auth: Option<String>,
    pub track_number: Option<u32>,
    pub duration: Option<u32>,
    pub mbid: Option<String>,
    pub album_artist: Option<String>,
    pub chosen_by_user: Option<bool>,
}

impl TrackMetadata {
    pub fn new(artist: impl Into<String>, track: impl Into<String>) -> Self {
        Self {
            artist: artist.into(),
            track: track.into(),
            album: None,
            context: None,
            track_auth: None,
            track_number: None,
            duration: None,
            mbid: None,
            album_artist: None,
            chosen_by_user: None,
        }
    }
}

impl TrackMetadata {
    pub(crate) fn validate(&self) -> Result<(), LastFmError> {
        validate_field(&self.artist)?;
        validate_field(&self.track)?;
        for value in [
            self.album.as_deref(),
            self.context.as_deref(),
            self.track_auth.as_deref(),
            self.mbid.as_deref(),
            self.album_artist.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            validate_field(value)?;
        }
        Ok(())
    }
}

impl fmt::Debug for TrackMetadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrackMetadata")
            .field("artist", &self.artist)
            .field("track", &self.track)
            .field("album", &self.album)
            .field("context", &self.context)
            .field(
                "track_auth",
                &self.track_auth.as_ref().map(|_| "[REDACTED]"),
            )
            .field("track_number", &self.track_number)
            .field("duration", &self.duration)
            .field("mbid", &self.mbid)
            .field("album_artist", &self.album_artist)
            .field("chosen_by_user", &self.chosen_by_user)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scrobble {
    pub track: TrackMetadata,
    /// Unix timestamp in seconds, as required by `track.scrobble`.
    pub timestamp: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrobbleResult {
    pub accepted: u64,
    pub ignored: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LastFmError {
    InvalidInput,
    Transport,
    ResponseTooLarge,
    InvalidResponse,
    HttpStatus {
        status: u16,
        retry_after_secs: Option<u64>,
    },
    ApiError(Option<i64>),
}

impl fmt::Debug for LastFmError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput => formatter.write_str("LastFmError::InvalidInput"),
            Self::Transport => formatter.write_str("LastFmError::Transport"),
            Self::ResponseTooLarge => formatter.write_str("LastFmError::ResponseTooLarge"),
            Self::InvalidResponse => formatter.write_str("LastFmError::InvalidResponse"),
            Self::HttpStatus {
                status,
                retry_after_secs,
            } => formatter
                .debug_struct("LastFmError::HttpStatus")
                .field("status", status)
                .field("retry_after_secs", retry_after_secs)
                .finish(),
            Self::ApiError(code) => formatter
                .debug_tuple("LastFmError::ApiError")
                .field(code)
                .finish(),
        }
    }
}

impl fmt::Display for LastFmError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput => formatter.write_str("Invalid Last.fm request input"),
            Self::Transport => formatter.write_str("Last.fm request failed"),
            Self::ResponseTooLarge => {
                formatter.write_str("Last.fm response exceeded its size limit")
            }
            Self::InvalidResponse => formatter.write_str("Invalid Last.fm response"),
            Self::HttpStatus { status, .. } => {
                write!(formatter, "Last.fm returned HTTP status {status}")
            }
            Self::ApiError(Some(code)) => write!(formatter, "Last.fm API returned error {code}"),
            Self::ApiError(None) => formatter.write_str("Last.fm API returned an error"),
        }
    }
}

impl std::error::Error for LastFmError {}

fn unsigned_parameters(credentials: &LastFmCredentials, method: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("api_key".into(), credentials.api_key.clone()),
        ("format".into(), "json".into()),
        ("method".into(), method.into()),
    ])
}

fn authorized_parameters(
    credentials: &LastFmCredentials,
    session: &LastFmSession,
    method: &str,
) -> BTreeMap<String, String> {
    let mut parameters = unsigned_parameters(credentials, method);
    parameters.insert("sk".into(), session.key.clone());
    parameters
}

fn append_track_parameters(
    parameters: &mut BTreeMap<String, String>,
    track: &TrackMetadata,
) -> Result<(), LastFmError> {
    validate_field(&track.artist)?;
    validate_field(&track.track)?;
    parameters.insert("artist".into(), track.artist.clone());
    parameters.insert("track".into(), track.track.clone());
    insert_optional(parameters, "album", track.album.as_deref())?;
    insert_optional(parameters, "context", track.context.as_deref())?;
    insert_optional(parameters, "trackAuth", track.track_auth.as_deref())?;
    insert_optional(parameters, "mbid", track.mbid.as_deref())?;
    insert_optional(parameters, "albumArtist", track.album_artist.as_deref())?;
    if let Some(track_number) = track.track_number {
        parameters.insert("trackNumber".into(), track_number.to_string());
    }
    if let Some(duration) = track.duration {
        parameters.insert("duration".into(), duration.to_string());
    }
    if let Some(chosen_by_user) = track.chosen_by_user {
        parameters.insert(
            "chosenByUser".into(),
            if chosen_by_user { "1" } else { "0" }.into(),
        );
    }
    Ok(())
}

fn insert_optional(
    parameters: &mut BTreeMap<String, String>,
    key: &str,
    value: Option<&str>,
) -> Result<(), LastFmError> {
    if let Some(value) = value {
        validate_field(value)?;
        parameters.insert(key.into(), value.into());
    }
    Ok(())
}

fn read_count(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
}

fn validate_field(value: &str) -> Result<(), LastFmError> {
    if value.trim().is_empty() || value.len() > MAX_FIELD_BYTES {
        Err(LastFmError::InvalidInput)
    } else {
        Ok(())
    }
}

fn sign_parameters(parameters: &BTreeMap<String, String>, shared_secret: &str) -> String {
    let mut message = String::new();
    for (key, value) in parameters {
        if matches!(key.as_str(), "api_sig" | "format" | "callback") {
            continue;
        }
        message.push_str(key);
        message.push_str(value);
    }
    message.push_str(shared_secret);
    format!("{:x}", Md5::digest(message.as_bytes()))
}

async fn decode_response(response: Response) -> Result<Value, LastFmError> {
    let status = response.status();
    let retry_after_secs = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value <= 3_600);
    let body = read_bounded_response(response).await?;
    // Preserve transport status (especially 429 + Retry-After) even when a
    // proxy or upstream returns a non-JSON error page.
    if !status.is_success() {
        return Err(LastFmError::HttpStatus {
            status: status.as_u16(),
            retry_after_secs,
        });
    }
    let document: Value =
        serde_json::from_slice(&body).map_err(|_| LastFmError::InvalidResponse)?;
    if let Some(error) = document.get("error") {
        let code = error
            .as_i64()
            .or_else(|| error.as_str().and_then(|value| value.parse().ok()));
        return Err(LastFmError::ApiError(code));
    }
    Ok(document)
}

async fn read_bounded_response(response: Response) -> Result<Vec<u8>, LastFmError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err(LastFmError::ResponseTooLarge);
    }
    let capacity = response
        .content_length()
        .unwrap_or_default()
        .min(MAX_RESPONSE_BYTES as u64) as usize;
    let mut body = Vec::with_capacity(capacity);
    let mut response = response;
    while let Some(chunk) = response.chunk().await.map_err(|_| LastFmError::Transport)? {
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(LastFmError::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc::{self, Receiver},
        thread,
        time::Duration,
    };

    #[tokio::test]
    async fn get_token_is_public_post_form_and_secrets_are_redacted() {
        let (api, request, server) = fixture(r#"{"token":"fixture-token"}"#, "200 OK");
        let token = api.get_token().await.unwrap();
        let request = request.recv().unwrap();
        let form = request_form(&request);
        assert!(request.starts_with("POST /2.0/ HTTP/1.1\r\n"));
        assert_eq!(
            form.get("method").map(String::as_str),
            Some("auth.getToken")
        );
        assert_eq!(form.get("api_key").map(String::as_str), Some("fixture-key"));
        assert_eq!(form.get("format").map(String::as_str), Some("json"));
        assert!(!form.contains_key("api_sig"));
        assert!(!format!("{token:?}").contains("fixture-token"));
        assert!(!format!("{:?}", api.credentials).contains("fixture-key"));
        assert!(!format!("{:?}", api.credentials).contains("fixture-secret"));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn signed_api_methods_post_sorted_signatures_to_local_fixture() {
        let (api, request, server) = fixture(
            r#"{"session":{"name":"fixture-user","key":"fixture-session-key"}}"#,
            "200 OK",
        );
        let session = api
            .get_session(&AuthorizationToken("fixture-token".into()))
            .await
            .unwrap();
        assert_eq!(session.name(), "fixture-user");
        assert_eq!(session.session_key(), "fixture-session-key");
        assert!(!format!("{session:?}").contains("fixture-session-key"));
        assert_signed_request(&request.recv().unwrap(), "auth.getSession");
        server.join().unwrap();

        let (api, request, server) = fixture(r#"{"nowplaying":{}}"#, "200 OK");
        let session = test_session();
        let mut track = TrackMetadata::new("Fixture Artist", "Fixture Track");
        track.album = Some("Fixture Album".into());
        track.track_auth = Some("fixture-track-auth".into());
        track.track_number = Some(3);
        track.duration = Some(200);
        track.chosen_by_user = Some(false);
        assert!(!format!("{track:?}").contains("fixture-track-auth"));
        api.update_now_playing(&session, &track).await.unwrap();
        let captured = request.recv().unwrap();
        assert_signed_request(&captured, "track.updateNowPlaying");
        let form = request_form(&captured);
        assert_eq!(form.get("trackNumber").map(String::as_str), Some("3"));
        assert_eq!(form.get("duration").map(String::as_str), Some("200"));
        assert_eq!(
            form.get("trackAuth").map(String::as_str),
            Some("fixture-track-auth")
        );
        assert_eq!(form.get("chosenByUser").map(String::as_str), Some("0"));
        server.join().unwrap();

        let (api, request, server) = fixture(
            r#"{"scrobbles":{"@attr":{"accepted":"1","ignored":"0"}}}"#,
            "200 OK",
        );
        let result = api
            .scrobble(
                &test_session(),
                &Scrobble {
                    track: TrackMetadata::new("Fixture Artist", "Fixture Track"),
                    timestamp: 1_700_000_000,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result,
            ScrobbleResult {
                accepted: 1,
                ignored: 0
            }
        );
        let captured = request.recv().unwrap();
        assert_signed_request(&captured, "track.scrobble");
        assert_eq!(
            request_form(&captured).get("timestamp").map(String::as_str),
            Some("1700000000")
        );
        server.join().unwrap();

        for method in ["track.love", "track.unlove"] {
            let (api, request, server) = fixture(r#"{"status":"ok"}"#, "200 OK");
            if method == "track.love" {
                api.love(&test_session(), "Fixture Artist", "Fixture Track")
                    .await
                    .unwrap();
            } else {
                api.unlove(&test_session(), "Fixture Artist", "Fixture Track")
                    .await
                    .unwrap();
            }
            let captured = request.recv().unwrap();
            assert_signed_request(&captured, method);
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn rejects_large_responses_and_never_returns_provider_body_in_errors() {
        let large_body = "x".repeat(MAX_RESPONSE_BYTES + 1);
        let (api, request, server) = fixture(&large_body, "200 OK");
        let error = api.get_token().await.unwrap_err();
        assert_eq!(error, LastFmError::ResponseTooLarge);
        let _ = request.recv().unwrap();
        server.join().unwrap();

        let (api, request, server) = fixture_chunked(&large_body, "200 OK");
        let error = api.get_token().await.unwrap_err();
        assert_eq!(error, LastFmError::ResponseTooLarge);
        let _ = request.recv().unwrap();
        server.join().unwrap();

        let (api, _request, server) = fixture(
            r#"{"error":9,"message":"fixture-key fixture-secret fixture-token fixture-session-key"}"#,
            "200 OK",
        );
        let error = api.get_token().await.unwrap_err();
        let rendered = format!("{error:?} {error}");
        for secret in [
            "fixture-key",
            "fixture-secret",
            "fixture-token",
            "fixture-session-key",
        ] {
            assert!(!rendered.contains(secret));
        }
        server.join().unwrap();
    }

    #[tokio::test]
    async fn preserves_bounded_retry_after_on_http_rate_limit() {
        let response =
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 17\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                .to_owned();
        let (api, request, server) = fixture_with_response(response);
        let error = api.get_token().await.unwrap_err();
        assert_eq!(
            error,
            LastFmError::HttpStatus {
                status: 429,
                retry_after_secs: Some(17),
            }
        );
        let _ = request.recv().unwrap();
        server.join().unwrap();
    }

    #[tokio::test]
    async fn preserves_rate_limit_status_for_non_json_error_pages() {
        let response =
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 23\r\nContent-Type: text/html\r\nContent-Length: 18\r\nConnection: close\r\n\r\n<html>rate limit</html>"
                .to_owned();
        let (api, request, server) = fixture_with_response(response);
        let error = api.get_token().await.unwrap_err();
        assert_eq!(
            error,
            LastFmError::HttpStatus {
                status: 429,
                retry_after_secs: Some(23),
            }
        );
        let _ = request.recv().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn signature_sorts_names_and_omits_transport_fields() {
        let parameters = BTreeMap::from([
            ("format".into(), "json".into()),
            ("method".into(), "track.love".into()),
            ("api_key".into(), "key".into()),
            ("callback".into(), "callback".into()),
            ("sk".into(), "session".into()),
            ("api_sig".into(), "ignored".into()),
        ]);
        assert_eq!(
            sign_parameters(&parameters, "secret"),
            "84683ad3958e663eabec843e5f1b16f8"
        );
    }

    fn fixture(
        response_body: &str,
        status: &str,
    ) -> (LastFmApi, Receiver<String>, thread::JoinHandle<()>) {
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
            response_body.len()
        );
        fixture_with_response(response)
    }

    fn fixture_chunked(
        response_body: &str,
        status: &str,
    ) -> (LastFmApi, Receiver<String>, thread::JoinHandle<()>) {
        let chunked_body = format!("{:X}\r\n{response_body}\r\n0\r\n\r\n", response_body.len());
        let response = format!(
            "HTTP/1.1 {status}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{chunked_body}"
        );
        fixture_with_response(response)
    }

    fn fixture_with_response(
        response: String,
    ) -> (LastFmApi, Receiver<String>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint =
            Url::parse(&format!("http://{}/2.0/", listener.local_addr().unwrap())).unwrap();
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = read_request(&mut stream);
            sender.send(request).unwrap();
            let _ = stream.write_all(response.as_bytes());
        });
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let credentials = LastFmCredentials::new("fixture-key", "fixture-secret").unwrap();
        (
            LastFmApi::at_endpoint(client, credentials, endpoint),
            receiver,
            server,
        )
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let read = stream.read(&mut chunk).unwrap();
            assert_ne!(read, 0, "client closed before sending the request");
            bytes.extend_from_slice(&chunk[..read]);
            let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
                continue;
            };
            let header_end = header_end + 4;
            let headers = String::from_utf8_lossy(&bytes[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or_default();
            if bytes.len() >= header_end + content_length {
                return String::from_utf8(bytes).unwrap();
            }
        }
    }

    fn request_form(request: &str) -> BTreeMap<String, String> {
        let body = request.split_once("\r\n\r\n").unwrap().1;
        body.split('&')
            .filter_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                Some((decode_form_component(key), decode_form_component(value)))
            })
            .collect()
    }

    fn decode_form_component(value: &str) -> String {
        let value = value.replace('+', " ");
        percent_encoding::percent_decode_str(&value)
            .decode_utf8()
            .unwrap()
            .into_owned()
    }

    fn assert_signed_request(request: &str, method: &str) {
        assert!(request.starts_with("POST /2.0/ HTTP/1.1\r\n"));
        let form = request_form(request);
        assert_eq!(form.get("method").map(String::as_str), Some(method));
        assert_eq!(form.get("format").map(String::as_str), Some("json"));
        let signature = form.get("api_sig").expect("signed method has api_sig");
        let parameters = form
            .iter()
            .filter(|(key, _)| key.as_str() != "api_sig")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        assert_eq!(signature, &sign_parameters(&parameters, "fixture-secret"));
    }

    fn test_session() -> LastFmSession {
        LastFmSession {
            name: "fixture-user".into(),
            key: "fixture-session-key".into(),
        }
    }
}

//! Async Subsonic/OpenSubsonic API adapter, independent of application state.

use md5::{Digest, Md5};
use rand::{RngCore, rngs::OsRng};
use reqwest::{Client, StatusCode, Url, header::ACCEPT};
use serde::Deserialize;
use serde_json::Value;
use std::{fmt, time::Duration};

const API_VERSION: &str = "1.16.1";
const CLIENT_NAME: &str = "Sumi";
const MAX_ENDPOINT_BYTES: usize = 2_048;
const MAX_USERNAME_BYTES: usize = 256;
const MAX_PASSWORD_BYTES: usize = 4_096;
const MAX_QUERY_BYTES: usize = 1_024;
const MAX_ID_BYTES: usize = 256;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_SEARCH_COUNT: u32 = 500;
const MAX_SEARCH_OFFSET: u32 = 1_000_000;

/// Credentials used by Subsonic token authentication.
pub struct SubsonicCredentials {
    username: String,
    password: String,
}

impl SubsonicCredentials {
    pub fn new(
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Result<Self, SubsonicError> {
        let username = username.into();
        let password = password.into();
        validate_field(&username, MAX_USERNAME_BYTES)
            .map_err(|_| SubsonicError::InvalidCredentials)?;
        validate_field(&password, MAX_PASSWORD_BYTES)
            .map_err(|_| SubsonicError::InvalidCredentials)?;
        Ok(Self { username, password })
    }
}

impl fmt::Debug for SubsonicCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SubsonicCredentials")
            .field("username", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// An async Subsonic API client. Use [`SubsonicApi::with_client`] for local fixtures.
pub struct SubsonicApi {
    client: Client,
    credentials: SubsonicCredentials,
    endpoint: Url,
}

impl fmt::Debug for SubsonicApi {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SubsonicApi")
            .field("endpoint", &self.endpoint)
            .field("credentials", &self.credentials)
            .finish_non_exhaustive()
    }
}

impl SubsonicApi {
    /// Builds a production client with ambient proxies and redirects disabled.
    pub fn new(endpoint: &str, credentials: SubsonicCredentials) -> Result<Self, SubsonicError> {
        let endpoint = parse_endpoint(endpoint)?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| SubsonicError::ClientBuild)?;
        Ok(Self {
            client,
            credentials,
            endpoint,
        })
    }

    /// Injects an HTTP client and endpoint, primarily for local fixture tests.
    /// The adapter still applies its own overall request timeout and body limit.
    pub fn with_client(
        endpoint: &str,
        credentials: SubsonicCredentials,
        client: Client,
    ) -> Result<Self, SubsonicError> {
        Ok(Self {
            client,
            credentials,
            endpoint: parse_endpoint(endpoint)?,
        })
    }

    /// Checks whether the server accepts the configured credentials.
    pub async fn ping(&self) -> Result<(), SubsonicError> {
        let url = self.authenticated_url("ping")?;
        let response = self.request_json(url).await?;
        successful_response(&response).map(|_| ())
    }

    /// Searches songs using the Subsonic `search3` operation.
    pub async fn search3(
        &self,
        query: &str,
        count: u32,
        offset: u32,
    ) -> Result<Vec<SubsonicSong>, SubsonicError> {
        validate_field(query, MAX_QUERY_BYTES)?;
        if count == 0 || count > MAX_SEARCH_COUNT || offset > MAX_SEARCH_OFFSET {
            return Err(SubsonicError::InvalidInput);
        }

        let mut url = self.authenticated_url("search3")?;
        url.query_pairs_mut()
            .append_pair("query", query)
            .append_pair("songCount", &count.to_string())
            .append_pair("songOffset", &offset.to_string());

        let response = self.request_json(url).await?;
        let response = successful_response(&response)?;
        let Some(search_result) = response.get("searchResult3") else {
            return Ok(Vec::new());
        };
        let Some(search_result) = search_result.as_object() else {
            return Err(SubsonicError::InvalidResponse);
        };
        match search_result.get("song") {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(songs)) => serde_json::from_value(Value::Array(songs.clone()))
                .map_err(|_| SubsonicError::InvalidResponse),
            Some(song @ Value::Object(_)) => serde_json::from_value(song.clone())
                .map(|song| vec![song])
                .map_err(|_| SubsonicError::InvalidResponse),
            Some(_) => Err(SubsonicError::InvalidResponse),
        }
    }

    /// Creates a short-lived authenticated stream URL with a new random salt.
    pub fn stream_url(&self, song_id: &str) -> Result<EphemeralStreamUrl, SubsonicError> {
        validate_field(song_id, MAX_ID_BYTES)?;
        let mut url = self.authenticated_url("stream")?;
        url.query_pairs_mut().append_pair("id", song_id);
        Ok(EphemeralStreamUrl(url))
    }

    fn authenticated_url(&self, operation: &str) -> Result<Url, SubsonicError> {
        let mut salt = [0_u8; 16];
        OsRng
            .try_fill_bytes(&mut salt)
            .map_err(|_| SubsonicError::RandomUnavailable)?;
        let salt = hex::encode(salt);
        let mut digest = Md5::new();
        digest.update(self.credentials.password.as_bytes());
        digest.update(salt.as_bytes());
        let token = hex::encode(digest.finalize());

        let mut url = self
            .endpoint
            .join(&format!("rest/{operation}"))
            .map_err(|_| SubsonicError::InvalidEndpoint)?;
        url.query_pairs_mut()
            .append_pair("u", &self.credentials.username)
            .append_pair("t", &token)
            .append_pair("s", &salt)
            .append_pair("v", API_VERSION)
            .append_pair("c", CLIENT_NAME)
            .append_pair("f", "json");
        Ok(url)
    }

    async fn request_json(&self, url: Url) -> Result<Value, SubsonicError> {
        let request = async {
            let response = self
                .client
                .get(url)
                .header(ACCEPT, "application/json")
                .send()
                .await
                .map_err(|_| SubsonicError::Transport)?;
            if response.status() != StatusCode::OK {
                return Err(SubsonicError::HttpStatus(response.status().as_u16()));
            }
            let expected_size = response.content_length().unwrap_or_default();
            if expected_size > MAX_RESPONSE_BYTES as u64 {
                return Err(SubsonicError::ResponseTooLarge);
            }

            let mut response = response;
            let mut body = Vec::with_capacity(expected_size as usize);
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| SubsonicError::Transport)?
            {
                if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                    return Err(SubsonicError::ResponseTooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            serde_json::from_slice(&body).map_err(|_| SubsonicError::InvalidResponse)
        };

        tokio::time::timeout(REQUEST_TIMEOUT, request)
            .await
            .map_err(|_| SubsonicError::Timeout)?
    }
}

/// The stream URL contains authentication query parameters; its Debug output is redacted.
pub struct EphemeralStreamUrl(Url);

impl EphemeralStreamUrl {
    /// Exposes the URL only when the caller is ready to hand it to a stream consumer.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for EphemeralStreamUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("EphemeralStreamUrl([REDACTED])")
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SubsonicSong {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default, rename = "albumId")]
    pub album_id: Option<String>,
    #[serde(default, rename = "artistId")]
    pub artist_id: Option<String>,
    #[serde(default, rename = "coverArt")]
    pub cover_art: Option<String>,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub track: Option<u32>,
    #[serde(default)]
    pub year: Option<u32>,
    #[serde(default)]
    pub genre: Option<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SubsonicError {
    #[error("Invalid Subsonic endpoint")]
    InvalidEndpoint,
    #[error("Invalid Subsonic credentials")]
    InvalidCredentials,
    #[error("Invalid Subsonic request input")]
    InvalidInput,
    #[error("Could not initialize Subsonic HTTP client")]
    ClientBuild,
    #[error("Subsonic request timed out")]
    Timeout,
    #[error("Subsonic transport failed")]
    Transport,
    #[error("Subsonic server returned HTTP {0}")]
    HttpStatus(u16),
    #[error("Subsonic server rejected the request")]
    ServerRejected,
    #[error("Invalid Subsonic response")]
    InvalidResponse,
    #[error("Subsonic response exceeded the size limit")]
    ResponseTooLarge,
    #[error("Could not generate a secure Subsonic salt")]
    RandomUnavailable,
}

fn parse_endpoint(raw: &str) -> Result<Url, SubsonicError> {
    if raw.len() > MAX_ENDPOINT_BYTES {
        return Err(SubsonicError::InvalidEndpoint);
    }
    let Some((_, authority_and_path)) = raw.split_once("://") else {
        return Err(SubsonicError::InvalidEndpoint);
    };
    let authority = authority_and_path
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.contains('@') {
        return Err(SubsonicError::InvalidEndpoint);
    }

    let mut endpoint = Url::parse(raw).map_err(|_| SubsonicError::InvalidEndpoint)?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(SubsonicError::InvalidEndpoint);
    }
    if endpoint.path().contains('\\')
        || endpoint
            .path_segments()
            .is_some_and(|mut segments| segments.any(|segment| segment == "." || segment == ".."))
    {
        return Err(SubsonicError::InvalidEndpoint);
    }
    let normalized_path = endpoint.path().trim_end_matches('/');
    let normalized_path = if normalized_path.is_empty() {
        "/".to_owned()
    } else {
        format!("{normalized_path}/")
    };
    endpoint.set_path(&normalized_path);
    Ok(endpoint)
}

fn validate_field(value: &str, max_bytes: usize) -> Result<(), SubsonicError> {
    if value.len() > max_bytes || value.is_empty() || value.chars().any(char::is_control) {
        return Err(SubsonicError::InvalidInput);
    }
    Ok(())
}

fn successful_response(root: &Value) -> Result<&Value, SubsonicError> {
    let response = root
        .get("subsonic-response")
        .and_then(Value::as_object)
        .ok_or(SubsonicError::InvalidResponse)?;
    match response.get("status").and_then(Value::as_str) {
        Some("ok") => Ok(root.get("subsonic-response").expect("checked above")),
        Some("failed") => Err(SubsonicError::ServerRejected),
        _ => Err(SubsonicError::InvalidResponse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    fn fixture(responses: Vec<String>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local fixture");
        let endpoint = format!("http://{}/prefix/", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            for body in responses {
                let (mut stream, _) = listener.accept().expect("accept fixture request");
                let mut bytes = Vec::new();
                let mut buffer = [0_u8; 1024];
                loop {
                    let count = stream.read(&mut buffer).expect("read fixture request");
                    bytes.extend_from_slice(&buffer[..count]);
                    if bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8(bytes).expect("HTTP request is UTF-8");
                requests.push(request.lines().next().unwrap_or_default().to_owned());
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream
                    .write_all(response.as_bytes())
                    .expect("write fixture response");
            }
            requests
        });
        (endpoint, server)
    }

    fn fixture_client(endpoint: &str) -> SubsonicApi {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        SubsonicApi::with_client(
            endpoint,
            SubsonicCredentials::new("fixture-user", "fixture-password").unwrap(),
            client,
        )
        .unwrap()
    }

    fn query_map(request_line: &str) -> std::collections::HashMap<String, String> {
        let target = request_line.split_whitespace().nth(1).unwrap();
        let url = Url::parse(&format!("http://fixture{target}")).unwrap();
        url.query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect()
    }

    #[tokio::test]
    async fn ping_and_search3_use_fresh_md5_tokens_and_parse_songs() {
        let (endpoint, server) = fixture(vec![
            r#"{"subsonic-response":{"status":"ok","version":"1.16.1"}}"#.into(),
            r#"{"subsonic-response":{"status":"ok","searchResult3":{"song":[{"id":"song-1","title":"Fixture Song","artist":"Fixture Artist","album":"Fixture Album","duration":123}]}}}"#.into(),
        ]);
        let api = fixture_client(&endpoint);
        api.ping().await.unwrap();
        let songs = api.search3("fixture song", 20, 0).await.unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].id, "song-1");
        assert_eq!(songs[0].title, "Fixture Song");

        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /prefix/rest/ping?"));
        assert!(requests[1].starts_with("GET /prefix/rest/search3?"));
        let first = query_map(&requests[0]);
        let second = query_map(&requests[1]);
        for query in [&first, &second] {
            let salt = query.get("s").unwrap();
            assert_eq!(salt.len(), 32);
            assert!(salt.bytes().all(|byte| byte.is_ascii_hexdigit()));
            let mut digest = Md5::new();
            digest.update(b"fixture-password");
            digest.update(salt.as_bytes());
            assert_eq!(query.get("t").unwrap(), &hex::encode(digest.finalize()));
            assert_eq!(query.get("u").unwrap(), "fixture-user");
        }
        assert_ne!(first.get("s"), second.get("s"));
        assert_eq!(second.get("query").unwrap(), "fixture song");
    }

    #[tokio::test]
    async fn stream_url_has_fresh_auth_and_redacted_debug() {
        let (endpoint, server) = fixture(vec![]);
        let api = fixture_client(&endpoint);
        let stream_url = api.stream_url("song-id").unwrap();
        assert!(stream_url.as_str().contains("/prefix/rest/stream?"));
        assert!(stream_url.as_str().contains("id=song-id"));
        let debug = format!("{stream_url:?}");
        assert!(!debug.contains("fixture-password"));
        assert!(!debug.contains("song-id"));
        assert_eq!(debug, "EphemeralStreamUrl([REDACTED])");
        server.join().unwrap();
    }

    #[test]
    fn endpoint_and_input_fields_are_strictly_bounded() {
        for endpoint in [
            "ftp://fixture.test",
            "http://user@fixture.test",
            "http://fixture.test/?query=1",
            "http://fixture.test/#fragment",
            "http://fixture.test@evil.test",
        ] {
            assert!(matches!(
                parse_endpoint(endpoint),
                Err(SubsonicError::InvalidEndpoint)
            ));
        }
        assert!(SubsonicCredentials::new("", "pass").is_err());
        assert!(SubsonicCredentials::new("user", "\npass").is_err());
        assert!(SubsonicCredentials::new("x".repeat(MAX_USERNAME_BYTES + 1), "pass").is_err());
    }

    #[tokio::test]
    async fn failed_and_malformed_statuses_are_sanitized() {
        let (endpoint, server) = fixture(vec![
            r#"{"subsonic-response":{"status":"failed","error":{"code":40,"message":"fixture-password leaked?"}}}"#.into(),
        ]);
        let api = fixture_client(&endpoint);
        let error = api.ping().await.unwrap_err();
        assert_eq!(error, SubsonicError::ServerRejected);
        assert!(!format!("{error:?}").contains("fixture-password"));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn production_client_rejects_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let endpoint = format!("http://{address}/");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                bytes.extend_from_slice(&buffer[..count]);
                if bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{address}/redirect\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let api = SubsonicApi::new(
            &endpoint,
            SubsonicCredentials::new("fixture-user", "fixture-password").unwrap(),
        )
        .unwrap();
        assert_eq!(
            api.ping().await.unwrap_err(),
            SubsonicError::HttpStatus(302)
        );
        server.join().unwrap();
    }

    #[tokio::test]
    async fn rejects_response_over_limit_from_content_length() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_RESPONSE_BYTES + 1
            )
            .unwrap();
        });
        let api = fixture_client(&endpoint);
        assert_eq!(
            api.ping().await.unwrap_err(),
            SubsonicError::ResponseTooLarge
        );
        server.join().unwrap();
    }
}

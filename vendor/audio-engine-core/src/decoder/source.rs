use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};

use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use thiserror::Error;
use url::Url;

use super::error::{DecodeCancelToken, DecoderError};

#[cfg(feature = "http")]
mod http;

pub(super) const BYTES_PER_MIB: usize = 1024 * 1024;

/// HTTP Basic authentication credentials for remote audio sources.
///
/// Ignored for local file paths. Only consulted by the HTTP source paths,
/// which require the `http` feature.
#[derive(Clone, Default)]
pub struct HttpCredentials {
    /// Username sent in the HTTP Basic authorization header.
    pub username: String,
    /// Password sent in the HTTP Basic authorization header.
    pub password: String,
}
/// Opaque authentication applied only after the HTTP target passes its access policy.
///
/// Query parameters support protocols such as Subsonic whose stream token is
/// carried in the URL. Header authentication supports protocols such as
/// Jellyfin. Values are redacted from Debug output and are never part of the
/// caller-owned `MediaLocation`.
#[derive(Clone)]
pub struct HttpRequestAuth(AuthMechanism);

#[derive(Clone)]
enum AuthMechanism {
    Basic {
        username: String,
        password: String,
    },
    Query(Vec<(String, String)>),
    Header {
        name: reqwest::header::HeaderName,
        value: reqwest::header::HeaderValue,
    },
}

impl HttpRequestAuth {
    /// Construct standard HTTP Basic authentication.
    pub fn basic(credentials: &HttpCredentials) -> Self {
        Self(AuthMechanism::Basic {
            username: credentials.username.clone(),
            password: credentials.password.clone(),
        })
    }

    /// Construct bounded protocol query authentication. Parameters are appended
    /// per request and may not duplicate query keys already present in the URL.
    pub fn query_parameters(
        parameters: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, HttpRequestAuthError> {
        let parameters = parameters.into_iter().collect::<Vec<_>>();
        if parameters.is_empty() || parameters.len() > 16 {
            return Err(HttpRequestAuthError::InvalidInput);
        }
        let mut names = std::collections::HashSet::with_capacity(parameters.len());
        for (name, value) in &parameters {
            if name.is_empty()
                || name.len() > 32
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                || !names.insert(name)
                || value.is_empty()
                || value.len() > 4096
                || value.chars().any(char::is_control)
            {
                return Err(HttpRequestAuthError::InvalidInput);
            }
        }
        Ok(Self(AuthMechanism::Query(parameters)))
    }

    /// Construct a protocol header. Hop-by-hop and routing headers are rejected.
    pub fn header(name: &str, value: &str) -> Result<Self, HttpRequestAuthError> {
        if value.is_empty() || value.len() > 4096 {
            return Err(HttpRequestAuthError::InvalidInput);
        }
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| HttpRequestAuthError::InvalidInput)?;
        if matches!(
            name.as_str(),
            "host" | "connection" | "content-length" | "proxy-authorization" | "transfer-encoding"
        ) {
            return Err(HttpRequestAuthError::InvalidInput);
        }
        let value = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| HttpRequestAuthError::InvalidInput)?;
        Ok(Self(AuthMechanism::Header { name, value }))
    }
}

impl fmt::Debug for HttpRequestAuth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &self.0 {
            AuthMechanism::Basic { .. } => "Basic",
            AuthMechanism::Query(_) => "Query",
            AuthMechanism::Header { .. } => "Header",
        };
        formatter
            .debug_struct("HttpRequestAuth")
            .field("kind", &kind)
            .field("credentials", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Invalid HTTP request authentication")]
/// Invalid or unsafe request authentication input.
pub enum HttpRequestAuthError {
    /// A parameter or header was empty, oversized, malformed, or reserved.
    InvalidInput,
}

impl fmt::Debug for HttpCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HttpCredentials")
            .field("username", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// An opened decode source that has not yet been probed or bound to a codec.
///
/// Keeping the Symphonia transport fields private lets callers separate source
/// opening from decoder construction without depending on Symphonia's API.
pub struct OpenedMediaSource {
    /// Unprobed media stream backed by the opened transport.
    pub(super) stream: MediaSourceStream<'static>,
    /// Format/codec hint derived from the source extension, if any.
    pub(super) hint: Hint,
}

/// Errors returned while constructing a typed HTTP media location.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum MediaLocationError {
    /// The input is not a syntactically valid URL.
    #[error("invalid media URL")]
    InvalidUrl(#[source] url::ParseError),
    /// The URL uses a scheme that this crate does not decode.
    #[error("unsupported media URL scheme: {scheme}")]
    UnsupportedScheme {
        /// Rejected URL scheme, normalized by the URL parser.
        scheme: String,
    },
    /// An HTTP URL without a host cannot be fetched safely.
    #[error("HTTP media URL has no host")]
    MissingHost,
}

/// A validated HTTP(S) media URL.
///
/// The URL is kept private so callers cannot construct an invalid scheme or a
/// host-less HTTP location through a public enum variant. Use [`Self::parse`]
/// or [`Self::from_url`] to construct one.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct HttpMediaLocation {
    url: Url,
}

impl HttpMediaLocation {
    /// Parse and validate an HTTP(S) media URL.
    pub fn parse(input: impl AsRef<str>) -> Result<Self, MediaLocationError> {
        let url = Url::parse(input.as_ref()).map_err(MediaLocationError::InvalidUrl)?;
        Self::from_url(url)
    }

    /// Validate an already parsed URL.
    pub fn from_url(url: Url) -> Result<Self, MediaLocationError> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(MediaLocationError::UnsupportedScheme {
                scheme: url.scheme().to_string(),
            });
        }
        if url.host_str().is_none() {
            return Err(MediaLocationError::MissingHost);
        }
        Ok(Self { url })
    }

    /// Return the validated request URL.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// Return an origin-only identity suitable for logs and diagnostics.
    pub fn log_identity(&self) -> String {
        self.url.origin().ascii_serialization()
    }
}

impl fmt::Debug for HttpMediaLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("HttpMediaLocation")
            .field(&self.log_identity())
            .finish()
    }
}

impl fmt::Display for HttpMediaLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.log_identity())
    }
}

/// HTTP authorization boundary for media requests.
///
/// The default policy allows public Internet addresses only. A configured
/// source policy permits private addresses only for the explicitly configured
/// normalized origin and path subtree.
#[derive(Clone)]
pub struct HttpAccessPolicy {
    configured_source: Option<ConfiguredHttpSource>,
}

#[derive(Clone)]
struct ConfiguredHttpSource {
    scheme: String,
    host: String,
    port: u16,
    path_prefix: String,
}

impl HttpAccessPolicy {
    /// Permit only destinations whose resolved addresses are public.
    pub fn public_only() -> Self {
        Self {
            configured_source: None,
        }
    }

    /// Permit the configured source origin and path subtree, including a
    /// private host explicitly named by the caller.
    pub fn configured_source(source: &HttpMediaLocation) -> Self {
        let url = source.url();
        let path = url.path();
        let path_prefix = if path == "/" {
            "/".to_string()
        } else {
            path.trim_end_matches('/').to_string()
        };
        Self {
            configured_source: Some(ConfiguredHttpSource {
                scheme: url.scheme().to_string(),
                host: normalized_host(url.host_str().expect("validated HTTP host")),
                port: url.port_or_known_default().expect("HTTP(S) default port"),
                path_prefix,
            }),
        }
    }

    fn matches_url(&self, url: &Url) -> bool {
        let Some(source) = &self.configured_source else {
            return true;
        };
        let Some(host) = url.host_str() else {
            return false;
        };
        let Some(port) = url.port_or_known_default() else {
            return false;
        };
        source.scheme == url.scheme()
            && source.host == normalized_host(host)
            && source.port == port
            && path_within_source_scope(url.path(), &source.path_prefix)
    }

    fn allows_private_host(&self, host: &str) -> bool {
        self.configured_source
            .as_ref()
            .is_some_and(|source| source.host == normalized_host(host))
    }
}

fn normalized_host(host: &str) -> String {
    if let Ok(address) = host.parse::<std::net::IpAddr>() {
        address.to_string()
    } else {
        host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase()
    }
}

fn path_within_prefix(path: &str, prefix: &str) -> bool {
    prefix == "/"
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|remainder| remainder.starts_with('/'))
}

fn path_within_source_scope(path: &str, prefix: &str) -> bool {
    let mut path = path.to_owned();
    let mut prefix = prefix.to_owned();
    for _ in 0..5 {
        if path.contains('\\')
            || prefix.contains('\\')
            || path.split('/').any(|segment| matches!(segment, "." | ".."))
            || prefix
                .split('/')
                .any(|segment| matches!(segment, "." | ".."))
            || !path_within_prefix(&path, &prefix)
        {
            return false;
        }
        let (Some(next_path), Some(next_prefix)) =
            (decode_percent_once(&path), decode_percent_once(&prefix))
        else {
            return true;
        };
        if next_path == path && next_prefix == prefix {
            return true;
        }
        path = next_path;
        prefix = next_prefix;
    }
    false
}

fn decode_percent_once(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex_value(*bytes.get(index + 1)?)?;
            let low = hex_value(*bytes.get(index + 2)?)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

impl fmt::Debug for HttpAccessPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mode = if self.configured_source.is_some() {
            "ConfiguredSource"
        } else {
            "PublicOnly"
        };
        formatter
            .debug_struct("HttpAccessPolicy")
            .field("mode", &mode)
            .finish()
    }
}

/// An owned local or validated HTTP(S) media source.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum MediaLocation {
    /// A local filesystem path. The owned `PathBuf` preserves non-UTF-8 paths.
    Local(PathBuf),
    /// A validated HTTP(S) URL.
    Http(HttpMediaLocation),
}

impl MediaLocation {
    /// Construct a local media location without filesystem I/O.
    pub fn local(path: impl Into<PathBuf>) -> Self {
        Self::Local(path.into())
    }

    /// Parse and construct an HTTP(S) media location.
    pub fn http(input: impl AsRef<str>) -> Result<Self, MediaLocationError> {
        HttpMediaLocation::parse(input).map(Self::Http)
    }

    /// Return the location kind without exposing its representation.
    pub fn kind(&self) -> MediaLocationKind {
        match self {
            Self::Local(_) => MediaLocationKind::Local,
            Self::Http(_) => MediaLocationKind::Http,
        }
    }

    /// Borrow the local path when this is a local location.
    pub fn as_local_path(&self) -> Option<&Path> {
        match self {
            Self::Local(path) => Some(path),
            Self::Http(_) => None,
        }
    }

    /// Borrow the validated HTTP URL when this is an HTTP location.
    pub fn as_http(&self) -> Option<&HttpMediaLocation> {
        match self {
            Self::Local(_) => None,
            Self::Http(url) => Some(url),
        }
    }

    /// Return a safe identity for logs and diagnostics.
    pub fn log_identity(&self) -> String {
        match self {
            Self::Local(path) => path.to_string_lossy().into_owned(),
            Self::Http(url) => url.log_identity(),
        }
    }
}

impl fmt::Debug for MediaLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(path) => formatter.debug_tuple("Local").field(path).finish(),
            Self::Http(url) => formatter.debug_tuple("Http").field(url).finish(),
        }
    }
}

impl fmt::Display for MediaLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.log_identity())
    }
}

/// The stable source namespace used by cache and diagnostics layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum MediaLocationKind {
    /// A local filesystem path.
    Local,
    /// An HTTP(S) URL.
    Http,
}

/// Open a local file and derive its extension hint.
///
/// Single owner of the local branch, so the staged `open_local` entry point and
/// the general `open_media_source` router cannot drift apart.
fn open_local_media_source(
    path: &Path,
) -> Result<(MediaSourceStream<'static>, Hint), DecoderError> {
    let file = File::open(path)?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|value| value.to_str()) {
        hint.with_extension(extension);
    }
    Ok((stream, hint))
}

impl OpenedMediaSource {
    /// Open a local or HTTP media source without probing or constructing a decoder.
    ///
    /// This lets a player reserve decoder memory after source opening but before
    /// decoder construction while preserving Range transport, credentials, and
    /// cancellation state in the returned source.
    pub fn open_with_credentials_and_cancel(
        location: MediaLocation,
        credentials: Option<&HttpCredentials>,
        cancel_token: Option<DecodeCancelToken>,
    ) -> Result<Self, DecoderError> {
        let authentication = credentials.map(HttpRequestAuth::basic);
        Self::open_with_policy_and_auth_and_cancel(
            location,
            authentication.as_ref(),
            cancel_token,
            &HttpAccessPolicy::public_only(),
        )
    }

    /// Open a source using an explicit HTTP access policy.
    pub fn open_with_policy(
        location: MediaLocation,
        policy: &HttpAccessPolicy,
    ) -> Result<Self, DecoderError> {
        Self::open_with_policy_and_auth_and_cancel(location, None, None, policy)
    }

    /// Open a source with an explicit HTTP access policy, optional Basic
    /// credentials, and a cooperative cancellation token.
    pub fn open_with_policy_and_credentials_and_cancel(
        location: MediaLocation,
        credentials: Option<&HttpCredentials>,
        cancel_token: Option<DecodeCancelToken>,
        policy: &HttpAccessPolicy,
    ) -> Result<Self, DecoderError> {
        let authentication = credentials.map(HttpRequestAuth::basic);
        Self::open_with_policy_and_auth_and_cancel(
            location,
            authentication.as_ref(),
            cancel_token,
            policy,
        )
    }

    /// Open a source with an opaque, per-request HTTP authentication contract.
    /// Authentication is applied only after the source target passes `policy`.
    pub fn open_with_policy_and_auth_and_cancel(
        location: MediaLocation,
        authentication: Option<&HttpRequestAuth>,
        cancel_token: Option<DecodeCancelToken>,
        policy: &HttpAccessPolicy,
    ) -> Result<Self, DecoderError> {
        let (stream, hint) = open_media_source(&location, authentication, cancel_token, policy)?;
        Ok(Self { stream, hint })
    }

    /// Open a local file once and retain its extension hint for later probing.
    pub fn open_local<P: AsRef<Path>>(
        path: P,
        cancel_token: Option<DecodeCancelToken>,
    ) -> Result<Self, DecoderError> {
        if cancel_token
            .as_ref()
            .is_some_and(DecodeCancelToken::is_cancelled)
        {
            return Err(DecoderError::Canceled);
        }

        let (stream, hint) = open_local_media_source(path.as_ref())?;
        Ok(Self { stream, hint })
    }
}

pub(super) fn configured_decode_memory_limit() -> (usize, usize) {
    let budget = crate::decode_budget::decode_memory_budget();
    (budget.limit_mb, budget.limit_bytes)
}

pub(super) fn bytes_to_mib(bytes: usize) -> usize {
    bytes / BYTES_PER_MIB
}

pub(super) fn open_media_source(
    location: &MediaLocation,
    authentication: Option<&HttpRequestAuth>,
    cancel_token: Option<DecodeCancelToken>,
    policy: &HttpAccessPolicy,
) -> Result<(MediaSourceStream<'static>, Hint), DecoderError> {
    if cancel_token
        .as_ref()
        .is_some_and(DecodeCancelToken::is_cancelled)
    {
        return Err(DecoderError::Canceled);
    }

    match location {
        MediaLocation::Http(url) => {
            #[cfg(feature = "http")]
            {
                http::open_http_media_source(url, authentication, cancel_token, policy)
            }
            #[cfg(not(feature = "http"))]
            {
                let _ = (url, authentication, policy);
                Err(DecoderError::FeatureUnavailable {
                    source_kind: "HTTP(S)",
                    feature: "http",
                })
            }
        }
        MediaLocation::Local(path) => open_local_media_source(path),
    }
}

#[cfg(test)]
mod access_policy_tests {
    use super::{HttpAccessPolicy, HttpMediaLocation};

    #[test]
    fn configured_path_scope_rejects_nested_encoded_traversal() {
        let source = HttpMediaLocation::parse("http://nas.local/dav/").unwrap();
        let policy = HttpAccessPolicy::configured_source(&source);
        let allowed =
            HttpMediaLocation::parse("http://nas.local/dav/Artist%20Name/song.flac").unwrap();
        let escaped =
            HttpMediaLocation::parse("http://nas.local/dav/%252e%252e%252fprivate/song.flac")
                .unwrap();
        let wrong_prefix =
            HttpMediaLocation::parse("http://nas.local/dav-elsewhere/song.flac").unwrap();

        assert!(policy.matches_url(allowed.url()));
        assert!(!policy.matches_url(escaped.url()));
        assert!(!policy.matches_url(wrong_prefix.url()));
    }
}

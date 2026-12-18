use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(feature = "http")]
use std::time::Duration;

use thiserror::Error;

#[cfg(feature = "http")]
const NETWORK_MAX_ATTEMPTS: usize = 3;
#[cfg(feature = "http")]
const NETWORK_BACKOFF_DELAYS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(2)];
#[cfg(feature = "http")]
const STREAM_RECONNECT_BACKOFF_DELAYS: [Duration; 4] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
#[cfg(feature = "http")]
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Classification of network failures encountered while decoding from an
/// HTTP(S) source.
///
/// Only available with the `http` feature.
///
/// Marked `#[non_exhaustive]`: transport classification may gain variants as
/// the structured error mapping improves, without a breaking release. Match
/// with a `_` arm and treat unknown variants as non-retriable.
#[cfg(feature = "http")]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NetworkError {
    /// The request exceeded its configured timeout.
    HttpTimeout,
    /// The connection was reset by the peer mid-transfer.
    ConnectionReset,
    /// The server returned a non-success status code.
    HttpStatus(u16),
    /// The server returned a successful response but ignored a byte-range
    /// request. Callers may use a bounded full-download fallback.
    RangeNotSupported {
        /// HTTP status code returned for the ignored byte-range request.
        status: u16,
    },
    /// The server claimed partial-content support but returned invalid or
    /// mismatched range metadata/body geometry.
    InvalidRangeResponse(String),
    /// DNS resolution failed for the request host.
    DnsFailure(String),
    /// The TLS handshake or certificate validation failed.
    TlsError(String),
    /// The operation was cancelled via a [`DecodeCancelToken`] before or
    /// during the network request. Never retried.
    Cancelled,
    /// Any other transport error, carrying its description.
    Other(String),
}

#[cfg(feature = "http")]
impl NetworkError {
    /// Returns `true` when retrying the operation may succeed (transient
    /// timeouts, connection resets, and 408/429/5xx statuses).
    pub fn is_retriable(&self) -> bool {
        match self {
            NetworkError::HttpTimeout | NetworkError::ConnectionReset => true,
            NetworkError::HttpStatus(status) => matches!(status, 408 | 429 | 500..=504),
            NetworkError::RangeNotSupported { .. } | NetworkError::InvalidRangeResponse(_) => false,
            NetworkError::DnsFailure(_)
            | NetworkError::TlsError(_)
            | NetworkError::Cancelled
            | NetworkError::Other(_) => false,
        }
    }

    /// Returns `true` when retrying an already-established media stream may
    /// succeed after a brief network interruption, including transient DNS
    /// resolution failures while a network interface reconnects.
    pub(super) fn is_mid_stream_retriable(&self) -> bool {
        self.is_retriable() || matches!(self, NetworkError::DnsFailure(_))
    }

    pub(super) fn from_io(e: std::io::Error) -> Self {
        if let Some(classified) = classify_io_error_kind(e.kind()) {
            return classified;
        }

        let fallback_kind = e.kind();
        let mut source = e
            .get_ref()
            .map(|inner| inner as &(dyn std::error::Error + 'static));
        while let Some(inner) = source {
            if let Some(io) = inner.downcast_ref::<std::io::Error>() {
                if let Some(classified) = classify_io_error_kind(io.kind()) {
                    return classified;
                }
            }
            if let Some(request_error) = inner.downcast_ref::<reqwest::Error>() {
                if request_error.is_timeout() {
                    return NetworkError::HttpTimeout;
                }
            }
            source = inner.source();
        }

        // HTTP body I/O errors can wrap dependency errors whose rendered text
        // is not a stable or secret-free contract. Keep the structured kind
        // without reflecting the dependency message.
        NetworkError::Other(format!("I/O error ({fallback_kind:?})"))
    }
}

/// Structured transport classification from a stable [`std::io::ErrorKind`].
///
/// This is the preferred classification path: it does not depend on any error
/// message text, so dependency upgrades or localized OS messages cannot
/// silently change retry semantics.
#[cfg(feature = "http")]
fn classify_io_error_kind(kind: std::io::ErrorKind) -> Option<NetworkError> {
    match kind {
        std::io::ErrorKind::TimedOut => Some(NetworkError::HttpTimeout),
        std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::BrokenPipe
        | std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::NetworkUnreachable
        | std::io::ErrorKind::HostUnreachable
        | std::io::ErrorKind::NetworkDown => Some(NetworkError::ConnectionReset),
        _ => None,
    }
}

#[cfg(feature = "http")]
pub(super) fn network_error_to_decoder_error(error: NetworkError) -> DecoderError {
    if error == NetworkError::Cancelled {
        DecoderError::Canceled
    } else {
        DecoderError::Network(error)
    }
}

#[cfg(feature = "http")]
impl From<reqwest::Error> for NetworkError {
    fn from(error: reqwest::Error) -> Self {
        // reqwest errors may retain the complete request URL, including
        // userinfo and signed query parameters. Strip it before any branch can
        // inspect, stringify, store, return, or log the error.
        let e = error.without_url();
        if e.is_timeout() {
            return NetworkError::HttpTimeout;
        }
        if let Some(status) = e.status() {
            return NetworkError::HttpStatus(status.as_u16());
        }

        // Walk the error source chain looking for a structured io::Error
        // before falling back to message heuristics. reqwest wraps hyper,
        // which wraps io::Error for transport-level failures.
        let mut source = std::error::Error::source(&e);
        while let Some(inner) = source {
            if inner
                .to_string()
                .contains("audio-engine-core: remote address rejected")
            {
                return NetworkError::Other("remote address rejected by policy".to_string());
            }
            if let Some(io) = inner.downcast_ref::<std::io::Error>() {
                if let Some(classified) = classify_io_error_kind(io.kind()) {
                    return classified;
                }
            }
            source = inner.source();
        }

        classify_reqwest_error_by_message(&e)
    }
}

/// Last-resort classification from the rendered error text.
///
/// Only reached when no io::Error in the source chain carried a stable
/// [`std::io::ErrorKind`]. This depends on reqwest/hyper message wording and
/// may miss on dependency upgrades; misses degrade to the non-retried
/// [`NetworkError::Other`], never to a spurious retry.
#[cfg(feature = "http")]
fn classify_reqwest_error_by_message(e: &reqwest::Error) -> NetworkError {
    let text = e.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("connection reset") {
        NetworkError::ConnectionReset
    } else if e.is_connect() && (lower.contains("dns") || lower.contains("resolve")) {
        NetworkError::DnsFailure(text)
    } else if lower.contains("tls") || lower.contains("certificate") {
        NetworkError::TlsError(text)
    } else if lower.contains("audio-engine-core: remote address rejected") {
        NetworkError::Other("remote address rejected by policy".to_string())
    } else {
        NetworkError::Other(text)
    }
}

#[cfg(feature = "http")]
impl std::fmt::Display for NetworkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetworkError::HttpTimeout => write!(f, "HTTP timeout"),
            NetworkError::ConnectionReset => write!(f, "connection reset"),
            NetworkError::HttpStatus(status) => write!(f, "HTTP status {}", status),
            NetworkError::RangeNotSupported { status } => {
                write!(
                    f,
                    "server ignored byte-range request (HTTP status {status})"
                )
            }
            NetworkError::InvalidRangeResponse(error) => {
                write!(f, "invalid HTTP Range response: {error}")
            }
            NetworkError::DnsFailure(e) => write!(f, "DNS failure: {}", e),
            NetworkError::TlsError(e) => write!(f, "TLS error: {}", e),
            NetworkError::Cancelled => write!(f, "Decode cancelled"),
            NetworkError::Other(e) => write!(f, "{}", e),
        }
    }
}

/// Cooperative cancellation handle shared with a running decode operation.
///
/// The token owns the cancel protocol: clone it to whichever thread should be
/// able to stop the decode and call [`Self::cancel`]. Callers do not need to
/// build or share an `AtomicBool` themselves, and cannot observe or mutate the
/// flag through any other path.
#[derive(Clone, Debug, Default)]
pub struct DecodeCancelToken {
    cancelled: Arc<AtomicBool>,
}

impl DecodeCancelToken {
    /// Create a fresh, uncancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adopt an existing shared cancellation flag.
    ///
    /// Only for interoperating with a caller that already owns the flag — for
    /// example an application-wide task registry. Prefer [`Self::new`], which
    /// keeps the flag private to the token.
    pub fn from_flag(cancelled: Arc<AtomicBool>) -> Self {
        Self { cancelled }
    }

    /// Signal every holder of this token to stop as soon as possible.
    ///
    /// Cancellation is one-way; a token cannot be un-cancelled.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Returns `true` once the underlying flag has been set, signalling that
    /// the decode should stop as soon as possible.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Errors returned by the streaming decoder.
#[derive(Error, Debug)]
pub enum DecoderError {
    /// Local source or temporary download storage I/O failed.
    #[error("Failed to open file: {0}")]
    FileOpen(#[from] std::io::Error),
    /// An HTTP(S) source failed. Only constructible with the `http` feature.
    #[cfg(feature = "http")]
    #[error("Network error: {0}")]
    Network(NetworkError),
    /// The container format is not supported.
    #[error("Unsupported format")]
    UnsupportedFormat,
    /// No decodable audio track was found in the container.
    #[error("No audio track found")]
    NoAudioTrack,
    /// The codec failed to decode a packet.
    #[error("Decoder error: {0}")]
    Decoder(String),
    /// Format probing failed.
    #[error("Probe error: {0}")]
    Probe(String),
    /// The source kind was recognized but the build does not include the crate
    /// feature that implements it.
    ///
    /// This is a build-configuration outcome, not a property of the media, so it
    /// is deliberately distinct from [`Self::UnsupportedFormat`] and
    /// [`Self::Probe`]: retrying, re-encoding, or probing differently can never
    /// make it succeed.
    #[error("{source_kind} sources require the `{feature}` feature of audio-engine-core")]
    FeatureUnavailable {
        /// Source kind name shown in the diagnostic (e.g. `http`).
        source_kind: &'static str,
        /// Missing Cargo feature name shown in the diagnostic (e.g. `http`).
        feature: &'static str,
    },
    /// The decode was cancelled via a [`DecodeCancelToken`].
    #[error("Decode cancelled")]
    Canceled,
}

#[cfg(feature = "http")]
// `attempt` indexes NETWORK_BACKOFF_DELAYS, a different array than the loop range.
#[allow(clippy::needless_range_loop)]
pub(super) fn with_network_retry<T, F>(operation_name: &str, mut op: F) -> Result<T, NetworkError>
where
    F: FnMut() -> Result<T, NetworkError>,
{
    with_retry(operation_name, &mut op, NetworkError::is_retriable)
}

#[cfg(feature = "http")]
pub(super) fn with_network_retry_classified<T, E, F, C>(
    operation_name: &str,
    mut op: F,
    is_retriable: C,
) -> Result<T, E>
where
    E: std::fmt::Display,
    F: FnMut() -> Result<T, E>,
    C: Fn(&E) -> bool,
{
    with_retry(operation_name, &mut op, is_retriable)
}

#[cfg(feature = "http")]
pub(super) fn with_stream_reconnect_retry<T, F>(
    operation_name: &str,
    cancel_token: Option<&DecodeCancelToken>,
    mut op: F,
) -> Result<T, NetworkError>
where
    F: FnMut() -> Result<T, NetworkError>,
{
    with_stream_reconnect_retry_delays(
        operation_name,
        cancel_token,
        &STREAM_RECONNECT_BACKOFF_DELAYS,
        &mut op,
    )
}

#[cfg(feature = "http")]
pub(super) fn with_stream_reconnect_retry_delays<T, F>(
    operation_name: &str,
    cancel_token: Option<&DecodeCancelToken>,
    delays: &[Duration],
    op: &mut F,
) -> Result<T, NetworkError>
where
    F: FnMut() -> Result<T, NetworkError>,
{
    let total_attempts = delays.len() + 1;
    for attempt in 0..total_attempts {
        if cancel_token.is_some_and(DecodeCancelToken::is_cancelled) {
            return Err(NetworkError::Cancelled);
        }
        match op() {
            Ok(value) => return Ok(value),
            Err(error) if error.is_mid_stream_retriable() && attempt < delays.len() => {
                let delay = delays[attempt];
                log::warn!(
                    "{} attempt {} failed ({}), reconnecting in {:?}",
                    operation_name,
                    attempt + 1,
                    error,
                    delay
                );
                if !sleep_with_cancel(delay, cancel_token) {
                    return Err(NetworkError::Cancelled);
                }
            }
            Err(error) => return Err(error),
        }
    }

    unreachable!("stream reconnect loop returns on success or final error")
}

#[cfg(feature = "http")]
fn sleep_with_cancel(delay: Duration, cancel_token: Option<&DecodeCancelToken>) -> bool {
    let deadline = std::time::Instant::now() + delay;
    loop {
        if cancel_token.is_some_and(DecodeCancelToken::is_cancelled) {
            return false;
        }
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            return true;
        };
        if remaining.is_zero() {
            return true;
        }
        std::thread::sleep(remaining.min(CANCEL_POLL_INTERVAL));
    }
}

#[cfg(feature = "http")]
// `attempt` indexes NETWORK_BACKOFF_DELAYS, a different array than the loop range.
#[allow(clippy::needless_range_loop)]
fn with_retry<T, E, F, C>(operation_name: &str, op: &mut F, is_retriable: C) -> Result<T, E>
where
    E: std::fmt::Display,
    F: FnMut() -> Result<T, E>,
    C: Fn(&E) -> bool,
{
    for attempt in 0..NETWORK_MAX_ATTEMPTS {
        match op() {
            Ok(value) => return Ok(value),
            Err(e) if is_retriable(&e) && attempt < NETWORK_BACKOFF_DELAYS.len() => {
                let delay = NETWORK_BACKOFF_DELAYS[attempt];
                log::warn!(
                    "{} attempt {} failed ({}), retrying in {:?}",
                    operation_name,
                    attempt + 1,
                    e,
                    delay
                );
                std::thread::sleep(delay);
            }
            Err(e) => return Err(e),
        }
    }

    unreachable!("network retry loop returns on success or final error")
}

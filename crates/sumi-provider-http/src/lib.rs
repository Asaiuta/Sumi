//! Shared response limits and transport errors for native provider clients.
//! Callers supply the configured client and own cancellation and retries.

#[cfg(feature = "test-support")]
pub mod test_support;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Authentication required: {0}")]
    Unauthorized(String),
    #[error("Provider rate limited: {0}")]
    RateLimited(String),
    #[error("Provider failed: {0}")]
    Upstream(String),
    #[error("{0}")]
    Failed(String),
}

use reqwest::Response;
use serde::de::DeserializeOwned;

const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

pub async fn decode_json<T: DeserializeOwned>(
    mut response: Response,
    provider: &str,
) -> Result<T, ApiError> {
    let body = read_bounded_body(&mut response, provider).await?;
    serde_json::from_slice(&body)
        .map_err(|error| ApiError::Upstream(format!("Invalid {provider} response: {error}")))
}

pub async fn decode_text(mut response: Response, provider: &str) -> Result<String, ApiError> {
    let body = read_bounded_body(&mut response, provider).await?;
    String::from_utf8(body)
        .map_err(|error| ApiError::Upstream(format!("Invalid {provider} text response: {error}")))
}

pub async fn decode_bytes(mut response: Response, provider: &str) -> Result<Vec<u8>, ApiError> {
    read_bounded_body(&mut response, provider).await
}

async fn read_bounded_body(response: &mut Response, provider: &str) -> Result<Vec<u8>, ApiError> {
    if !response.status().is_success() {
        let status = response.status();
        let message = format!("{provider} returned HTTP {status}");
        return match status.as_u16() {
            401 | 403 => Err(ApiError::Unauthorized(message)),
            429 => Err(ApiError::RateLimited(message)),
            _ => Err(ApiError::Upstream(message)),
        };
    }
    let expected = response.content_length().unwrap_or_default();
    if expected > MAX_RESPONSE_BYTES {
        return Err(ApiError::Upstream(format!(
            "{provider} response is too large"
        )));
    }

    let mut body = Vec::with_capacity(expected as usize);
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        ApiError::Upstream(format!("Could not read {provider} response: {error}"))
    })? {
        if body.len().saturating_add(chunk.len()) as u64 > MAX_RESPONSE_BYTES {
            return Err(ApiError::Upstream(format!(
                "{provider} response is too large"
            )));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::{ApiError, MAX_RESPONSE_BYTES, decode_json};
    use reqwest::Client;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    #[tokio::test]
    async fn rejects_oversized_content_length_before_reading_the_body() {
        let (endpoint, server) = serve_response(format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_RESPONSE_BYTES + 1
        ));
        let response = Client::new().get(endpoint).send().await.unwrap();
        assert!(matches!(
            decode_json::<serde_json::Value>(response, "fixture").await,
            Err(ApiError::Upstream(message)) if message.contains("too large")
        ));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn bounds_chunked_responses_without_content_length() {
        let (endpoint, server) = serve_chunked_response();
        let response = Client::new().get(endpoint).send().await.unwrap();
        assert!(matches!(
            decode_json::<serde_json::Value>(response, "fixture").await,
            Err(ApiError::Upstream(message)) if message.contains("too large")
        ));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn classifies_auth_rate_limit_and_other_http_statuses() {
        for (status, expected) in [
            ("401 Unauthorized", "unauthorized"),
            ("403 Forbidden", "unauthorized"),
            ("429 Too Many Requests", "rate-limited"),
            ("503 Service Unavailable", "upstream"),
        ] {
            let (endpoint, server) = serve_response(format!(
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ));
            let response = Client::new().get(endpoint).send().await.unwrap();
            let result = decode_json::<serde_json::Value>(response, "fixture").await;
            server.join().unwrap();

            match expected {
                "unauthorized" => assert!(matches!(result, Err(ApiError::Unauthorized(_)))),
                "rate-limited" => assert!(matches!(result, Err(ApiError::RateLimited(_)))),
                _ => assert!(matches!(result, Err(ApiError::Upstream(_)))),
            }
        }
    }

    fn serve_response(response: String) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
        });
        (endpoint, server)
    }

    fn serve_chunked_response() -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .unwrap();

            let chunk = [b'x'; 64 * 1024];
            let mut remaining = MAX_RESPONSE_BYTES as usize + 1;
            while remaining > 0 {
                let length = remaining.min(chunk.len());
                write!(stream, "{length:x}\r\n").unwrap();
                stream.write_all(&chunk[..length]).unwrap();
                stream.write_all(b"\r\n").unwrap();
                remaining -= length;
            }
            stream.write_all(b"0\r\n\r\n").unwrap();
        });
        (endpoint, server)
    }
}

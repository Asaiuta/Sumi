use thiserror::Error;

#[derive(Debug, Error)]
pub enum NcmApiError {
    #[error("NCM transport failed: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("NCM request is invalid: {0}")]
    InvalidRequest(String),
    #[error("NCM request header is invalid")]
    InvalidHeader(#[from] reqwest::header::InvalidHeaderValue),
    #[error("NCM response decoding failed: {0}")]
    Decode(#[from] serde_json::Error),
    #[error(
        "NCM response decoding failed for {path} (HTTP {http_status}, content type {content_type:?}, {body_bytes} bytes): {source}"
    )]
    ResponseDecode {
        path: String,
        http_status: u16,
        content_type: Option<String>,
        body_bytes: usize,
        #[source]
        source: serde_json::Error,
    },
    #[error("NCM cryptographic operation failed: {0}")]
    Crypto(String),
    #[error("NCM API rejected the request (HTTP {http_status}, code {api_code:?}): {message}")]
    Api {
        http_status: u16,
        api_code: Option<i64>,
        message: String,
    },
    #[error("NCM returned a response that is not a JSON object")]
    InvalidResponse,
}

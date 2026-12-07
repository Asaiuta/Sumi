use super::{super::AppError, super::jobs::Cancellation, CoverArt};
use std::{sync::Arc, time::Duration};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
pub(crate) const MAX_ARTWORK_BYTES: usize = 16 * 1024 * 1024;

pub(crate) async fn fetch(
    url: &str,
    max_bytes: usize,
    cancellation: &Cancellation,
) -> Result<Option<CoverArt>, AppError> {
    let client =
        super::super::transfer_client::remote_artwork_client().map_err(AppError::Failed)?;
    fetch_with_client(url, max_bytes, cancellation, client).await
}

pub(crate) async fn fetch_with_client(
    url: &str,
    max_bytes: usize,
    cancellation: &Cancellation,
    client: reqwest::Client,
) -> Result<Option<CoverArt>, AppError> {
    let url =
        reqwest::Url::parse(url).map_err(|_| AppError::InvalidInput("Invalid cover URL".into()))?;
    super::super::transfer_client::validate_remote_artwork(&url).map_err(AppError::InvalidInput)?;
    let mut response = tokio::select! {
        _ = cancellation.cancelled() => return Err(AppError::Cancelled),
        response = client.get(url.clone()).timeout(REQUEST_TIMEOUT).send() => {
            response.map_err(request_error)?
        }
    };
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size > max_bytes as u64)
    {
        return Err(AppError::Upstream(
            "Invalid or oversized cover response".into(),
        ));
    }
    let mime_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
        .split(';')
        .next()
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    loop {
        let chunk = tokio::select! {
            _ = cancellation.cancelled() => return Err(AppError::Cancelled),
            chunk = response.chunk() => {
                chunk.map_err(request_error)?
            }
        };
        let Some(chunk) = chunk else {
            break;
        };
        if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
            return Err(AppError::Upstream("Cover exceeds the size limit".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    bytes.shrink_to_fit();
    Ok(Some(CoverArt {
        id: url.to_string(),
        mime_type,
        bytes: Arc::from(bytes),
    }))
}

fn request_error(error: reqwest::Error) -> AppError {
    if error.is_timeout() {
        AppError::Timeout("Cover request timed out".into())
    } else {
        AppError::Upstream("Cover request failed".into())
    }
}

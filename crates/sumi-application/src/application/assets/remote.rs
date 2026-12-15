use super::{super::AppError, super::jobs::Cancellation, CoverArt};
use std::{sync::Arc, time::Duration};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
pub(crate) const MAX_ARTWORK_BYTES: usize = 16 * 1024 * 1024;

pub(crate) async fn fetch(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
    cancellation: &Cancellation,
) -> Result<Option<CoverArt>, AppError> {
    fetch_with_client(url, max_bytes, cancellation, client.clone()).await
}

pub(crate) async fn fetch_with_client(
    url: &str,
    max_bytes: usize,
    cancellation: &Cancellation,
    client: reqwest::Client,
) -> Result<Option<CoverArt>, AppError> {
    fetch_range_with_client(url, max_bytes, cancellation, client, None).await
}

pub(crate) async fn fetch_range_with_client(
    url: &str,
    max_bytes: usize,
    cancellation: &Cancellation,
    client: reqwest::Client,
    range: Option<std::ops::Range<u64>>,
) -> Result<Option<CoverArt>, AppError> {
    let url =
        reqwest::Url::parse(url).map_err(|_| AppError::InvalidInput("Invalid cover URL".into()))?;
    super::super::transfer_client::validate_remote_artwork(&url).map_err(AppError::InvalidInput)?;
    crate::http_policy::validate_public_destination(&url)
        .await
        .map_err(AppError::InvalidInput)?;
    request_artwork(client, url, max_bytes, cancellation, range).await
}

async fn request_artwork(
    client: reqwest::Client,
    url: reqwest::Url,
    max_bytes: usize,
    cancellation: &Cancellation,
    range: Option<std::ops::Range<u64>>,
) -> Result<Option<CoverArt>, AppError> {
    let mut request = client.get(url.clone()).timeout(REQUEST_TIMEOUT);
    let max_bytes = if let Some(range) = &range {
        let length = range
            .end
            .checked_sub(range.start)
            .filter(|length| *length > 0 && *length <= max_bytes as u64)
            .ok_or_else(|| AppError::InvalidInput("Invalid artwork byte range".into()))?;
        request = request.header(
            reqwest::header::RANGE,
            format!("bytes={}-{}", range.start, range.end - 1),
        );
        length as usize
    } else {
        max_bytes
    };
    let mut response = tokio::select! {
        _ = cancellation.cancelled() => return Err(AppError::Cancelled),
        response = request.send() => {
            response.map_err(request_error)?
        }
    };
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if let Some(range) = &range {
        let prefix = format!("bytes {}-{}/", range.start, range.end - 1);
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
            || !response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix(&prefix))
                .is_some_and(|total| {
                    total == "*" || total.parse::<u64>().is_ok_and(|total| total >= range.end)
                })
        {
            return Err(AppError::Upstream("Invalid artwork range response".into()));
        }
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
    if range.is_some() && bytes.len() != max_bytes {
        return Err(AppError::Upstream(
            "Incomplete artwork range response".into(),
        ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn range_response(
        status: &str,
        content_range: &str,
        body: &str,
    ) -> Result<Option<CoverArt>, AppError> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Range: {content_range}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let byte = socket.read_u8().await.unwrap();
                request.push(byte);
                assert!(request.len() < 4096);
            }
            assert!(
                String::from_utf8(request)
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("range: bytes=100-103\r\n")
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let result = request_artwork(
            client,
            format!("http://{address}/clip.mp4").parse().unwrap(),
            1024,
            &Cancellation::default(),
            Some(100..104),
        )
        .await;
        tokio::time::timeout(REQUEST_TIMEOUT, server)
            .await
            .expect("artwork fixture received no request")
            .unwrap();
        result
    }

    #[tokio::test]
    async fn media_range_checks_status_coordinates_and_complete_body() {
        let cover = range_response("206 Partial Content", "bytes 100-103/200", "data")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&*cover.bytes, b"data");
        for (status, range, body) in [
            ("200 OK", "bytes 100-103/200", "data"),
            ("206 Partial Content", "bytes 0-3/200", "data"),
            ("206 Partial Content", "bytes 100-103/103", "data"),
            ("206 Partial Content", "bytes 100-103/invalid", "data"),
            ("206 Partial Content", "bytes 100-103/200", "dat"),
            ("206 Partial Content", "bytes 100-103/200", "extra"),
        ] {
            assert!(
                range_response(status, range, body).await.is_err(),
                "{status} {range} {body}"
            );
        }
    }
}

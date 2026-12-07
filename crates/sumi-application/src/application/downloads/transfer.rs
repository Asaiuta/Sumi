use super::MAX_FILE_BYTES;
use crate::application::{AppError, jobs::Cancellation};
use parking_lot::Mutex;
use reqwest::{Client, StatusCode, header};
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

pub(crate) struct Meter {
    pub received: AtomicU64,
    pub total: AtomicU64,
    job_id: i64,
    updates: watch::Sender<super::Progress>,
    last_update: Mutex<Option<std::time::Instant>>,
}
impl Default for Meter {
    fn default() -> Self {
        Self::new(0)
    }
}
impl Meter {
    pub(crate) fn new(job_id: i64) -> Self {
        let (updates, _) = watch::channel(super::Progress {
            job_id,
            ..Default::default()
        });
        Self {
            received: AtomicU64::new(0),
            total: AtomicU64::new(0),
            job_id,
            updates,
            last_update: Mutex::new(None),
        }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<super::Progress> {
        self.updates.subscribe()
    }

    pub(crate) fn update(&self, received: u64, total: u64) {
        self.received.store(received, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        let now = std::time::Instant::now();
        let mut last_update = self.last_update.lock();
        if last_update.is_none_or(|last| now.duration_since(last) >= Duration::from_millis(200))
            || (total > 0 && received >= total)
        {
            self.updates.send_replace(super::Progress {
                job_id: self.job_id,
                received,
                total,
            });
            *last_update = Some(now);
        }
    }
}
pub(crate) struct Resume {
    pub validator: Option<String>,
}
/// Only an expired signed URL permits the worker to resolve once more.
#[derive(Debug, thiserror::Error)]
pub(super) enum TransferError {
    #[error("The download URL has expired: HTTP {0}")]
    ExpiredUrl(StatusCode),
    #[error(transparent)]
    Failed(#[from] AppError),
}

impl From<TransferError> for AppError {
    fn from(error: TransferError) -> Self {
        match error {
            TransferError::ExpiredUrl(status) => {
                Self::Upstream(format!("The download URL has expired: HTTP {status}"))
            }
            TransferError::Failed(error) => error,
        }
    }
}

pub(crate) struct Received {
    pub bytes: u64,
    pub extension: String,
}

pub(crate) struct Transfer<'a> {
    pub client: &'a Client,
    pub url: &'a str,
    pub path: &'a Path,
    pub meter: &'a Meter,
    pub cancel: &'a Cancellation,
    pub idle: Duration,
    pub maximum: u64,
}

/// The caller supplies the destination-checked client; fixtures inject a loopback
/// client here. No production host-policy bypass exists.
pub(super) async fn download(
    transfer: Transfer<'_>,
    resume: &mut Resume,
    checkpoint: impl Fn(
        Option<String>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<(), AppError>> + Send>,
    >,
) -> Result<Received, TransferError> {
    let Transfer {
        client,
        url,
        path,
        meter,
        cancel,
        idle,
        maximum,
    } = transfer;
    let existing = match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => meta.len(),
        Ok(_) => {
            return Err(AppError::Failed("Download temporary is not a regular file".into()).into());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(io(error).into()),
    };
    let mut start = if resume.validator.is_some() {
        existing
    } else {
        0
    };
    for retry in 0..2 {
        cancel.check()?;
        let mut request = client.get(url).header(header::ACCEPT_ENCODING, "identity");
        if start > 0 {
            request = request
                .header(header::RANGE, format!("bytes={start}-"))
                .header(
                    header::IF_RANGE,
                    resume.validator.as_deref().unwrap_or_default(),
                );
        }
        let mut response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled.into()),
            response = tokio::time::timeout(idle, request.send()) => {
                response
                    .map_err(|_| AppError::Timeout("Download response timed out".into()))?
                    .map_err(|error| {
                        AppError::Failed(format!("Download request: {}", error.without_url()))
                    })?
            }
        };
        let code = response.status();
        if code == StatusCode::FORBIDDEN || code == StatusCode::GONE {
            return Err(TransferError::ExpiredUrl(code));
        }
        if code == StatusCode::RANGE_NOT_SATISFIABLE && retry == 0 {
            start = 0;
            resume.validator = None;
            continue;
        }
        if !code.is_success() {
            return Err(
                AppError::Upstream(format!("Download response HTTP: {}", code.as_u16())).into(),
            );
        }
        let content = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ["html", "json", "xml"]
            .iter()
            .any(|kind| content.contains(kind))
        {
            return Err(AppError::Upstream("The download response is not audio".into()).into());
        }
        let validator = response
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.starts_with("W/"))
            .or_else(|| {
                response
                    .headers()
                    .get(header::LAST_MODIFIED)
                    .and_then(|v| v.to_str().ok())
            })
            .filter(|v| v.len() <= 1024)
            .map(str::to_owned);
        let (append, total) = if code == StatusCode::PARTIAL_CONTENT {
            let range = response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_range);
            match range {
                Some((offset, end, total))
                    if start > 0
                        && offset == start
                        && end >= offset
                        && end.checked_add(1) == Some(total)
                        && validator == resume.validator
                        && validator.is_some() =>
                {
                    (true, Some(total))
                }
                _ if retry == 0 => {
                    start = 0;
                    resume.validator = None;
                    continue;
                }
                _ => return Err(AppError::Upstream("Invalid download Content-Range".into()).into()),
            }
        } else {
            start = 0;
            (false, response.content_length())
        };
        if total.is_some_and(|v| v > maximum.min(MAX_FILE_BYTES))
            || start > maximum.min(MAX_FILE_BYTES)
        {
            return Err(AppError::Failed("A download cannot exceed 2 GiB".into()).into());
        }
        // Persist the identity only after the old partial has been truncated.
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(!append)
            .append(append)
            .open(path)
            .await
            .map_err(io)?;
        resume.validator = validator;
        checkpoint(resume.validator.clone()).await?;
        meter.update(start, total.unwrap_or(0));
        let mut extension = extension(&content, url);
        let mut received = start;
        let mut first = start == 0;
        loop {
            let chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    file.flush().await.map_err(io)?;
                    return Err(AppError::Cancelled.into());
                }
                chunk = tokio::time::timeout(idle, response.chunk()) => {
                    chunk
                        .map_err(|_| AppError::Timeout("The download stalled".into()))?
                        .map_err(|error| {
                            AppError::Failed(format!("Download body: {}", error.without_url()))
                        })?
                }
            };
            let Some(chunk) = chunk else { break };
            if chunk.is_empty() {
                continue;
            }
            if first && matches!(chunk[0], b'<' | b'{' | b'[') {
                return Err(AppError::Upstream("The download response is not audio".into()).into());
            }
            first = false;
            received = received
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| AppError::Failed("Download size overflow".into()))?;
            if received > maximum.min(MAX_FILE_BYTES) || total.is_some_and(|v| received > v) {
                return Err(
                    AppError::Failed("Download exceeds declared size or limit".into()).into(),
                );
            }
            file.write_all(&chunk).await.map_err(io)?;
            meter.update(received, total.unwrap_or(0));
        }
        if received == 0 || total.is_some_and(|v| v != received) {
            return Err(AppError::Upstream("The download is empty or incomplete".into()).into());
        }
        file.flush().await.map_err(io)?;
        file.sync_all().await.map_err(io)?;
        cancel.check()?;
        // CDN URLs and generic content types need not identify the container.
        let mut prefix = [0; 12];
        let count = tokio::fs::File::open(path)
            .await
            .map_err(io)?
            .read(&mut prefix)
            .await
            .map_err(io)?;
        let prefix = &prefix[..count];
        if prefix.starts_with(b"fLaC") {
            extension = "flac".into();
        } else if prefix.get(4..8) == Some(b"ftyp") {
            extension = "m4a".into();
        } else if prefix.starts_with(b"OggS") {
            extension = "ogg".into();
        } else if prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"WAVE") {
            extension = "wav".into();
        }
        return Ok(Received {
            bytes: received,
            extension,
        });
    }
    Err(AppError::Upstream("Could not resume the download".into()).into())
}

fn parse_range(value: &str) -> Option<(u64, u64, u64)> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?, total.parse().ok()?))
}
fn extension(content: &str, url: &str) -> String {
    match content.split(';').next().unwrap_or_default().trim() {
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/aac" => "aac",
        "audio/wav" | "audio/x-wav" => "wav",
        _ => {
            let path = url.split('?').next().unwrap_or_default();
            path.rsplit('.')
                .next()
                .filter(|v| ["mp3", "flac", "m4a", "ogg", "aac", "wav"].contains(v))
                .unwrap_or("mp3")
        }
    }
    .into()
}
fn io(error: std::io::Error) -> AppError {
    AppError::Failed(format!("Download file operation failed: {error}"))
}

#[cfg(test)]
mod tests;

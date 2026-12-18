use super::{
    super::AppError, super::cache, super::jobs::Cancellation, super::state::AppState, CoverArt,
};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const LRU_TOUCH_INTERVAL: Duration = Duration::from_secs(60);
const TRIM_WRITE_INTERVAL: u64 = 32;
const TRIM_LARGE_WRITE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_ARTWORK_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn cache_path(url: &str, dir: &Path) -> PathBuf {
    dir.join(format!("{:x}.bin", Sha256::digest(url.as_bytes())))
}

fn sniff_mime_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        "image/avif"
    } else {
        "application/octet-stream"
    }
}

pub(super) async fn read_cached(url: &str, dir: &Path, max_bytes: usize) -> Option<CoverArt> {
    use tokio::io::AsyncReadExt;
    let file = cache_path(url, dir);
    let dir_meta = tokio::fs::symlink_metadata(dir).await.ok()?;
    if cache::is_link(&dir_meta) {
        return None;
    }
    let meta = tokio::fs::symlink_metadata(&file).await.ok()?;
    if !meta.is_file() || cache::is_link(&meta) {
        return None;
    }
    let size = meta.len();
    if !(1..=max_bytes as u64).contains(&size) {
        return None;
    }
    let input = tokio::fs::File::open(&file).await.ok()?;
    let mut bytes = Vec::with_capacity(size as usize);
    input
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() as u64 != size {
        return None;
    }
    let should_touch = meta
        .modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age >= LRU_TOUCH_INTERVAL);
    if should_touch {
        let touch_path = file.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(opened) = std::fs::OpenOptions::new().write(true).open(&touch_path) {
                let _ = opened.set_modified(SystemTime::now());
            }
        })
        .await;
    }
    let mime_type = sniff_mime_type(&bytes).to_owned();
    Some(CoverArt {
        id: url.to_owned(),
        mime_type,
        bytes: Arc::from(bytes),
    })
}

pub(super) async fn write_cached(
    url: &str,
    dir: &Path,
    bytes: Arc<[u8]>,
    state: Arc<AppState>,
    epoch: u64,
    cancel: Cancellation,
) -> Result<(), AppError> {
    let dest = cache_path(url, dir);
    let dir = dir.to_path_buf();
    let byte_len = bytes.len();
    tokio::task::spawn_blocking(move || {
        {
            // Hold shared lock so concurrent thumbnail writes proceed in parallel
            // while still serializing exclusively against cache clears.
            let _read = state.player_shared.cache_writes.read();
            cancel.check()?;
            if state.online.cover_cache_epoch.load(Ordering::Acquire) != epoch {
                return Ok(());
            }
            std::fs::create_dir_all(&dir).map_err(|error| AppError::Failed(error.to_string()))?;
            let metadata = std::fs::symlink_metadata(&dir)
                .map_err(|error| AppError::Failed(error.to_string()))?;
            if cache::is_link(&metadata) {
                return Err(AppError::Failed(format!(
                    "Cache directory is a link: {}",
                    dir.display()
                )));
            }
            crate::atomic_file::write(&dest, &bytes).map_err(AppError::Failed)?;
        }
        let writes = state
            .online
            .remote_cover_writes
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        if writes.is_multiple_of(TRIM_WRITE_INTERVAL) || byte_len >= TRIM_LARGE_WRITE_BYTES {
            let _trim = state.player_shared.cache_writes.write();
            if state.online.cover_cache_epoch.load(Ordering::Acquire) == epoch {
                cache::trim_remote_covers(
                    &dir,
                    cache::REMOTE_COVER_LIMIT_BYTES,
                    cache::REMOTE_COVER_MAX_ENTRIES,
                    &Cancellation::default(),
                )?;
            }
        }
        Ok(())
    })
    .await
    .map_err(|error| AppError::Failed(error.to_string()))?
}

pub(super) async fn fetch_cached(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
    dir: &Path,
    state: Arc<AppState>,
    epoch: u64,
    cancellation: &Cancellation,
) -> Result<Option<CoverArt>, AppError> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| AppError::InvalidInput("Invalid cover URL".into()))?;
    super::super::transfer_client::validate_remote_artwork(&parsed)
        .map_err(AppError::InvalidInput)?;
    let key = parsed.as_str();
    if let Some(cached) = read_cached(key, dir, max_bytes).await {
        return Ok(Some(cached));
    }
    let fetched = fetch(client, url, max_bytes, cancellation).await?;
    if let Some(cover) = &fetched
        && !cover.bytes.is_empty()
        && let Err(error) = write_cached(
            key,
            dir,
            cover.bytes.clone(),
            state,
            epoch,
            cancellation.clone(),
        )
        .await
    {
        log::warn!("Remote cover cache write: {error}");
    }
    Ok(fetched)
}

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

    #[tokio::test]
    async fn remote_cover_disk_cache_round_trips_sniffs_mime_and_respects_clear_epoch() {
        let root =
            std::env::temp_dir().join(format!("sumi-remote-cover-unit-{}", rand::random::<u64>()));
        let dir = root.join(cache::REMOTE_COVER_DIRECTORY);
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 5, 1);
        let url = "https://covers.example.test/album.png";
        let png: Arc<[u8]> = Arc::from(b"\x89PNG\r\n\x1a\nfake-png-body".as_slice());

        // Stale epoch write is skipped so a pre-clear fetch cannot repopulate cache.
        state.online.cover_cache_epoch.store(2, Ordering::Release);
        write_cached(
            url,
            &dir,
            png.clone(),
            state.clone(),
            1,
            Cancellation::default(),
        )
        .await
        .unwrap();
        assert!(read_cached(url, &dir, MAX_ARTWORK_BYTES).await.is_none());

        // Matching epoch writes atomically and subsequent hit reads bytes + sniffed mime.
        write_cached(
            url,
            &dir,
            png.clone(),
            state.clone(),
            2,
            Cancellation::default(),
        )
        .await
        .unwrap();
        let cached = read_cached(url, &dir, MAX_ARTWORK_BYTES)
            .await
            .expect("written remote cover should hit disk cache");
        assert_eq!(cached.id, url);
        assert_eq!(cached.mime_type, "image/png");
        assert_eq!(&*cached.bytes, &*png);

        // Private / invalid URLs are still rejected before consulting disk cache.
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let rejected = fetch_cached(
            &client,
            "http://127.0.0.1/private.png",
            MAX_ARTWORK_BYTES,
            &dir,
            state.clone(),
            2,
            &Cancellation::default(),
        )
        .await;
        assert!(matches!(rejected, Err(AppError::InvalidInput(_))));

        // Public URL already on disk returns without making any network call.
        let hit = fetch_cached(
            &client,
            url,
            MAX_ARTWORK_BYTES,
            &dir,
            state,
            2,
            &Cancellation::default(),
        )
        .await
        .unwrap()
        .expect("disk cache hit should avoid network fetch");
        assert_eq!(&*hit.bytes, &*png);

        let _ = std::fs::remove_dir_all(root);
    }
}

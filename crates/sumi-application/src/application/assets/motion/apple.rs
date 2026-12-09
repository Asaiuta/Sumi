use super::{AppError, Cancellation, MAX_CLIP_BYTES, MotionTrack, remote};
use crate::application::{cache, state::AppState, transfer_client};
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

mod parse;
use parse::{media_parts, variant, video_url};

const DOCUMENT_LIMIT: usize = 4 * 1024 * 1024;

fn allowed(url: &Url) -> bool {
    transfer_client::https(url)
        && url.host_str().is_some_and(|host| {
            matches!(host, "itunes.apple.com" | "music.apple.com")
                || host.ends_with(".mzstatic.com")
                || host.ends_with(".itunes.apple.com")
        })
}

async fn get(
    url: &Url,
    limit: usize,
    cancel: &Cancellation,
) -> Result<Option<Arc<[u8]>>, AppError> {
    get_part(url, limit, cancel, None).await
}

async fn get_part(
    url: &Url,
    limit: usize,
    cancel: &Cancellation,
    range: Option<std::ops::Range<u64>>,
) -> Result<Option<Arc<[u8]>>, AppError> {
    if !allowed(url) {
        return Err(AppError::Upstream(
            "Unexpected Apple artwork destination".into(),
        ));
    }
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            transfer_client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    if attempt.previous().len() < 4 && allowed(attempt.url()) {
                        attempt.follow()
                    } else {
                        attempt.stop()
                    }
                }))
                .build()
                .map_err(|e| e.to_string())
        })
        .clone()
        .map_err(AppError::Failed)?;
    Ok(
        remote::fetch_range_with_client(url.as_str(), limit, cancel, client, range)
            .await?
            .map(|asset| asset.bytes),
    )
}

fn format_error() -> AppError {
    AppError::Upstream("Unrecognized Apple artwork response".into())
}
fn join(url: &Url, path: &str) -> Result<Url, AppError> {
    url.join(path).map_err(|_| format_error())
}
fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn collection(track: &MotionTrack, response: &Value) -> Option<u64> {
    let title = normalized(&track.title);
    let artist = normalized(&track.artist);
    if title.is_empty() || artist.is_empty() {
        return None;
    }
    response
        .get("results")?
        .as_array()?
        .iter()
        .filter_map(|song| {
            if normalized(song.get("trackName")?.as_str()?) != title
                || normalized(song.get("artistName")?.as_str()?) != artist
            {
                return None;
            }
            let album = normalized(song.get("collectionName")?.as_str()?);
            let duration = song
                .get("trackTimeMillis")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                / 1000;
            let delta = duration.abs_diff(u64::from(track.duration_secs));
            Some((
                (album != normalized(&track.album), delta),
                song.get("collectionId")?.as_u64()?,
            ))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, id)| id)
}

async fn clip(track: &MotionTrack, cancel: &Cancellation) -> Result<Option<Arc<[u8]>>, AppError> {
    static NEXT: tokio::sync::Mutex<Option<tokio::time::Instant>> =
        tokio::sync::Mutex::const_new(None);
    for country in ["hk", "tw", "us"] {
        let mut search = Url::parse("https://itunes.apple.com/search").unwrap();
        search
            .query_pairs_mut()
            .append_pair("term", &format!("{} {}", track.title, track.artist))
            .append_pair("entity", "song")
            .append_pair("limit", "10")
            .append_pair("country", country);
        {
            let mut next = NEXT.lock().await;
            if let Some(at) = *next {
                tokio::time::sleep_until(at).await;
            }
            *next = Some(tokio::time::Instant::now() + Duration::from_secs(3));
        }
        let Some(bytes) = get(&search, DOCUMENT_LIMIT, cancel).await? else {
            continue;
        };
        let results = serde_json::from_slice(&bytes).map_err(|_| format_error())?;
        let Some(id) = collection(track, &results) else {
            continue;
        };
        let album = Url::parse(&format!("https://music.apple.com/{country}/album/x/{id}"))
            .map_err(|_| format_error())?;
        let Some(page) = get(&album, DOCUMENT_LIMIT, cancel).await? else {
            continue;
        };
        let Some(master) = video_url(std::str::from_utf8(&page).map_err(|_| format_error())?)?
        else {
            continue;
        };
        let manifest = get(&master, DOCUMENT_LIMIT, cancel)
            .await?
            .ok_or_else(format_error)?;
        let selected = join(&master, &variant(&manifest)?)?;
        let media = get(&selected, DOCUMENT_LIMIT, cancel)
            .await?
            .ok_or_else(format_error)?;
        let parts = media_parts(&selected, &media)?;
        let mut clip = Vec::new();
        for part in parts {
            cancel.check()?;
            let remaining = MAX_CLIP_BYTES.saturating_sub(clip.len());
            if remaining == 0 {
                return Err(AppError::Upstream(
                    "Motion cover exceeds the size limit".into(),
                ));
            }
            let bytes = get_part(&part.url, remaining, cancel, part.range)
                .await?
                .ok_or_else(format_error)?;
            clip.extend_from_slice(&bytes);
        }
        return Ok(Some(clip.into()));
    }
    Ok(None)
}

pub(super) fn cache_path(track: &MotionTrack, dir: &Path) -> PathBuf {
    let identity = serde_json::to_vec(&(
        // Older entries fetched only the initialization URI and may contain no
        // media fragments. Never reuse those as complete motion clips.
        "complete-hls-v1",
        &track.title,
        &track.artist,
        &track.album,
        track.duration_secs,
    ))
    .expect("metadata strings serialize");
    dir.join(format!("{:x}.mp4", Sha256::digest(identity)))
}

pub(super) async fn cached(file: &Path) -> Option<Arc<[u8]>> {
    use tokio::io::AsyncReadExt;
    let input = tokio::fs::File::open(file).await.ok()?;
    let size = input.metadata().await.ok()?.len();
    if !(1..=MAX_CLIP_BYTES as u64).contains(&size) {
        return None;
    }
    let mut bytes = Vec::with_capacity(size as usize);
    input
        .take(MAX_CLIP_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    (bytes.len() as u64 == size && bytes.get(4..8) == Some(b"ftyp")).then(|| bytes.into())
}

async fn save(
    file: &Path,
    bytes: &[u8],
    state: Arc<AppState>,
    epoch: u64,
    cancel: Cancellation,
) -> Result<(), AppError> {
    let dest = file.to_owned();
    let bytes = bytes.to_vec();
    tokio::task::spawn_blocking(move || {
        let _write = state.player_shared.cache_writes.write();
        cancel.check()?;
        if state
            .online
            .motion_cache_epoch
            .load(std::sync::atomic::Ordering::Acquire)
            != epoch
        {
            return Ok(());
        }
        let dir = dest.parent().unwrap();
        std::fs::create_dir_all(dir).map_err(|error| AppError::Failed(error.to_string()))?;
        let metadata =
            std::fs::symlink_metadata(dir).map_err(|error| AppError::Failed(error.to_string()))?;
        if cache::is_link(&metadata) {
            return Err(AppError::Failed(format!(
                "Cache directory is a link: {}",
                dir.display()
            )));
        }
        crate::atomic_file::write(&dest, &bytes).map_err(AppError::Failed)?;
        let limit = state.online.online_settings.get().motion_cover_limit();
        cache::trim_motion_covers(dir, limit, &Cancellation::default())
    })
    .await
    .map_err(|error| AppError::Failed(error.to_string()))?
}

pub(super) async fn resolve(
    track: &MotionTrack,
    dir: &Path,
    cancel: &Cancellation,
    state: Arc<AppState>,
    epoch: u64,
) -> Result<Option<Arc<[u8]>>, AppError> {
    if track.title.trim().is_empty() || track.artist.trim().is_empty() {
        return Ok(None);
    }
    let file = cache_path(track, dir);
    if let Some(bytes) = cached(&file).await {
        return Ok(Some(bytes));
    }
    let bytes = clip(track, cancel).await?;
    if let Some(data) = &bytes {
        if data.get(4..8) != Some(b"ftyp") {
            return Err(format_error());
        }
        if let Err(e) = save(&file, data, state, epoch, cancel.clone()).await {
            log::warn!("Motion cover cache write: {e}");
        }
    }
    Ok(bytes)
}

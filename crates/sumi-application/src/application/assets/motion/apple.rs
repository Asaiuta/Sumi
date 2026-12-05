use super::{remote, AppError, Cancellation, MotionTrack, MAX_CLIP_BYTES};
use crate::application::{cache, state::AppState, transfer_client};
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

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
        remote::fetch_with_client(url.as_str(), limit, cancel, client)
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

fn video_url(html: &str) -> Result<Option<Url>, AppError> {
    let json = html
        .split_once("id=\"serialized-server-data\"")
        .and_then(|(_, s)| s.split_once('>'))
        .and_then(|(_, s)| s.split_once("</script>"))
        .map(|(s, _)| s)
        .ok_or_else(format_error)?;
    let data: Value = serde_json::from_str(json).map_err(|_| format_error())?;
    let header = data
        .pointer("/data/0/data/sections")
        .and_then(Value::as_array)
        .and_then(|s| {
            s.iter().find(|section| {
                section
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|v| v.starts_with("album-detail-header"))
            })
        })
        .ok_or_else(format_error)?;
    header
        .pointer("/items/0/videoArtwork/dictionary/motionDetailSquare/video")
        .and_then(Value::as_str)
        .map(|s| Url::parse(s).map_err(|_| format_error()))
        .transpose()
}

fn variant(master: &str) -> Option<&str> {
    let mut lines = master.lines().map(str::trim).peekable();
    let mut choices = Vec::new();
    while let Some(line) = lines.next() {
        let Some(params) = line.strip_prefix("#EXT-X-STREAM-INF:") else {
            continue;
        };
        if !params.contains("avc1") {
            continue;
        }
        let field = |key: &str| params.split(',').find_map(|p| p.strip_prefix(key));
        let Some((w, h)) = field("RESOLUTION=").and_then(|v| v.split_once('x')) else {
            continue;
        };
        let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) else {
            continue;
        };
        if let Some(uri) = lines
            .peek()
            .filter(|uri| !uri.is_empty() && !uri.starts_with('#'))
        {
            let edge = w.min(h);
            let rate = field("BANDWIDTH=")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            choices.push((
                (
                    edge < 768,
                    if edge >= 768 { edge } else { u32::MAX - edge },
                    std::cmp::Reverse(rate),
                ),
                *uri,
            ));
        }
    }
    choices
        .into_iter()
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, uri)| uri)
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
            return Ok(None);
        };
        let manifest = get(&master, DOCUMENT_LIMIT, cancel)
            .await?
            .ok_or_else(format_error)?;
        let selected = join(
            &master,
            variant(std::str::from_utf8(&manifest).map_err(|_| format_error())?)
                .ok_or_else(format_error)?,
        )?;
        let media = get(&selected, DOCUMENT_LIMIT, cancel)
            .await?
            .ok_or_else(format_error)?;
        let uri = std::str::from_utf8(&media)
            .map_err(|_| format_error())?
            .lines()
            .filter_map(|l| l.strip_prefix("#EXT-X-MAP:"))
            .find_map(|l| {
                l.split_once("URI=\"")?
                    .1
                    .split_once('"')
                    .map(|(uri, _)| uri)
            })
            .ok_or_else(format_error)?;
        return get(&join(&selected, uri)?, MAX_CLIP_BYTES, cancel).await;
    }
    Ok(None)
}

pub(super) fn cache_path(track: &MotionTrack, dir: &Path) -> PathBuf {
    let identity = serde_json::to_vec(&(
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hls_selects_smallest_eligible_avc_variant() {
        let list = "#EXTM3U\n#EXT-X-STREAM-INF:RESOLUTION=1024x1024,CODECS=\"avc1\",BANDWIDTH=300\nbig\n#EXT-X-STREAM-INF:RESOLUTION=768x768,CODECS=\"avc1\",BANDWIDTH=500\nbest\n#EXT-X-STREAM-INF:RESOLUTION=768x768,CODECS=\"hvc1\"\nhevc";
        assert_eq!(variant(list), Some("best"));
    }
    #[test]
    fn missing_data_and_an_album_without_video_are_distinct() {
        assert!(video_url("no album page").is_err());
        let html = r#"<script id="serialized-server-data">{"data":[{"data":{"sections":[{"id":"album-detail-header","items":[]}]}}]}</script>"#;
        assert_eq!(video_url(html).unwrap(), None);
    }
}

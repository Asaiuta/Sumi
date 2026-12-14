//! On-disk cache for resolved NCM audio streams.
//!
//! When a track URL resolves successfully the stream is downloaded to a local
//! cache directory through application-owned background jobs. Subsequent playbacks
//! resolve to the cached file instead of re-fetching the (expiring) remote URL,
//! which removes the network round-trip and the anonymous-token expiry risk.
//!
//! Unlike SPlayer's equivalent, this cache enforces a byte budget with LRU
//! eviction so it cannot grow without bound. The index lives entirely on the
//! filesystem (`{provider}-audio/{id}_{level}.{ext}`) — no SQLite schema, so the
//! directories can be deleted to reset the cache.

use crate::{
    TrackId,
    application::{
        AppError,
        jobs::{Cancellation, Jobs},
    },
};
use parking_lot::{Condvar, Mutex};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use super::quality::cached_quality_ladder;

/// Default online-audio cache budget (4 GiB). Independent of the decoder frame
/// cache (`DEFAULT_CACHE_MAX_BYTES`), which governs in-memory decoded frames.
pub(crate) const DEFAULT_NCM_AUDIO_CACHE_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

// NCM playback may return an HTTP CDN URL. Cache only the validated HTTPS
// equivalent, preserving its signed path and query.
fn cache_url(raw: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(raw).map_err(|error| error.to_string())?;
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|_| "Invalid audio cache URL")?;
    }
    super::super::transfer_client::validate_stream_cdn_url(&url)?;
    Ok(url)
}

const CACHEABLE_EXTENSIONS: [&str; 6] = ["mp3", "flac", "m4a", "aac", "ogg", "wav"];

/// A cached audio file together with the quality tier it was stored at.
pub(crate) struct CachedAudio {
    pub(crate) path: PathBuf,
    pub(crate) level: String,
}

pub struct NcmAudioCache {
    /// Cache root; each provider owns the `{provider}-audio` directory below it.
    root: PathBuf,
    /// Byte budget; updatable at runtime from online settings.
    max_bytes: AtomicU64,
    /// Whether caching is active; updatable at runtime from online settings.
    enabled: AtomicBool,
    /// Cache keys (`{track}_{level}`) with an in-flight background download,
    /// so concurrent resolves of the same track download it only once.
    downloads: Mutex<Downloads>,
    /// Serializes lookup recency updates with cache publication and eviction.
    cache_files: Mutex<()>,
    drained: Condvar,
    client: arc_swap::ArcSwap<reqwest::blocking::Client>,
}

#[derive(Default)]
struct Downloads {
    keys: HashSet<String>,
    cancel: Cancellation,
    paused: bool,
}

pub(crate) struct DownloadPause<'a>(&'a NcmAudioCache);

impl Drop for DownloadPause<'_> {
    fn drop(&mut self) {
        let mut downloads = self.0.downloads.lock();
        downloads.cancel = Cancellation::default();
        downloads.paused = false;
    }
}

impl NcmAudioCache {
    pub(crate) fn new(root: PathBuf, max_bytes: u64, enabled: bool) -> Self {
        Self {
            root,
            max_bytes: AtomicU64::new(max_bytes),
            enabled: AtomicBool::new(enabled),
            downloads: Mutex::default(),
            cache_files: Mutex::default(),
            drained: Condvar::new(),
            client: arc_swap::ArcSwap::from_pointee(
                reqwest::blocking::Client::builder()
                    .no_proxy()
                    .redirect(super::super::transfer_client::cdn_redirects())
                    .timeout(Duration::from_secs(12))
                    .build()
                    .expect("direct audio-cache client configuration is valid"),
            ),
        }
    }

    pub(crate) fn set_client(&self, client: reqwest::blocking::Client) {
        self.client.store(Arc::new(client));
    }

    /// Applies runtime configuration changes (from online settings).
    pub(crate) fn set_config(&self, enabled: bool, max_bytes: u64) {
        self.enabled.store(enabled, Ordering::Relaxed);
        self.max_bytes.store(max_bytes, Ordering::Relaxed);
    }

    fn dir(&self, provider: &str) -> PathBuf {
        crate::application::cache::song_directory(&self.root, provider)
    }

    pub(crate) fn pause_downloads(&self) -> Result<DownloadPause<'_>, AppError> {
        let mut downloads = self.downloads.lock();
        if downloads.paused {
            return Err(AppError::Busy);
        }
        downloads.paused = true;
        downloads.cancel.cancel();
        while !downloads.keys.is_empty() {
            self.drained.wait(&mut downloads);
        }
        Ok(DownloadPause(self))
    }

    /// Returns the cached file for `track` at the highest tier that is at or
    /// above `requested_level` (per the quality ladder), or `None` on a miss.
    pub(crate) fn lookup(&self, track: TrackId, requested_level: &str) -> Option<CachedAudio> {
        if !self.enabled.load(Ordering::Relaxed) {
            return None;
        }
        let _cache_files = self.cache_files.lock();
        let directory = self.dir(track.provider());
        let track_id = track.local();
        for level in cached_quality_ladder(requested_level) {
            for extension in CACHEABLE_EXTENSIONS {
                let path = directory.join(format!("{track_id}_{level}.{extension}"));
                if !fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
                    continue;
                }
                touch_cache_file(&path);
                return Some(CachedAudio {
                    path,
                    level: level.to_owned(),
                });
            }
        }
        None
    }

    /// Discards only the cache entry that this song would resolve to, and only
    /// when its canonical path matches the failed source. Never delete a path
    /// supplied directly by the caller (it may be a URL or an unrelated file).
    pub(crate) fn discard_failed_source(
        &self,
        track: TrackId,
        requested_level: &str,
        failed_source: &str,
    ) -> std::io::Result<()> {
        let Some(cached) = self.lookup(track, requested_level) else {
            return Ok(());
        };
        let canonical = cached.path.canonicalize()?;
        if canonical == std::path::Path::new(failed_source) {
            fs::remove_file(cached.path)?;
        }
        Ok(())
    }

    /// Schedules a background download of `url` into the cache at `level`.
    /// Nonblocking admission; duplicate or overloaded optional downloads are skipped.
    pub(crate) fn spawn_download(
        self: &Arc<Self>,
        jobs: &Jobs,
        track: TrackId,
        level: String,
        url: String,
    ) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let Ok(url) = cache_url(&url) else {
            return;
        };
        let url = url.to_string();
        let key = format!("{track}_{level}");

        let generation = {
            let mut downloads = self.downloads.lock();
            if downloads.paused || !downloads.keys.insert(key.clone()) {
                return;
            }
            downloads.cancel.clone()
        };

        let pending = PendingDownload {
            cache: Arc::clone(self),
            key: key.clone(),
        };
        let result = jobs.spawn_blocking(move |cancel| {
            // Dropping this guard also clears the key if admission fails or the
            // task is cancelled before it begins any network/filesystem work.
            let pending = pending;
            cancel.check()?;
            match pending.cache.download_blocking(track, &level, &url, || {
                cancel.check().and_then(|()| generation.check())
            }) {
                Ok(path) => log::info!(
                    "NCM audio cache stored {} ({})",
                    pending.key,
                    path.display()
                ),
                Err(err) => log::debug!("NCM audio cache {} skipped: {}", pending.key, err),
            }
            Ok(())
        });
        if let Err(error) = result {
            log::debug!("NCM audio cache {key} not admitted: {error}");
        }
    }

    fn download_blocking(
        &self,
        track: TrackId,
        level: &str,
        url: &str,
        check: impl Fn() -> Result<(), AppError>,
    ) -> Result<PathBuf, AppError> {
        check()?;
        let dir = self.dir(track.provider());
        fs::create_dir_all(&dir).map_err(|e| AppError::Failed(format!("create cache dir: {e}")))?;
        let name = format!("{}_{level}.{}", track.local(), infer_extension(url));
        let final_path = dir.join(&name);
        if final_path.exists() {
            return Ok(final_path);
        }
        // A real whole-request deadline bounds held headers/body reads too.
        let client = self.client.load_full();
        let mut response = client
            .get(url)
            .send()
            .and_then(reqwest::blocking::Response::error_for_status)
            .map_err(|e| AppError::Failed(format!("download request: {e}")))?;
        let maximum = self.max_bytes.load(Ordering::Relaxed);
        if response
            .content_length()
            .is_some_and(|length| length > maximum)
        {
            return Err(AppError::Failed(
                "Download exceeds online cache budget".into(),
            ));
        }
        check()?;
        let tmp_path = dir.join(format!("{name}.part"));
        let result = (|| {
            let mut file = fs::File::create(&tmp_path)
                .map_err(|e| AppError::Failed(format!("create cache file: {e}")))?;
            let mut buffer = [0u8; 64 * 1024];
            let mut written = 0u64;
            loop {
                check()?;
                let bytes = response
                    .read(&mut buffer)
                    .map_err(|e| AppError::Failed(format!("download body: {e}")))?;
                if bytes == 0 {
                    break;
                }
                written = written.saturating_add(bytes as u64);
                if written > maximum {
                    return Err(AppError::Failed(
                        "Download exceeds online cache budget".into(),
                    ));
                }
                file.write_all(&buffer[..bytes])
                    .map_err(|e| AppError::Failed(format!("write cache file: {e}")))?;
            }
            if written == 0 {
                return Err(AppError::Failed("Empty download body".into()));
            }
            check()?;
            drop(file);
            let _cache_files = self.cache_files.lock();
            check()?;
            if final_path.exists() {
                let _ = fs::remove_file(&tmp_path);
                return Ok(());
            }
            fs::rename(&tmp_path, &final_path)
                .map_err(|e| AppError::Failed(format!("publish cache file: {e}")))?;
            self.enforce_budget_locked();
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result?;
        Ok(final_path)
    }

    /// Evicts least-recently-modified files until all providers fit the budget.
    #[cfg(test)]
    fn enforce_budget(&self) {
        let _cache_files = self.cache_files.lock();
        self.enforce_budget_locked();
    }

    fn enforce_budget_locked(&self) {
        let entries = TrackId::PROVIDERS
            .iter()
            .filter_map(|provider| fs::read_dir(self.dir(provider)).ok())
            .flatten();

        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        let mut total: u64 = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total += len;
            files.push((modified, len, path));
        }

        if total <= self.max_bytes.load(Ordering::Relaxed) {
            return;
        }

        // Oldest first.
        files.sort_by_key(|(modified, _, _)| *modified);
        let max_bytes = self.max_bytes.load(Ordering::Relaxed);
        for (_, len, path) in files {
            if total <= max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
                log::debug!("NCM audio cache evicted {}", path.display());
            }
        }
    }
}

fn set_cache_file_modified(path: &Path, modified: SystemTime) -> std::io::Result<()> {
    let file = fs::OpenOptions::new().write(true).open(path)?;
    file.set_times(fs::FileTimes::new().set_modified(modified))
}

fn touch_cache_file(path: &Path) {
    let _ = set_cache_file_modified(path, SystemTime::now());
}

struct PendingDownload {
    cache: Arc<NcmAudioCache>,
    key: String,
}

impl Drop for PendingDownload {
    fn drop(&mut self) {
        let mut downloads = self.cache.downloads.lock();
        downloads.keys.remove(&self.key);
        if downloads.paused && downloads.keys.is_empty() {
            self.cache.drained.notify_one();
        }
    }
}

fn infer_extension(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = path
        .rsplit('.')
        .next()
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if CACHEABLE_EXTENSIONS.contains(&ext.as_str()) {
        ext
    } else {
        "mp3".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_admission_upgrades_only_supported_cdn_urls() {
        assert_eq!(
            super::cache_url("http://m701.music.126.net/song.mp3?token=value")
                .unwrap()
                .as_str(),
            "https://m701.music.126.net/song.mp3?token=value"
        );
        for url in [
            "http://127.0.0.1/a",
            "https://music.126.net.evil.test/a",
            "http://m701.music.126.net:8080/a",
            "https://u:p@m701.music.126.net/a",
        ] {
            assert!(super::cache_url(url).is_err());
        }
    }

    #[test]
    fn closed_download_admission_releases_deduplication_without_network() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let jobs = Jobs::new(runtime.handle().clone(), 1);
        let cache = Arc::new(NcmAudioCache::new(std::env::temp_dir(), 1024, true));
        jobs.close();
        cache.spawn_download(
            &jobs,
            TrackId::Ncm(42),
            "standard".into(),
            "http://127.0.0.1:1/unused.mp3".into(),
        );
        assert!(cache.downloads.lock().keys.is_empty());
        runtime.block_on(jobs.drain()).unwrap();
    }

    #[test]
    fn local_download_is_bounded_and_cleans_partial_files() {
        use std::net::TcpListener;
        let root =
            std::env::temp_dir().join(format!("sumi-cache-download-{}", rand::random::<u64>()));
        let directory = root.join("ncm-audio");
        let cache = NcmAudioCache::new(root.clone(), 4, true);
        cache.client.store(Arc::new(
            reqwest::blocking::Client::builder()
                .no_proxy()
                .build()
                .unwrap(),
        ));
        let cancel = Cancellation::default();
        for (body, accepted) in [(b"abc".as_slice(), true), (b"too-large".as_slice(), false)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let response_body = body.to_vec();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
                stream.write_all(&response_body).unwrap();
            });
            let id = if accepted { 1 } else { 2 };
            let result = cache.download_blocking(
                TrackId::Ncm(id),
                "standard",
                &format!("http://{address}/song.mp3"),
                || cancel.check(),
            );
            server.join().unwrap();
            assert_eq!(result.is_ok(), accepted);
            if let Ok(path) = result {
                assert_eq!(fs::read(path).unwrap(), body);
            }
            assert!(!directory.join(format!("{id}_standard.mp3.part")).exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cleanup_cancels_and_waits_for_the_last_writer_before_reopening_admission() {
        let cache = Arc::new(NcmAudioCache::new(std::env::temp_dir(), 4, true));
        let key = "fixture".to_owned();
        cache.downloads.lock().keys.insert(key.clone());
        let writer = PendingDownload {
            cache: cache.clone(),
            key,
        };
        let generation = cache.downloads.lock().cancel.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let jobs = Jobs::new(runtime.handle().clone(), 1);
        std::thread::scope(|scope| {
            let paused = scope.spawn(|| cache.pause_downloads().unwrap());
            runtime.block_on(generation.cancelled());
            assert!(!paused.is_finished());
            cache.spawn_download(&jobs, TrackId::Ncm(1), "standard".into(), String::new());
            assert_eq!(cache.downloads.lock().keys.len(), 1);
            drop(writer);
            let guard = paused.join().unwrap();
            assert!(matches!(cache.pause_downloads(), Err(AppError::Busy)));
            drop(guard);
            assert!(!cache.downloads.lock().cancel.is_cancelled());
            assert!(!cache.downloads.lock().paused);
        });
    }

    #[test]
    fn infer_extension_whitelists_known_audio_types() {
        assert_eq!(infer_extension("https://x/y/song.flac"), "flac");
        assert_eq!(infer_extension("https://x/y/song.MP3?token=1"), "mp3");
        assert_eq!(infer_extension("https://x/y/song.weird"), "mp3");
        assert_eq!(infer_extension("https://x/y/noext"), "mp3");
    }

    #[test]
    fn lookup_prefers_highest_tier_at_or_above_request() {
        let root = std::env::temp_dir().join(format!("sumi_ncm_cache_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("ncm-audio");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("42_standard.mp3"), b"x").unwrap();
        fs::write(dir.join("42_lossless.flac"), b"x").unwrap();
        fs::write(dir.join("42_exhigh.mp3"), b"x").unwrap();

        let cache = NcmAudioCache::new(root.clone(), 1024, true);
        let song = TrackId::Ncm(42);

        // Requesting exhigh: lossless (higher) is acceptable and preferred as the
        // highest available tier at or above the request.
        let hit = cache.lookup(song, "exhigh").expect("hit");
        assert_eq!(hit.level, "lossless");

        // Requesting standard: every cached tier is at or above standard, so the
        // highest available (lossless) wins.
        let hit = cache.lookup(song, "standard").expect("hit");
        assert_eq!(hit.level, "lossless");

        // Requesting a tier above everything cached -> miss.
        assert!(cache.lookup(song, "jymaster").is_none());

        // Different song id -> miss.
        assert!(cache.lookup(TrackId::Ncm(99), "standard").is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lookup_disabled_cache_returns_none() {
        let cache = NcmAudioCache::new(std::env::temp_dir(), 1024, false);
        assert!(cache.lookup(TrackId::Ncm(1), "standard").is_none());
    }

    #[test]
    fn lookup_refreshes_recency_before_budget_eviction() {
        let root = std::env::temp_dir().join(format!(
            "sumi_ncm_lru_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let directory = root.join("ncm-audio");
        fs::create_dir_all(&directory).unwrap();
        let hot = directory.join("42_standard.mp3");
        let cold = directory.join("43_standard.mp3");
        fs::write(&hot, b"h").unwrap();
        fs::write(&cold, b"c").unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        set_cache_file_modified(&cold, old).unwrap();

        let cache = NcmAudioCache::new(root.clone(), 1, true);
        assert!(cache.lookup(TrackId::Ncm(42), "standard").is_some());
        cache.enforce_budget();
        assert!(hot.exists());
        assert!(!cold.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_source_removal_is_scoped_to_the_resolved_song_cache() {
        let root = std::env::temp_dir().join(format!(
            "sumi_ncm_retry_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dir = root.join("ncm-audio");
        fs::create_dir_all(&dir).unwrap();
        let failed = dir.join("42_lossless.flac");
        let other = dir.join("43_lossless.flac");
        let unrelated = dir.join("original.wav");
        for path in [&failed, &other, &unrelated] {
            fs::write(path, b"fixture").unwrap();
        }
        let cache = NcmAudioCache::new(root.clone(), 1024, true);
        for source in [
            other.canonicalize().unwrap().to_string_lossy().into_owned(),
            unrelated
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            "https://example.invalid/song.flac".into(),
        ] {
            cache
                .discard_failed_source(TrackId::Ncm(42), "standard", &source)
                .unwrap();
            assert!(failed.exists() && other.exists() && unrelated.exists());
        }
        cache
            .discard_failed_source(
                TrackId::Ncm(42),
                "standard",
                &failed.canonicalize().unwrap().to_string_lossy(),
            )
            .unwrap();
        assert!(!failed.exists());
        assert!(other.exists() && unrelated.exists());
        fs::remove_dir_all(root).unwrap();
    }
}

use super::library::{finalize_scan, persist_library_scan_task, LibraryScanMode};
use super::AnalysisCancelToken;
use crate::application::assets::local_cover::{
    cached_cover_file_is_available, scan_cover_art_file_reference, LocalCoverArtFile,
};
use crate::application::state::AppState;

use crossbeam::channel::{bounded, Receiver, SendTimeoutError, Sender};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

mod webdav;
pub(super) use webdav::scan_webdav_library;

const UNKNOWN_SONG_TITLE: &str = "Unknown Song";
const LOCAL_SCAN_CHANNEL_CAPACITY: usize = 64;
const LOCAL_SCAN_MAX_CUE_FILES: usize = 4096;
const LOCAL_SCAN_DB_BATCH_SIZE: usize = 500;
const LOCAL_SCAN_DB_BATCH_MAX_BYTES: usize = 64 * 1024 * 1024;
const LOCAL_SCAN_PROGRESS_INTERVAL: u64 = 25;
const LOCAL_SCAN_CHANNEL_RETRY_MS: u64 = 100;
struct ParsedTrack {
    canonical_path: String,
    codec: Option<String>,
    metadata: crate::decoder::TrackMetadata,
    cover_art_file: Option<LocalCoverArtFile>,
    duration_secs: Option<f64>,
    sample_rate: Option<u32>,
    channels: Option<usize>,
    bitrate_bps: Option<f64>,
    bits_per_sample: Option<u32>,
    mtime: f64,
    modified: Option<std::time::SystemTime>,
    created_at: Option<f64>,
    size: u64,
}

struct LocalScanWriteSummary {
    failed_count: usize,
    first_failure: Option<String>,
}

struct LocalScanBatchResult {
    indexed_delta: u64,
    failures: Vec<String>,
}

enum LocalScanWriteItem {
    Seen(String),
    Parsed(Box<ParsedTrack>),
}

impl ParsedTrack {
    fn estimated_batch_bytes(&self) -> usize {
        self.canonical_path.len()
            + estimated_metadata_bytes(&self.metadata)
            + self.cover_art_file.as_ref().map_or(0, |cover| {
                cover.path.len()
                    + cover.mime_type.as_ref().map_or(0, String::len)
                    + std::mem::size_of::<LocalCoverArtFile>()
            })
            + std::mem::size_of::<Self>()
    }
}

impl LocalScanWriteItem {
    fn estimated_batch_bytes(&self) -> usize {
        match self {
            LocalScanWriteItem::Seen(path) => path.len() + std::mem::size_of::<String>(),
            LocalScanWriteItem::Parsed(track) => track.estimated_batch_bytes(),
        }
    }
}

fn estimated_metadata_bytes(metadata: &crate::decoder::TrackMetadata) -> usize {
    metadata.title.as_ref().map_or(0, String::len)
        + metadata.artist.as_ref().map_or(0, String::len)
        + metadata.album.as_ref().map_or(0, String::len)
        + metadata.genre.as_ref().map_or(0, String::len)
        + metadata.cover_art.as_ref().map_or(0, Vec::len)
        + metadata.cover_art_mime.as_ref().map_or(0, String::len)
        + metadata.lyrics.as_ref().map_or(0, String::len)
        + std::mem::size_of::<crate::decoder::TrackMetadata>()
}

pub(super) fn scan_local_library(
    data: &Arc<AppState>,
    scan_task_id: u64,
    root_id: i64,
    root_path: &str,
    cancel_token: AnalysisCancelToken,
    mode: LibraryScanMode,
    cue_encoding: crate::cue_sheet::CueTextEncoding,
) -> Result<(), String> {
    cancel_token.check()?;
    data.app_db
        .begin_library_scan_seen_set(scan_task_id)
        .map_err(|e| format!("Failed to prepare local library scan seen set: {}", e))?;

    let snapshot = Arc::new(
        data.app_db
            .load_library_scan_snapshot(root_id)
            .map_err(|e| format!("Failed to load local library scan snapshot: {}", e))?,
    );
    let scanned_count = Arc::new(AtomicU64::new(0));
    let worker_count = data.analysis.library_scan_max_workers.max(1);
    let cover_max_bytes = data.analysis.library_scan_cover_max_bytes.max(1);
    let cover_cache_dir = data.runtime_paths.cover_cache_dir.clone();
    let (path_tx, path_rx) = bounded::<PathBuf>(LOCAL_SCAN_CHANNEL_CAPACITY);
    let (write_tx, write_rx) = bounded::<LocalScanWriteItem>(LOCAL_SCAN_CHANNEL_CAPACITY);

    let writer_handle = spawn_local_scan_writer(
        data,
        write_rx,
        Arc::clone(&scanned_count),
        scan_task_id,
        cancel_token.clone(),
    );
    let worker_handles = spawn_local_scan_workers(
        worker_count,
        path_rx,
        write_tx.clone(),
        snapshot,
        Arc::clone(&scanned_count),
        cancel_token.clone(),
        LocalCoverPolicy {
            mode,
            max_bytes: cover_max_bytes,
            cache_dir: cover_cache_dir,
        },
    );
    drop(write_tx);

    let mut cue_paths = Vec::new();
    let walk_result = walk_supported_local_media_paths_with_cues(
        root_path,
        &path_tx,
        &cancel_token,
        &mut cue_paths,
    );
    drop(path_tx);

    let worker_result = join_local_scan_workers(worker_handles);
    let writer_result = join_local_scan_writer(writer_handle);

    if let Err(e) = walk_result {
        clear_library_scan_seen_set(data, scan_task_id);
        return Err(e);
    }
    if let Err(e) = worker_result {
        clear_library_scan_seen_set(data, scan_task_id);
        return Err(e);
    }
    let write_summary = match writer_result {
        Ok(summary) => summary,
        Err(e) => {
            clear_library_scan_seen_set(data, scan_task_id);
            return Err(e);
        }
    };
    if let Some(first_failure) = write_summary.first_failure {
        clear_library_scan_seen_set(data, scan_task_id);
        return Err(format!(
            "Failed to index {} local media item(s): {}",
            write_summary.failed_count, first_failure
        ));
    }

    cancel_token.check()?;
    if let Err(error) = scan_local_cue_sheets(
        data,
        root_path,
        &cue_paths,
        scan_task_id,
        &cancel_token,
        cue_encoding,
    ) {
        clear_library_scan_seen_set(data, scan_task_id);
        return Err(error);
    }
    let final_scanned = scanned_count.load(Ordering::Relaxed);
    finalize_scan(
        data,
        root_id,
        scan_task_id,
        &cancel_token,
        None,
        final_scanned,
    )?;
    Ok(())
}

#[cfg(test)]
fn walk_supported_local_media_paths(
    root_path: &str,
    tx: &Sender<PathBuf>,
    cancel_token: &AnalysisCancelToken,
) -> Result<(), String> {
    walk_supported_local_media_paths_with_cues(root_path, tx, cancel_token, &mut Vec::new())
}

fn walk_supported_local_media_paths_with_cues(
    root_path: &str,
    tx: &Sender<PathBuf>,
    cancel_token: &AnalysisCancelToken,
    cue_paths: &mut Vec<PathBuf>,
) -> Result<(), String> {
    // A scan-scoped pool: the default walks on the global rayon pool, which
    // leaves one idle thread per core alive for the rest of the process.
    let walker = jwalk::WalkDir::new(root_path)
        .skip_hidden(true)
        .parallelism(jwalk::Parallelism::RayonNewPool(2));
    for entry in walker {
        cancel_token.check()?;
        let entry =
            entry.map_err(|e| format!("Failed to walk local library '{}': {}", root_path, e))?;
        let path = entry.path();
        let file_type = entry.file_type();
        if file_type.is_symlink() {
            log::warn!(
                "Skipping symlink during local library scan: '{}'",
                path.display()
            );
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        if path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cue"))
        {
            if cue_paths.len() == LOCAL_SCAN_MAX_CUE_FILES {
                return Err(format!(
                    "Local library scan contains more than {LOCAL_SCAN_MAX_CUE_FILES} CUE files"
                ));
            }
            cue_paths.push(path);
        } else if is_supported_media_path(&path) {
            send_with_cancel(tx, path, cancel_token)?;
        }
    }
    Ok(())
}

fn scan_local_cue_sheets(
    data: &Arc<AppState>,
    root_path: &str,
    cue_paths: &[PathBuf],
    scan_task_id: u64,
    cancel_token: &AnalysisCancelToken,
    encoding: crate::cue_sheet::CueTextEncoding,
) -> Result<(), String> {
    let root = PathBuf::from(root_path);
    for cue_path in cue_paths {
        cancel_token.check()?;
        let sheet = crate::cue_sheet::parse_file(cue_path, std::slice::from_ref(&root), encoding)
            .map_err(|error| {
            format!("Failed to parse CUE '{}': {error}", cue_path.display())
        })?;

        let mut seen_media = HashSet::new();
        for file in &sheet.files {
            cancel_token.check()?;
            let path = file.path.to_string_lossy().into_owned();
            let current = data.app_db.media_metadata_for_path(&path)?;
            let needs_probe = current.as_ref().is_none_or(|record| {
                record.sample_rate.is_none() || record.duration_secs.is_none()
            });
            if needs_probe {
                let local = crate::metadata::read_local_metadata(&path)?;
                let mut metadata = local.metadata;
                metadata.cover_art = None;
                let codec = crate::metadata::read_local_codec(&path);
                let file_metadata = std::fs::metadata(&path).ok();
                let record = crate::app_database::MediaMetadataScanInput {
                    source_path: &path,
                    metadata: &metadata,
                    codec: crate::app_database::MediaCodecUpdate::Probed(codec.as_deref()),
                    duration_secs: local.duration_secs,
                    sample_rate: local.sample_rate,
                    channels: local.channels,
                    bitrate_bps: local.bitrate_bps,
                    bits_per_sample: local.bits_per_sample,
                    mtime: None,
                    created_at: file_metadata
                        .as_ref()
                        .and_then(|metadata| metadata.created().ok())
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|duration| duration.as_secs_f64()),
                    size_bytes: file_metadata.map(|metadata| metadata.len()),
                    cover_art_file: None,
                };
                data.app_db.record_media_metadata_with_scan_info(record)?;
            }
            let media = data
                .app_db
                .media_metadata_for_path(&path)?
                .ok_or_else(|| format!("CUE audio file was not indexed: {path}"))?;
            seen_media.insert(media.media_id);
        }

        seen_media.extend(data.app_db.store_cue_sheet(&sheet)?);
        let seen_media = seen_media.into_iter().collect::<Vec<_>>();
        cancel_token.check()?;
        data.app_db
            .mark_library_scan_seen_media_ids(scan_task_id, &seen_media)?;
        data.app_db
            .mark_library_scan_seen_cue_ids(scan_task_id, std::slice::from_ref(&sheet.cue_id))?;
    }
    Ok(())
}

struct LocalCoverPolicy {
    mode: LibraryScanMode,
    max_bytes: u64,
    cache_dir: PathBuf,
}

fn spawn_local_scan_workers(
    worker_count: usize,
    path_rx: Receiver<PathBuf>,
    write_tx: Sender<LocalScanWriteItem>,
    snapshot: Arc<HashMap<String, crate::app_database::LibraryScanSnapshotRecord>>,
    scanned_count: Arc<AtomicU64>,
    cancel_token: AnalysisCancelToken,
    cover: LocalCoverPolicy,
) -> Vec<std::thread::JoinHandle<Result<(), String>>> {
    let LocalCoverPolicy {
        mode,
        max_bytes: cover_max_bytes,
        cache_dir: cover_cache_dir,
    } = cover;
    (0..worker_count)
        .map(|_| {
            let path_rx = path_rx.clone();
            let write_tx = write_tx.clone();
            let snapshot = Arc::clone(&snapshot);
            let scanned_count = Arc::clone(&scanned_count);
            let cancel_token = cancel_token.clone();
            let cover_cache_dir = cover_cache_dir.clone();
            std::thread::spawn(move || {
                for path in path_rx.iter() {
                    cancel_token.check()?;
                    if let Some(item) = process_local_scan_path(
                        &path,
                        &snapshot,
                        &scanned_count,
                        &cancel_token,
                        cover_max_bytes,
                        &cover_cache_dir,
                        mode,
                    )? {
                        send_with_cancel(&write_tx, item, &cancel_token)?;
                    }
                }
                Ok(())
            })
        })
        .collect()
}

fn process_local_scan_path(
    path: &Path,
    snapshot: &HashMap<String, crate::app_database::LibraryScanSnapshotRecord>,
    scanned_count: &AtomicU64,
    cancel_token: &AnalysisCancelToken,
    cover_max_bytes: u64,
    cover_cache_dir: &Path,
    mode: LibraryScanMode,
) -> Result<Option<LocalScanWriteItem>, String> {
    cancel_token.check()?;
    scanned_count.fetch_add(1, Ordering::Relaxed);

    let canonical_path = local_scan_source_path(path, snapshot);

    let file_meta = match std::fs::metadata(path) {
        Ok(value) => value,
        Err(e) => {
            log::warn!(
                "Skipping media file '{}' because metadata could not be read: {}",
                canonical_path,
                e
            );
            return Ok(existing_scan_media(&canonical_path, snapshot));
        }
    };
    let size = file_meta.len();
    if size < 1024 {
        return Ok(existing_scan_media(&canonical_path, snapshot));
    }
    let mtime = file_meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0);

    if let Some(existing) = snapshot.get(&canonical_path) {
        let mtime_unchanged = existing.mtime.is_some_and(|old| (old - mtime).abs() < 1.0);
        let size_unchanged = existing.size_bytes == Some(size);
        if mode == LibraryScanMode::Incremental
            && mtime_unchanged
            && size_unchanged
            && cached_cover_file_is_available(existing.cover_file_path.as_deref())
        {
            return Ok(Some(LocalScanWriteItem::Seen(existing.media_id.clone())));
        }
    }

    let local_metadata = match crate::metadata::read_local_metadata(&canonical_path) {
        Ok(value) => value,
        Err(e) => {
            log::warn!("Skipping media file '{}': {}", canonical_path, e);
            return Ok(existing_scan_media(&canonical_path, snapshot));
        }
    };
    let has_lofty_title = local_metadata.has_lofty_title;
    let duration_secs = local_metadata.duration_secs;
    let sample_rate = local_metadata.sample_rate;
    let channels = local_metadata.channels;
    let bitrate_bps = local_metadata.bitrate_bps;
    let bits_per_sample = local_metadata.bits_per_sample;

    if !has_lofty_title && duration_secs.is_some_and(|duration| duration < 30.0) {
        return Ok(None);
    }

    cancel_token.check()?;
    let mut metadata = local_metadata.metadata;
    let cover_art_file = scan_cover_art_file_reference(
        path,
        &canonical_path,
        &mut metadata,
        cover_max_bytes,
        cover_cache_dir,
    );
    cancel_token.check()?;

    let file_stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(UNKNOWN_SONG_TITLE);
    if metadata
        .title
        .as_deref()
        .is_none_or(|title| title.trim().is_empty())
    {
        metadata.title = Some(file_stem.to_string());
    }
    if metadata
        .artist
        .as_deref()
        .is_none_or(|artist| artist.trim().is_empty())
    {
        metadata.artist = None;
    }
    if metadata
        .album
        .as_deref()
        .is_none_or(|album| album.trim().is_empty())
    {
        metadata.album = None;
    }

    Ok(Some(LocalScanWriteItem::Parsed(Box::new(ParsedTrack {
        codec: crate::metadata::read_local_codec(&canonical_path),
        canonical_path,
        metadata,
        cover_art_file,
        duration_secs,
        sample_rate,
        channels,
        bitrate_bps,
        bits_per_sample,
        mtime,
        modified: file_meta.modified().ok(),
        created_at: file_meta
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs_f64()),
        size,
    }))))
}

fn existing_scan_media(
    source_path: &str,
    snapshot: &HashMap<String, crate::app_database::LibraryScanSnapshotRecord>,
) -> Option<LocalScanWriteItem> {
    snapshot
        .get(source_path)
        .map(|existing| LocalScanWriteItem::Seen(existing.media_id.clone()))
}

fn local_scan_source_path(
    path: &Path,
    snapshot: &HashMap<String, crate::app_database::LibraryScanSnapshotRecord>,
) -> String {
    let source_path = path.to_string_lossy().to_string();
    if snapshot.is_empty() || snapshot.contains_key(&source_path) {
        return source_path;
    }

    match path.canonicalize() {
        Ok(value) => {
            let canonical_path = value.to_string_lossy().to_string();
            if snapshot.contains_key(&canonical_path) {
                canonical_path
            } else {
                source_path
            }
        }
        Err(_) => source_path,
    }
}

fn spawn_local_scan_writer(
    data: &Arc<AppState>,
    rx: Receiver<LocalScanWriteItem>,
    scanned_count: Arc<AtomicU64>,
    scan_task_id: u64,
    cancel_token: AnalysisCancelToken,
) -> std::thread::JoinHandle<Result<LocalScanWriteSummary, String>> {
    let db = Arc::clone(&data.app_db);
    let writer_data = data.clone();
    std::thread::spawn(move || {
        let mut batch = Vec::with_capacity(LOCAL_SCAN_CHANNEL_CAPACITY);
        let mut batch_bytes = 0_usize;
        let mut indexed_count = 0_u64;
        let mut failed_count = 0;
        let mut first_failure = None;
        let mut last_progress_scanned = 0_u64;

        while let Ok(item) = rx.recv() {
            batch_bytes += item.estimated_batch_bytes();
            batch.push(item);
            while batch.len() < LOCAL_SCAN_DB_BATCH_SIZE
                && batch_bytes < LOCAL_SCAN_DB_BATCH_MAX_BYTES
            {
                match rx.try_recv() {
                    Ok(item) => {
                        batch_bytes += item.estimated_batch_bytes();
                        batch.push(item);
                    }
                    Err(_) => break,
                }
            }

            cancel_token.check()?;
            let result = write_local_scan_batch(&db, scan_task_id, &batch, &cancel_token)?;
            indexed_count += result.indexed_delta;
            failed_count += result.failures.len();
            if first_failure.is_none() {
                first_failure = result.failures.into_iter().next();
            }
            batch.clear();
            batch_bytes = 0;

            let scanned = scanned_count.load(Ordering::Relaxed);
            if scanned.saturating_sub(last_progress_scanned) >= LOCAL_SCAN_PROGRESS_INTERVAL {
                last_progress_scanned = scanned;
                // Progress is advisory; finalization and the scheduler own terminal task/catalog publication.
                persist_library_scan_task(&writer_data, scan_task_id, scanned, indexed_count);
            }
        }

        cancel_token.check()?;
        Ok(LocalScanWriteSummary {
            failed_count,
            first_failure,
        })
    })
}

fn write_local_scan_batch(
    db: &Arc<crate::app_database::AppDatabase>,
    scan_task_id: u64,
    batch: &[LocalScanWriteItem],
    cancel_token: &AnalysisCancelToken,
) -> Result<LocalScanBatchResult, String> {
    let _commit = cancel_token.commit()?;
    let mut failures = Vec::new();
    let mut seen_media_ids = Vec::with_capacity(batch.len());
    let mut indexed_delta = 0_u64;
    let mut parsed_paths = Vec::new();
    let mut parsed_records = Vec::new();

    for item in batch {
        cancel_token.check()?;
        match item {
            LocalScanWriteItem::Seen(path) => {
                seen_media_ids.push(path.clone());
                indexed_delta += 1;
            }
            LocalScanWriteItem::Parsed(track) => {
                parsed_paths.push(track.canonical_path.as_str());
                parsed_records.push(crate::app_database::MediaMetadataScanInput {
                    codec: crate::app_database::MediaCodecUpdate::Probed(track.codec.as_deref()),
                    source_path: &track.canonical_path,
                    metadata: &track.metadata,
                    duration_secs: track.duration_secs,
                    sample_rate: track.sample_rate,
                    channels: track.channels,
                    bitrate_bps: track.bitrate_bps,
                    bits_per_sample: track.bits_per_sample,
                    mtime: Some(track.mtime),
                    created_at: track.created_at,
                    size_bytes: Some(track.size),
                    cover_art_file: track.cover_art_file.as_ref().map(|cover| {
                        crate::app_database::MediaMetadataCoverArtFileInput {
                            path: cover.path.as_str(),
                            mime_type: cover.mime_type.as_deref(),
                            byte_len: cover.byte_len,
                        }
                    }),
                });
            }
        }
    }

    cancel_token.check()?;
    let parsed_report = db.record_local_scan_metadata_batch_checked(&parsed_records, || {
        cancel_token.check()?;
        for item in batch {
            if let LocalScanWriteItem::Parsed(track) = item {
                let current = std::fs::metadata(&track.canonical_path)
                    .map_err(|e| format!("Media changed during scan: {e}"))?;
                if current.len() != track.size || current.modified().ok() != track.modified {
                    return Err(format!(
                        "Media changed during scan: {}",
                        track.canonical_path
                    ));
                }
            }
        }
        Ok(())
    })?;
    if parsed_report.fallback_count > 0 {
        log::debug!(
            "Local scan metadata batch used safe identity fallback for {} of {} records",
            parsed_report.fallback_count,
            parsed_report.results.len()
        );
    }
    for (path, result) in parsed_paths.into_iter().zip(parsed_report.results) {
        match result {
            Ok(media_id) => {
                seen_media_ids.push(media_id);
                indexed_delta += 1;
            }
            Err(e) => {
                let message = format!("{} ({})", path, e);
                log::warn!("Failed to index '{}': {}", path, e);
                failures.push(message);
            }
        }
    }

    cancel_token.check()?;
    db.mark_library_scan_seen_media_ids(scan_task_id, &seen_media_ids)
        .map_err(|e| format!("Failed to persist local scan seen set: {}", e))?;

    Ok(LocalScanBatchResult {
        indexed_delta,
        failures,
    })
}

fn join_local_scan_workers(
    handles: Vec<std::thread::JoinHandle<Result<(), String>>>,
) -> Result<(), String> {
    for handle in handles {
        join_local_scan_thread(handle)??;
    }
    Ok(())
}

fn join_local_scan_writer(
    handle: std::thread::JoinHandle<Result<LocalScanWriteSummary, String>>,
) -> Result<LocalScanWriteSummary, String> {
    join_local_scan_thread(handle)?
}

fn join_local_scan_thread<T>(handle: std::thread::JoinHandle<T>) -> Result<T, String> {
    handle.join().map_err(|payload| {
        let msg = payload
            .downcast_ref::<&'static str>()
            .copied()
            .map(str::to_string)
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(non-string panic payload)".to_string());
        format!("Local library scan thread panicked: {}", msg)
    })
}

fn send_with_cancel<T>(
    tx: &Sender<T>,
    value: T,
    cancel_token: &AnalysisCancelToken,
) -> Result<(), String> {
    let mut pending = value;
    loop {
        cancel_token.check()?;
        match tx.send_timeout(pending, Duration::from_millis(LOCAL_SCAN_CHANNEL_RETRY_MS)) {
            Ok(()) => return Ok(()),
            Err(SendTimeoutError::Timeout(value)) => pending = value,
            Err(SendTimeoutError::Disconnected(_)) => {
                // An active sender losing its consumer is failure; normal closure follows producer exit.
                return Err("Local library scan pipeline stopped".to_string());
            }
        }
    }
}

pub(super) fn clear_library_scan_seen_set(data: &Arc<AppState>, scan_task_id: u64) {
    if let Err(e) = data.app_db.clear_library_scan_seen_set(scan_task_id) {
        log::warn!(
            "Failed to clear library scan seen set for task {}: {}",
            scan_task_id,
            e
        );
    }
}

pub(crate) fn is_supported_media_path(path: &std::path::Path) -> bool {
    const SUPPORTED_EXTENSIONS: &[&str] = &[
        "mp3", "flac", "wav", "aac", "m4a", "ogg", "opus", "wma", "ape", "wv", "alac", "aiff",
        "aif", "dsf", "dff", "mpc", "tak", "tta", "ac3", "dts", "thd", "truehd", "mka", "mkv",
        "mp4", "m4v", "mov", "webm", "asf", "amr", "au", "ra", "rm", "3gp",
    ];

    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            SUPPORTED_EXTENSIONS
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{
        local_scan_source_path, process_local_scan_path, walk_supported_local_media_paths,
        LocalScanWriteItem, UNKNOWN_SONG_TITLE,
    };

    use crate::app_database::LibraryScanSnapshotRecord;
    use crate::application::analysis::{analysis_cancelled_error, AnalysisCancelToken};

    use crossbeam::channel::bounded;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn unique_temp_dir(name: &str) -> std::path::PathBuf {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "audio_player_library_scan_{}_{}_{}",
            name,
            std::process::id(),
            suffix
        ))
    }

    #[test]
    fn unchanged_local_scan_marks_seen_when_file_backed_cover_exists() {
        let temp_dir = unique_temp_dir("cover_seen");
        fs::create_dir_all(&temp_dir).unwrap();
        let track_path = temp_dir.join("song.flac");
        fs::write(&track_path, vec![0_u8; 2048]).unwrap();
        let cover_path = temp_dir.join("cover.jpg");
        fs::write(&cover_path, [1_u8, 2, 3]).unwrap();
        let canonical_path = track_path
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let metadata = fs::metadata(&track_path).unwrap();
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as f64)
            .unwrap_or(0.0);
        let mut snapshot = HashMap::new();
        snapshot.insert(
            canonical_path.clone(),
            LibraryScanSnapshotRecord {
                media_id: "stored-legacy-media-id".to_string(),
                mtime: Some(mtime),
                size_bytes: Some(metadata.len()),
                cover_file_path: Some(cover_path.to_string_lossy().to_string()),
            },
        );

        let scanned_count = AtomicU64::new(0);
        let token = AnalysisCancelToken::new();
        let result = process_local_scan_path(
            &track_path,
            &snapshot,
            &scanned_count,
            &token,
            1024,
            &temp_dir.join("cache"),
            super::LibraryScanMode::Incremental,
        )
        .unwrap();

        assert!(
            matches!(result, Some(LocalScanWriteItem::Seen(media_id)) if media_id == "stored-legacy-media-id")
        );
        assert_eq!(scanned_count.load(Ordering::Relaxed), 1);
        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn local_scan_source_path_skips_canonicalize_for_empty_snapshot() {
        let path = Path::new("D:/Music/Artist/Track.flac");
        let snapshot = HashMap::new();

        assert_eq!(
            local_scan_source_path(path, &snapshot),
            path.to_string_lossy()
        );
    }

    #[test]
    fn local_scan_source_path_falls_back_to_snapshot_canonical_identity() {
        let temp_dir = unique_temp_dir("canonical_fallback");
        fs::create_dir_all(&temp_dir).unwrap();
        let track_path = temp_dir.join("song.flac");
        fs::write(&track_path, vec![0_u8; 2048]).unwrap();
        let canonical_path = track_path
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let mut snapshot = HashMap::new();
        snapshot.insert(
            canonical_path.clone(),
            LibraryScanSnapshotRecord {
                media_id: "stored-media-id".to_string(),
                mtime: Some(0.0),
                size_bytes: Some(2048),
                cover_file_path: None,
            },
        );

        assert_eq!(
            local_scan_source_path(&track_path, &snapshot),
            canonical_path
        );

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn queued_parse_cannot_overwrite_a_changed_file() {
        let directory = unique_temp_dir("stale_parse");
        fs::create_dir_all(&directory).unwrap();
        let audio = directory.join("song.wav");
        crate::application::test_support::write_wave(&audio, 31);
        let cancel = AnalysisCancelToken::new();
        let parsed = process_local_scan_path(
            &audio,
            &HashMap::new(),
            &AtomicU64::new(0),
            &cancel,
            1024,
            &directory.join("cache"),
            super::LibraryScanMode::Full,
        )
        .unwrap()
        .unwrap();
        crate::application::test_support::write_wave(&audio, 32);
        let database = std::sync::Arc::new(crate::app_database::AppDatabase::in_memory().unwrap());
        database.begin_library_scan_seen_set(1).unwrap();
        let result = super::write_local_scan_batch(&database, 1, &[parsed], &cancel);
        assert!(result.err().unwrap().contains("Media changed during scan"));
        assert!(database.list_media_items().unwrap().is_empty());
        drop(database);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn metadata_refresh_failure_preserves_existing_library_membership() {
        let temp_dir = unique_temp_dir("cover_missing");
        fs::create_dir_all(&temp_dir).unwrap();
        let track_path = temp_dir.join("song.flac");
        fs::write(&track_path, vec![0_u8; 2048]).unwrap();
        let canonical_path = track_path
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let metadata = fs::metadata(&track_path).unwrap();
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as f64)
            .unwrap_or(0.0);
        let mut snapshot = HashMap::new();
        snapshot.insert(
            canonical_path,
            LibraryScanSnapshotRecord {
                media_id: "stored-media-id".to_string(),
                mtime: Some(mtime),
                size_bytes: Some(metadata.len()),
                cover_file_path: Some(temp_dir.join("missing.jpg").to_string_lossy().to_string()),
            },
        );

        let scanned_count = AtomicU64::new(0);
        let token = AnalysisCancelToken::new();
        let result = process_local_scan_path(
            &track_path,
            &snapshot,
            &scanned_count,
            &token,
            1024,
            &temp_dir.join("cache"),
            super::LibraryScanMode::Incremental,
        )
        .unwrap();

        assert!(
            matches!(result, Some(LocalScanWriteItem::Seen(media_id)) if media_id == "stored-media-id")
        );
        assert_eq!(scanned_count.load(Ordering::Relaxed), 1);
        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn local_scan_walker_skips_symlink_directories() {
        let temp_dir = unique_temp_dir("walk");
        let nested_dir = temp_dir.join("nested");
        fs::create_dir_all(&nested_dir).unwrap();
        let track_path = nested_dir.join("song.flac");
        let text_path = nested_dir.join("notes.txt");
        fs::write(&track_path, b"fake audio").unwrap();
        fs::write(&text_path, b"not audio").unwrap();

        let linked_dir = temp_dir.join("linked");
        create_dir_symlink(&nested_dir, &linked_dir);

        let (tx, rx) = bounded(8);
        let token = AnalysisCancelToken::new();
        walk_supported_local_media_paths(temp_dir.to_str().unwrap(), &tx, &token).unwrap();
        drop(tx);
        let mut paths = rx.iter().collect::<Vec<_>>();
        paths.sort();

        assert_eq!(paths, vec![track_path]);

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn local_scan_walker_skips_hidden_directories() {
        let temp_dir = unique_temp_dir("hidden_walk");
        let visible_dir = temp_dir.join("visible");
        let hidden_dir = temp_dir.join(".hidden");
        fs::create_dir_all(&visible_dir).unwrap();
        fs::create_dir_all(&hidden_dir).unwrap();
        let visible_track = visible_dir.join("song.flac");
        fs::write(&visible_track, b"fake audio").unwrap();
        fs::write(hidden_dir.join("hidden.flac"), b"fake audio").unwrap();

        let (tx, rx) = bounded(8);
        let token = AnalysisCancelToken::new();
        walk_supported_local_media_paths(temp_dir.to_str().unwrap(), &tx, &token).unwrap();
        drop(tx);
        let paths = rx.iter().collect::<Vec<_>>();

        assert_eq!(paths, vec![visible_track]);

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn local_scan_walker_respects_cancellation() {
        let temp_dir = unique_temp_dir("cancel");
        fs::create_dir_all(&temp_dir).unwrap();
        fs::write(temp_dir.join("song.flac"), b"fake audio").unwrap();

        let (tx, rx) = bounded(8);
        let token = AnalysisCancelToken::new();
        token.cancel();
        let result = walk_supported_local_media_paths(temp_dir.to_str().unwrap(), &tx, &token);

        assert_eq!(result, Err(analysis_cancelled_error()));
        assert!(rx.is_empty());

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn missing_library_metadata_keeps_artist_and_album_empty() {
        let track_path = Path::new("D:/music/Example Song.flac");
        let mut metadata = crate::decoder::TrackMetadata::default();

        let file_stem = track_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(UNKNOWN_SONG_TITLE);
        if metadata
            .title
            .as_deref()
            .is_none_or(|title| title.trim().is_empty())
        {
            metadata.title = Some(file_stem.to_string());
        }
        if metadata
            .artist
            .as_deref()
            .is_none_or(|artist| artist.trim().is_empty())
        {
            metadata.artist = None;
        }
        if metadata
            .album
            .as_deref()
            .is_none_or(|album| album.trim().is_empty())
        {
            metadata.album = None;
        }

        assert_eq!(metadata.title.as_deref(), Some("Example Song"));
        assert_eq!(metadata.artist, None);
        assert_eq!(metadata.album, None);
    }

    #[cfg(unix)]
    fn create_dir_symlink(target: &Path, link: &Path) {
        let _ = std::os::unix::fs::symlink(target, link);
    }

    #[cfg(windows)]
    fn create_dir_symlink(target: &Path, link: &Path) {
        let _ = std::os::windows::fs::symlink_dir(target, link);
    }
}

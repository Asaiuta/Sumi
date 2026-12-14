//! Own local scan worker lifetime, cancellation, progress and final publication.
use super::AnalysisCancelToken;
use super::library::{finalize_scan, persist_library_scan_task};
use super::library_scheduler::ScanIntent;
use crate::application::{AppError, state::AppState};
use crossbeam::channel::{Receiver, SendTimeoutError, Sender, bounded};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

mod cue;
mod discovery;
mod probe;
mod webdav;
mod writer;
pub(crate) use discovery::is_supported_media_path;
pub(super) use webdav::scan_webdav_library;

const LOCAL_SCAN_CHANNEL_CAPACITY: usize = 64;
const LOCAL_SCAN_DB_BATCH_SIZE: usize = 500;
const LOCAL_SCAN_DB_BATCH_MAX_BYTES: usize = 64 * 1024 * 1024;
const LOCAL_SCAN_PROGRESS_INTERVAL: u64 = 25;
const LOCAL_SCAN_CHANNEL_RETRY_MS: u64 = 100;

// This accounts retained scan payload, not decoder scratch or process RSS.
const LOCAL_SCAN_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;
const LOCAL_SCAN_ITEM_BYTES: usize = 8 * 1024 * 1024;

struct PayloadBudget {
    available: parking_lot::Mutex<usize>,
    changed: parking_lot::Condvar,
    item_limit: usize,
}

struct PayloadPermit {
    budget: Arc<PayloadBudget>,
    bytes: usize,
}

struct BudgetedResult {
    item: probe::ProbeResult,
    permit: PayloadPermit,
}

impl PayloadBudget {
    fn new(bytes: usize, item_limit: usize) -> Arc<Self> {
        assert!(item_limit > 0 && item_limit <= bytes);
        Arc::new(Self {
            available: parking_lot::Mutex::new(bytes),
            changed: parking_lot::Condvar::new(),
            item_limit,
        })
    }

    // Reserve before decoding. Unused credit is returned before queue publication.
    fn reserve(self: &Arc<Self>, cancel: &AnalysisCancelToken) -> Result<PayloadPermit, AppError> {
        let mut available = self.available.lock();
        loop {
            cancel.check()?;
            if *available >= self.item_limit {
                *available -= self.item_limit;
                return Ok(PayloadPermit {
                    budget: self.clone(),
                    bytes: self.item_limit,
                });
            }
            self.changed.wait_for(
                &mut available,
                Duration::from_millis(LOCAL_SCAN_CHANNEL_RETRY_MS),
            );
        }
    }
}

impl PayloadPermit {
    fn admit(mut self, item: probe::ProbeResult) -> Result<BudgetedResult, AppError> {
        let bytes = item.estimated_batch_bytes();
        if bytes > self.bytes {
            // In particular, a failed embedded-cover cache write may leave a BLOB.
            // Fail the scan without finalization rather than discard art or exceed credit.
            return Err(AppError::Failed(format!(
                "Local scan payload is {bytes} bytes (item limit: {} bytes); embedded cover cache fallback or metadata exceeds the retained payload budget",
                self.bytes
            )));
        }
        let released = self.bytes - bytes;
        self.bytes = bytes;
        *self.budget.available.lock() += released;
        self.budget.changed.notify_all();
        Ok(BudgetedResult { item, permit: self })
    }
}

impl Drop for PayloadPermit {
    fn drop(&mut self) {
        *self.budget.available.lock() += self.bytes;
        self.budget.changed.notify_all();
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
    intent: ScanIntent,
    cue_encoding: crate::cue_sheet::CueTextEncoding,
) -> Result<(), AppError> {
    cancel_token.check()?;
    data.app_db
        .begin_library_scan_seen_set(scan_task_id)
        .map_err(|e| {
            AppError::Failed(format!(
                "Failed to prepare local library scan seen set: {}",
                e
            ))
        })?;

    let snapshot = load_probe_snapshot(&data.app_db, root_id).map_err(|error| {
        AppError::Failed(format!("Failed to load local library scan state: {error}"))
    })?;
    let scanned_count = Arc::new(AtomicU64::new(0));
    let worker_count = data.library_scans.max_workers();
    let cover_max_bytes = data.library_scans.cover_max_bytes().max(1);
    let cover_cache_dir = data.runtime_paths.cover_cache_dir.clone();
    let (path_tx, path_rx) = bounded::<PathBuf>(LOCAL_SCAN_CHANNEL_CAPACITY);
    let (write_tx, write_rx) = bounded::<BudgetedResult>(LOCAL_SCAN_CHANNEL_CAPACITY);

    let writer_handle = spawn_local_scan_writer(
        data,
        write_rx,
        Arc::clone(&scanned_count),
        scan_task_id,
        root_id,
        cancel_token.clone(),
    );
    let has_media_snapshot = snapshot.values().any(|entry| entry.media.is_some());
    let probe = Arc::new(probe::ProbeContext {
        snapshot,
        has_media_snapshot,
        intent,
        covers: probe::CoverPolicy {
            max_bytes: cover_max_bytes,
            cache_dir: cover_cache_dir,
        },
    });
    let worker_handles = spawn_local_scan_workers(
        worker_count,
        PayloadBudget::new(LOCAL_SCAN_PAYLOAD_BYTES, LOCAL_SCAN_ITEM_BYTES),
        path_rx,
        write_tx.clone(),
        probe,
        Arc::clone(&scanned_count),
        cancel_token.clone(),
    );
    drop(write_tx);

    let walk_result = discovery::discover(root_path, &cancel_token, |path| {
        send_with_cancel(&path_tx, path, &cancel_token)
    });
    drop(path_tx);

    let worker_result = join_local_scan_workers(worker_handles);
    let writer_result = join_local_scan_writer(writer_handle);

    let cue_paths = match walk_result {
        Ok(paths) => paths,
        Err(error) => {
            clear_library_scan_seen_set(data, scan_task_id);
            return Err(error);
        }
    };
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
        return Err(AppError::Failed(format!(
            "Failed to index {} local media item(s): {}",
            write_summary.failed_count, first_failure
        )));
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

fn load_probe_snapshot(
    database: &crate::app_database::AppDatabase,
    root_id: i64,
) -> Result<HashMap<String, probe::ProbeSnapshotEntry>, crate::app_database::DbError> {
    let mut snapshot = HashMap::<String, probe::ProbeSnapshotEntry>::new();
    database.visit_local_library_scan_state(root_id, |record| match record {
        crate::app_database::LocalLibraryScanState::Media(source_path, media) => {
            snapshot.entry(source_path).or_default().media = Some(media);
        }
        crate::app_database::LocalLibraryScanState::Failure(failure) => {
            snapshot.entry(failure.source_path).or_default().failure =
                Some(probe::PreviousFailureState {
                    mtime: failure.mtime,
                    size_bytes: failure.size_bytes,
                    attempts: failure.attempts,
                    retry_after_epoch_secs: failure.retry_after_epoch_secs,
                });
        }
    })?;
    Ok(snapshot)
}

fn scan_local_cue_sheets(
    data: &Arc<AppState>,
    root_path: &str,
    cue_paths: &[PathBuf],
    scan_task_id: u64,
    cancel_token: &AnalysisCancelToken,
    encoding: crate::cue_sheet::CueTextEncoding,
) -> Result<(), AppError> {
    for cue_path in cue_paths {
        let prepared = cue::prepare(
            &data.app_db,
            std::path::Path::new(root_path),
            cue_path,
            encoding,
            cancel_token,
        )?;
        let cleanup = writer::commit_cue(&data.app_db, scan_task_id, &prepared, cancel_token)?;
        let owned = Arc::clone(data);
        tokio::runtime::Handle::current()
            .block_on(async {
                data.control.submit_wait(move || {
                    if cleanup != crate::app_database::LibraryCleanupReport::default() {
                        crate::application::playback::queue_order::reconcile_runtime_after_library_cleanup(
                            &owned,
                            &cleanup,
                        );
                        owned.changes.publish(&[
                            crate::application::changes::Domain::Catalog,
                            crate::application::changes::Domain::Playlists,
                            crate::application::changes::Domain::Queue,
                            crate::application::changes::Domain::History,
                            crate::application::changes::Domain::Listening,
                            crate::application::changes::Domain::Likes,
                        ]);
                    }
                    Ok(())
                }).await?.result().await
            })?;
    }
    Ok(())
}

fn spawn_local_scan_workers(
    worker_count: usize,
    budget: Arc<PayloadBudget>,
    path_rx: Receiver<PathBuf>,
    write_tx: Sender<BudgetedResult>,
    probe: Arc<probe::ProbeContext>,
    scanned_count: Arc<AtomicU64>,
    cancel_token: AnalysisCancelToken,
) -> Vec<std::thread::JoinHandle<Result<(), AppError>>> {
    (0..worker_count)
        .map(|_| {
            let budget = budget.clone();
            let path_rx = path_rx.clone();
            let write_tx = write_tx.clone();
            let probe = Arc::clone(&probe);
            let scanned_count = Arc::clone(&scanned_count);
            let cancel_token = cancel_token.clone();
            std::thread::spawn(move || {
                for path in path_rx.iter() {
                    cancel_token.check()?;
                    scanned_count.fetch_add(1, Ordering::Relaxed);
                    let reservation = budget.reserve(&cancel_token)?;
                    if let Some(item) = probe.probe(&path, &cancel_token)? {
                        let item = reservation.admit(item).map_err(|error| {
                            AppError::Failed(format!("{}: {error}", path.display()))
                        })?;
                        send_with_cancel(&write_tx, item, &cancel_token)?;
                    }
                }
                Ok(())
            })
        })
        .collect()
}

fn spawn_local_scan_writer(
    data: &Arc<AppState>,
    rx: Receiver<BudgetedResult>,
    scanned_count: Arc<AtomicU64>,
    scan_task_id: u64,
    root_id: i64,
    cancel_token: AnalysisCancelToken,
) -> std::thread::JoinHandle<Result<writer::WriteSummary, AppError>> {
    let database = Arc::clone(&data.app_db);
    let data = Arc::clone(data);
    std::thread::spawn(move || {
        let mut last_progress_scanned = 0;
        writer::write_batches(
            &database,
            writer::ScanIdentity {
                task_id: scan_task_id,
                root_id,
            },
            rx,
            &cancel_token,
            |indexed| {
                let scanned = scanned_count.load(Ordering::Relaxed);
                if scanned.saturating_sub(last_progress_scanned) >= LOCAL_SCAN_PROGRESS_INTERVAL {
                    last_progress_scanned = scanned;
                    persist_library_scan_task(&data, scan_task_id, scanned, indexed);
                }
            },
        )
    })
}

fn join_local_scan_workers(
    handles: Vec<std::thread::JoinHandle<Result<(), AppError>>>,
) -> Result<(), AppError> {
    let mut result = Ok(());
    for handle in handles {
        let joined = join_local_scan_thread(handle).and_then(|result| result);
        if result.is_ok() {
            result = joined;
        }
    }
    result
}

fn join_local_scan_writer(
    handle: std::thread::JoinHandle<Result<writer::WriteSummary, AppError>>,
) -> Result<writer::WriteSummary, AppError> {
    join_local_scan_thread(handle)?
}

fn join_local_scan_thread<T>(handle: std::thread::JoinHandle<T>) -> Result<T, AppError> {
    handle.join().map_err(|payload| {
        let msg = payload
            .downcast_ref::<&'static str>()
            .copied()
            .map(str::to_string)
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(non-string panic payload)".to_string());
        AppError::Failed(format!("Local library scan thread panicked: {}", msg))
    })
}

fn send_with_cancel<T>(
    tx: &Sender<T>,
    value: T,
    cancel_token: &AnalysisCancelToken,
) -> Result<(), AppError> {
    let mut pending = value;
    loop {
        cancel_token.check()?;
        match tx.send_timeout(pending, Duration::from_millis(LOCAL_SCAN_CHANNEL_RETRY_MS)) {
            Ok(()) => return Ok(()),
            Err(SendTimeoutError::Timeout(value)) => pending = value,
            Err(SendTimeoutError::Disconnected(_)) => {
                // An active sender losing its consumer is failure; normal closure follows producer exit.
                return Err(AppError::Failed(
                    "Local library scan pipeline stopped".into(),
                ));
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

#[cfg(test)]
mod tests;

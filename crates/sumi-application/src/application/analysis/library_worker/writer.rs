//! Persist scan facts under the cancellation gate and revalidate versions inside the DB lock.
use super::probe::ProbeResult;
use super::{AnalysisCancelToken, AppError, BudgetedResult, LOCAL_SCAN_DB_BATCH_SIZE};
use crate::app_database::{AppDatabase, LibraryCleanupReport};
use crossbeam::channel::Receiver;

#[derive(Clone, Copy)]
pub(super) struct ScanIdentity {
    pub(super) task_id: u64,
    pub(super) root_id: i64,
}

pub(super) struct WriteSummary {
    pub(super) failed_count: usize,
    pub(super) first_failure: Option<String>,
}

pub(super) struct BatchResult {
    indexed_delta: u64,
    failures: Vec<String>,
}

pub(super) fn write_batches(
    database: &AppDatabase,
    scan: ScanIdentity,
    rx: Receiver<BudgetedResult>,
    cancel_token: &AnalysisCancelToken,
    mut committed: impl FnMut(u64),
) -> Result<WriteSummary, AppError> {
    let mut batch = Vec::with_capacity(LOCAL_SCAN_DB_BATCH_SIZE);
    let mut permits = Vec::with_capacity(LOCAL_SCAN_DB_BATCH_SIZE);
    let mut indexed_count = 0_u64;
    let mut failed_count = 0;
    let mut first_failure = None;

    while let Ok(item) = rx.recv() {
        permits.push(item.permit);
        batch.push(item.item);
        // Never wait for more input while holding a batch's permits: a producer
        // may need that very credit to finish. Commit what is currently ready.
        while batch.len() < LOCAL_SCAN_DB_BATCH_SIZE {
            match rx.try_recv() {
                Ok(item) => {
                    permits.push(item.permit);
                    batch.push(item.item);
                }
                Err(_) => break,
            }
        }

        cancel_token.check()?;
        let result = commit_batch(database, scan, &batch, cancel_token)?;
        indexed_count += result.indexed_delta;
        failed_count += result.failures.len();
        if first_failure.is_none() {
            first_failure = result.failures.into_iter().next();
        }
        batch.clear();
        permits.clear();

        committed(indexed_count);
    }

    cancel_token.check()?;
    Ok(WriteSummary {
        failed_count,
        first_failure,
    })
}

pub(super) fn commit_batch(
    db: &crate::app_database::AppDatabase,
    scan: ScanIdentity,
    batch: &[ProbeResult],
    cancel_token: &AnalysisCancelToken,
) -> Result<BatchResult, AppError> {
    let ScanIdentity {
        task_id: scan_task_id,
        root_id,
    } = scan;
    let _commit = cancel_token.commit()?;
    let mut failures = Vec::new();
    let mut seen_media_ids = Vec::with_capacity(batch.len());
    let mut indexed_delta = 0_u64;
    let mut parsed_tracks = Vec::new();
    let mut parsed_records = Vec::new();
    let mut probe_failures = Vec::new();
    let mut clear_failure_paths = Vec::new();

    for item in batch {
        cancel_token.check()?;
        match item {
            ProbeResult::Seen(media_id) => {
                seen_media_ids.push(media_id.clone());
                indexed_delta += 1;
            }
            ProbeResult::Failed {
                existing_media_id,
                failure,
            } => {
                probe_failures.push(failure.clone());
                seen_media_ids.extend(existing_media_id.iter().cloned());
            }
            ProbeResult::ResolvedIgnored {
                source_path,
                existing_media_id,
            } => {
                clear_failure_paths.push(source_path.clone());
                seen_media_ids.extend(existing_media_id.iter().cloned());
            }
            ProbeResult::Parsed(track) => {
                probe_failures.extend(track.probe_failure.iter().cloned());
                parsed_tracks.push(track);
                parsed_records.push(crate::app_database::MediaMetadataScanInput {
                    codec: crate::app_database::MediaCodecUpdate::Probed(track.codec.as_deref()),
                    source_path: &track.source_path,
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
    db.store_local_metadata_probe_failures(root_id, scan_task_id, &probe_failures)
        .map_err(AppError::Database)?;
    let clear_cover_art_source_paths = parsed_tracks
        .iter()
        .filter(|track| track.cover_art_file.is_none() && track.metadata.cover_art.is_none())
        .map(|track| track.source_path.clone())
        .collect::<Vec<_>>();
    // The commit guard fences this whole write against cancellation. The
    // database callback only validates file versions after acquiring its lock.
    let parsed_report = db
        .record_local_scan_metadata_batch_checked_with_cover_cleanup(
            &parsed_records,
            &clear_cover_art_source_paths,
            || {
                for item in batch {
                    if let ProbeResult::Parsed(track) = item {
                        let current = std::fs::metadata(&track.source_path)
                            .map_err(|e| format!("Media changed during scan: {e}"))?;
                        if current.len() != track.size || current.modified().ok() != track.modified
                        {
                            return Err(format!(
                                "Media changed during scan: {}",
                                track.source_path
                            ));
                        }
                    }
                }
                Ok(())
            },
        )
        .map_err(|error| match error {
            crate::app_database::MediaMetadataBatchWriteError::Database(error) => {
                AppError::Database(error)
            }
            crate::app_database::MediaMetadataBatchWriteError::Validation(message) => {
                AppError::Failed(message)
            }
        })?;
    if parsed_report.fallback_count > 0 {
        log::debug!(
            "Local scan metadata batch used safe identity fallback for {} of {} records",
            parsed_report.fallback_count,
            parsed_report.results.len()
        );
    }
    for (track, result) in parsed_tracks.into_iter().zip(parsed_report.results) {
        let path = &track.source_path;
        match result {
            Ok(media_id) => {
                seen_media_ids.push(media_id);
                indexed_delta += 1;
                if track.clears_previous_failure {
                    clear_failure_paths.push(path.clone());
                }
            }
            Err(e) => {
                let message = format!("{} ({})", path, e);
                log::warn!("Failed to index '{}': {}", path, e);
                failures.push(message);
            }
        }
    }

    cancel_token.check()?;
    db.clear_local_metadata_probe_failures(root_id, &clear_failure_paths)
        .map_err(AppError::Database)?;
    db.mark_library_scan_seen_media_ids(scan_task_id, &seen_media_ids)
        .map_err(|e| AppError::Failed(format!("Failed to persist local scan seen set: {}", e)))?;

    Ok(BatchResult {
        indexed_delta,
        failures,
    })
}

pub(super) fn commit_cue(
    database: &AppDatabase,
    scan_task_id: u64,
    prepared: &super::cue::CueScan,
    cancel_token: &AnalysisCancelToken,
) -> Result<LibraryCleanupReport, AppError> {
    let records = prepared
        .audio
        .iter()
        .map(|audio| {
            let super::cue::CueAudio {
                path,
                metadata: local,
                codec,
                version,
            } = audio;
            Ok(crate::app_database::MediaMetadataScanInput {
                source_path: path,
                metadata: &local.metadata,
                codec: crate::app_database::MediaCodecUpdate::Probed(codec.as_deref()),
                duration_secs: local.duration_secs,
                sample_rate: local.sample_rate,
                channels: local.channels,
                bitrate_bps: local.bitrate_bps,
                bits_per_sample: local.bits_per_sample,
                mtime: Some(version.modified_epoch_millis()?),
                created_at: version.created_epoch_secs(),
                size_bytes: Some(version.size),
                cover_art_file: None,
            })
        })
        .collect::<Result<Vec<_>, String>>()
        .map_err(AppError::Failed)?;
    cancel_token.check()?;
    let cleanup = {
        let _commit = cancel_token.commit()?;
        database
            .store_scanned_cue_sheet(scan_task_id, &prepared.sheet, &records, || {
                for version in &prepared.versions {
                    version.validate()?;
                }
                Ok(())
            })
            .map_err(AppError::from)?
    };
    Ok(cleanup)
}

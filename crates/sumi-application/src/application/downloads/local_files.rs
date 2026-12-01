//! Local reuse validates durable download records against the current filesystem.
use super::{AppError, OwnedFile};
use crate::{
    app_database::AppDatabase,
    stream_quality::{QualityPreference, StreamQuality},
    TrackId,
};
use std::path::PathBuf;

#[derive(Debug)]
pub(crate) struct StoredDownloadFile {
    pub track_id: TrackId,
    pub path: PathBuf,
    pub quality: StreamQuality,
    pub fingerprint: OwnedFile,
}

#[derive(Debug)]
pub(crate) struct DownloadedFile {
    pub track_id: TrackId,
    pub path: PathBuf,
    pub quality: StreamQuality,
}

fn verify(record: StoredDownloadFile) -> Result<Option<DownloadedFile>, AppError> {
    // Missing/replaced files are absent. Unreadable files and corrupt stored
    // fingerprints are errors, rather than silently becoming a fresh download.
    if !record.fingerprint.matches_path(&record.path)? {
        return Ok(None);
    }
    Ok(Some(DownloadedFile {
        track_id: record.track_id,
        path: record.path,
        quality: record.quality,
    }))
}

pub(crate) fn available_files(database: &AppDatabase) -> Result<Vec<DownloadedFile>, AppError> {
    database
        .stored_download_files(None)?
        .into_iter()
        .filter_map(|record| verify(record).transpose())
        .collect()
}

pub(crate) fn find_file(
    database: &AppDatabase,
    track: TrackId,
    requested: QualityPreference,
) -> Result<Option<DownloadedFile>, AppError> {
    let mut candidates: Vec<_> = database
        .stored_download_files(Some(track))?
        .into_iter()
        .filter_map(|record| {
            (record.quality.matches_track(track) && record.quality.satisfies(requested))
                .then_some((record.quality.selection_rank(), record))
        })
        .collect();
    candidates.sort_by_key(|(rank, _)| *rank);
    for (_, record) in candidates {
        if let Some(file) = verify(record)? {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

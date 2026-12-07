//! Local reuse validates durable download records against the current filesystem.
use super::AppError;
use crate::download::StoredDownloadFile;
use crate::{
    TrackId,
    app_database::AppDatabase,
    stream_quality::{QualityPreference, StreamQuality},
};
use std::path::PathBuf;

#[derive(Debug)]
pub(crate) struct DownloadedFile {
    pub track_id: TrackId,
    pub path: PathBuf,
    pub quality: StreamQuality,
}

fn verify(record: StoredDownloadFile) -> Result<Option<DownloadedFile>, AppError> {
    // Missing/replaced files are absent. Unreadable files and corrupt stored
    // fingerprints are errors, rather than silently becoming a fresh download.
    if !record
        .fingerprint
        .matches_path(&record.path)
        .map_err(|error| AppError::Failed(format!("Read downloaded file identity: {error}")))?
    {
        return Ok(None);
    }
    Ok(Some(DownloadedFile {
        track_id: record.track_id,
        path: record.path,
        quality: record.quality,
    }))
}

#[cfg(test)]
pub(crate) fn available_files(database: &AppDatabase) -> Result<Vec<DownloadedFile>, AppError> {
    available_files_checked(database, &|| Ok(()))
}

pub(crate) fn available_files_checked(
    database: &AppDatabase,
    check: &impl Fn() -> Result<(), AppError>,
) -> Result<Vec<DownloadedFile>, AppError> {
    check()?;
    database
        .stored_download_files(None)?
        .into_iter()
        .filter_map(|record| check().and_then(|()| verify(record)).transpose())
        .collect()
}

pub(crate) fn find_file(
    database: &AppDatabase,
    track: TrackId,
    requested: QualityPreference,
) -> Result<Option<DownloadedFile>, AppError> {
    find_matching_file(database, track, Some(requested), &|| Ok(()))
}

pub(crate) fn find_available_file(
    database: &AppDatabase,
    track: TrackId,
) -> Result<Option<DownloadedFile>, AppError> {
    find_available_file_checked(database, track, &|| Ok(()))
}

pub(crate) fn find_available_file_checked(
    database: &AppDatabase,
    track: TrackId,
    check: &impl Fn() -> Result<(), AppError>,
) -> Result<Option<DownloadedFile>, AppError> {
    find_matching_file(database, track, None, check)
}

fn find_matching_file(
    database: &AppDatabase,
    track: TrackId,
    requested: Option<QualityPreference>,
    check: &impl Fn() -> Result<(), AppError>,
) -> Result<Option<DownloadedFile>, AppError> {
    check()?;
    let mut candidates: Vec<_> = database
        .stored_download_files(Some(track))?
        .into_iter()
        .filter_map(|record| {
            (record.quality.matches_track(track)
                && requested.is_none_or(|requested| record.quality.satisfies(requested)))
            .then_some((record.quality.selection_rank(), record))
        })
        .collect();
    candidates.sort_by_key(|(rank, _)| *rank);
    for (_, record) in candidates {
        check()?;
        if let Some(file) = verify(record)? {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

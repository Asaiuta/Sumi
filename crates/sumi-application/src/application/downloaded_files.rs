//! Local reuse validates durable download records against the current filesystem.
use super::AppError;
use crate::download::StoredDownloadFile;
use crate::{
    TrackId,
    app_database::AppDatabase,
    stream_quality::{QualityPreference, StreamQuality},
};
use std::{collections::HashSet, path::PathBuf};

const FILE_SNAPSHOT_PAGE_SIZE: usize = 256;

#[derive(Debug)]
pub(crate) struct DownloadedFile {
    pub path: PathBuf,
    pub quality: StreamQuality,
}

fn fingerprint_matches(record: &StoredDownloadFile) -> Result<bool, AppError> {
    // Missing/replaced files are absent. Unreadable files and corrupt stored
    // fingerprints are errors, rather than silently becoming a fresh download.
    record
        .fingerprint
        .matches_path(&record.path)
        .map_err(|error| AppError::Failed(format!("Read downloaded file identity: {error}")))
}

fn verify(record: StoredDownloadFile) -> Result<Option<DownloadedFile>, AppError> {
    if !fingerprint_matches(&record)? {
        return Ok(None);
    }
    Ok(Some(DownloadedFile {
        path: record.path,
        quality: record.quality,
    }))
}

#[cfg(test)]
pub(crate) fn available_files(database: &AppDatabase) -> Result<Vec<DownloadedFile>, AppError> {
    available_files_checked(database, &|| Ok(()))
}

#[cfg(test)]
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

pub(crate) fn available_ids_checked(
    database: &AppDatabase,
    check: &impl Fn() -> Result<(), AppError>,
) -> Result<HashSet<TrackId>, AppError> {
    available_ids_checked_with_page_size(database, check, FILE_SNAPSHOT_PAGE_SIZE)
}

pub(crate) fn available_ids_checked_with_page_size(
    database: &AppDatabase,
    check: &impl Fn() -> Result<(), AppError>,
    page_size: usize,
) -> Result<HashSet<TrackId>, AppError> {
    let page_size = page_size.max(1);
    let mut ids = HashSet::new();
    check()?;
    database.visit_stored_download_file_pages::<AppError>(page_size, |records| {
        for record in records {
            check()?;
            if fingerprint_matches(&record)? {
                ids.insert(record.track_id);
            }
        }
        Ok(())
    })?;
    Ok(ids)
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

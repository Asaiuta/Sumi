//! Validate an enqueue request and decide local reuse before the queue transaction.
use super::{
    AppError, DownloadBatch, DownloadSettings, DownloadTrack, Enqueued, MAX_BATCH, downloaded_files,
};
use crate::app_database::AppDatabase;

pub(crate) fn enqueue_downloads(
    database: &AppDatabase,
    tracks: Vec<DownloadTrack>,
    settings: DownloadSettings,
    user_id: Option<i64>,
) -> Result<Enqueued, AppError> {
    if tracks.is_empty() || tracks.len() > MAX_BATCH {
        return Err(AppError::InvalidInput(
            "Download batch must contain 1–200 tracks".into(),
        ));
    }
    settings.validate().map_err(AppError::InvalidInput)?;
    for track in &tracks {
        track.validate().map_err(AppError::InvalidInput)?;
        if !settings.quality.supports(track.track_id) {
            return Err(AppError::InvalidInput(
                "Quality preference is specific to a different provider".into(),
            ));
        }
    }
    let mut already_available = 0;
    let mut pending = Vec::with_capacity(tracks.len());
    for track in tracks {
        if downloaded_files::find_file(database, track.track_id, settings.quality)?.is_some() {
            already_available += 1;
        } else {
            pending.push(track);
        }
    }
    database
        .insert_download_batch(DownloadBatch {
            tracks: pending,
            already_available,
            settings,
            user_id,
        })
        .map_err(AppError::from)
}

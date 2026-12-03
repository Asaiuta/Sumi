//! Validate an enqueue request and decide local reuse before the queue transaction.
use super::{
    downloaded_files, AdmissionTrack, AppError, DownloadBatch, DownloadSettings, DownloadTrack,
    Enqueued, MAX_BATCH,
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
    let tracks = tracks
        .into_iter()
        .map(|track| {
            if downloaded_files::find_file(database, track.track_id, settings.quality)?.is_some() {
                Ok(AdmissionTrack::Available)
            } else {
                Ok(AdmissionTrack::Download(track))
            }
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    database
        .insert_download_batch(DownloadBatch {
            tracks,
            settings,
            user_id,
        })
        .map_err(AppError::from)
}

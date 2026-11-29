//! User download settings; independent from opportunistic playback caching.
mod export;
mod files;
mod metadata;
mod network;
mod settings;
mod source;
mod transfer;
mod types;
mod worker;
pub(crate) use files::OwnedFile;
pub use settings::{
    DownloadSettings, FileName, FolderScheme, LyricFormat, Overwrite, SettingsChange,
};
pub use types::*;

pub(crate) fn download_ceiling(value: &serde_json::Value) -> Option<String> {
    let privilege = value.get("privilege").unwrap_or(value);
    ["downloadMaxBrLevel", "dlLevel"]
        .iter()
        .filter_map(|key| privilege.get(key)?.as_str())
        .filter_map(|level| super::online::quality::quality_rank(level).map(|rank| (rank, level)))
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, level)| level.to_ascii_lowercase())
}

pub fn quality_allowed(level: &str, ceiling: Option<&str>) -> bool {
    let Some(rank) = super::online::quality::quality_rank(level) else {
        return false;
    };
    ceiling
        .and_then(super::online::quality::quality_rank)
        .is_none_or(|maximum| rank >= maximum)
}
pub(crate) use worker::{spawn_supervisor, DownloadState};

use super::{changes::Domain, jobs::Ticket, AppError, AppServices};

#[derive(Clone)]
pub struct DownloadService(AppServices);

impl DownloadService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn settings(&self) -> Result<Ticket<DownloadSettings>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut settings = owned.download_settings.get();
            settings.resolved_dir = settings
                .dir
                .clone()
                .or_else(|| settings::default_directory().ok());
            Ok(settings)
        })
    }

    /// Applies one field to the authoritative document on the control lane.
    pub fn change_settings(
        &self,
        change: SettingsChange,
    ) -> Result<Ticket<DownloadSettings>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut saved = owned
                .download_settings
                .change(
                    |settings| {
                        change.apply(settings);
                        settings.validate()
                    },
                    |_| {},
                )
                .map_err(AppError::Failed)?;
            owned.changes.publish(&[Domain::Settings]);
            owned.downloads.wake.notify_one();
            saved.resolved_dir = saved
                .dir
                .clone()
                .or_else(|| settings::default_directory().ok());
            Ok(saved)
        })
    }

    pub fn enqueue(
        &self,
        tracks: Vec<DownloadTrack>,
        quality: Option<String>,
    ) -> Result<Ticket<Enqueued>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut settings = owned.download_settings.get();
            if !settings.enabled {
                return Err(AppError::Conflict("下载功能尚未启用".into()));
            }
            if let Some(quality) = quality {
                settings.quality = quality;
            }
            if settings.dir.is_none() {
                settings.dir = Some(settings::default_directory()?);
            }
            let user = owned
                .app_db
                .active_ncm_account()
                .map_err(AppError::Failed)?
                .map(|a| a.user_id);
            let result = owned
                .app_db
                .enqueue_downloads(tracks, settings, user)
                .map_err(AppError::Failed)?;
            owned.changes.publish(&[Domain::Downloads]);
            owned.downloads.wake.notify_one();
            Ok(result)
        })
    }

    pub fn page(
        &self,
        filter: Filter,
        offset: usize,
        limit: usize,
    ) -> Result<Ticket<DownloadPage>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            owned
                .app_db
                .download_page(filter, offset, limit)
                .map_err(AppError::Failed)
        })
    }

    pub fn progress(&self) -> Result<Option<Progress>, AppError> {
        use std::sync::atomic::Ordering;
        let state = self.0.state()?;
        let active = state.downloads.active.lock();
        Ok(active.as_ref().map(|a| Progress {
            job_id: a.id,
            received: a.meter.received.load(Ordering::Relaxed),
            total: a.meter.total.load(Ordering::Relaxed),
        }))
    }

    pub fn subscribe_progress(
        &self,
        id: i64,
    ) -> Result<tokio::sync::watch::Receiver<Progress>, AppError> {
        let state = self.0.state()?;
        let active = state.downloads.active.lock();
        active
            .as_ref()
            .filter(|active| active.id == id)
            .map(|active| active.meter.subscribe())
            .ok_or_else(|| AppError::NotFound("Download progress is no longer available".into()))
    }

    pub fn action(&self, id: i64, action: Action) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut job = owned
                .app_db
                .download_job(id)
                .map_err(AppError::Failed)?
                .ok_or_else(|| AppError::NotFound("下载任务不存在".into()))?;
            {
                let mut active = owned.downloads.active.lock();
                if let Some(active) = active.as_mut().filter(|a| a.id == id) {
                    if active.committing {
                        return Err(AppError::Conflict("文件正在完成写入，请稍后重试".into()));
                    }
                    active.stop = match action {
                        Action::Pause => Status::Paused,
                        Action::Cancel => Status::Cancelled,
                        _ => return Err(AppError::Conflict("任务正在下载".into())),
                    };
                    active.cancel.cancel();
                    return Ok(());
                }
            }
            if let Some(publication) = job.publication.clone() {
                if let Some(published) = publication.recover()? {
                    job.file_path = Some(published.path);
                    job.owned_files = published.owned;
                    job.warning = published.warning;
                    job.status = Status::Done;
                }
                job.publication = None;
                owned
                    .app_db
                    .store_download(&job)
                    .map_err(AppError::Failed)?;
            }
            match (action, job.status) {
                (Action::Pause, Status::Queued) => job.status = Status::Paused,
                (Action::Cancel, Status::Queued | Status::Paused | Status::Failed) => {
                    job.status = Status::Cancelled;
                    let _ = std::fs::remove_file(worker::part(&owned, id));
                    job.received = 0;
                    job.validator = None;
                }
                (Action::Resume, Status::Paused)
                | (Action::Retry, Status::Failed | Status::Cancelled) => {
                    if !owned.download_settings.get().enabled {
                        return Err(AppError::Conflict("下载功能尚未启用".into()));
                    }
                    job.user_id = owned
                        .app_db
                        .active_ncm_account()
                        .map_err(AppError::Failed)?
                        .map(|a| a.user_id);
                    job.status = Status::Queued;
                    job.error = None;
                }
                (
                    Action::Remove,
                    Status::Done | Status::Failed | Status::Cancelled | Status::Paused,
                ) => {
                    files::remove_owned(&job.owned_files)?;
                    let _ = std::fs::remove_file(worker::part(&owned, id));
                    owned
                        .app_db
                        .remove_download_record(id)
                        .map_err(AppError::Failed)?;
                    owned.changes.publish(&[Domain::Downloads, Domain::Catalog]);
                    owned.downloads.wake.notify_one();
                    return Ok(());
                }
                _ => return Err(AppError::Conflict("该操作不适用于当前下载状态".into())),
            }
            owned
                .app_db
                .store_download(&job)
                .map_err(AppError::Failed)?;
            owned.changes.publish(&[Domain::Downloads]);
            owned.downloads.wake.notify_one();
            Ok(())
        })
    }

    pub fn downloaded_ids(&self) -> Result<Ticket<Vec<crate::TrackId>>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.db_jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            Ok(owned
                .app_db
                .downloaded_files()
                .map_err(AppError::Failed)?
                .into_iter()
                .map(|(id, _, _)| id)
                .collect())
        })
    }

    pub fn clear_completed(&self) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            owned
                .app_db
                .clear_completed_downloads()
                .map_err(AppError::Failed)?;
            owned.changes.publish(&[Domain::Downloads]);
            Ok(())
        })
    }
}

/// Called on the same control lane as account changes; a running job keeps its cookie.
pub(crate) fn account_changed(
    state: &std::sync::Arc<super::state::AppState>,
) -> Result<(), AppError> {
    let user = state
        .app_db
        .active_ncm_account()
        .map_err(AppError::Failed)?
        .map(|a| a.user_id);
    state
        .app_db
        .invalidate_download_account(user)
        .map_err(AppError::Failed)?;
    state.changes.publish(&[Domain::Downloads]);
    state.downloads.wake.notify_one();
    Ok(())
}

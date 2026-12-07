//! User download settings; independent from opportunistic playback caching.
use crate::stream_quality::QualityPreference;
mod admission;
mod completion;
use super::downloaded_files;
pub(crate) use admission::enqueue_downloads;
mod actions;
mod export;
mod files;
mod metadata;
mod network;
mod scans;
mod settings;
mod snapshot;
pub use snapshot::DownloadedSnapshot;
mod source;
mod transfer;
mod worker;
use crate::download::*;

pub(crate) use worker::{DownloadState, spawn_supervisor};

use super::{AppError, AppServices, changes::Domain, jobs::Ticket};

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
        quality: Option<QualityPreference>,
    ) -> Result<Ticket<Enqueued>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut settings = owned.download_settings.get();
            if !settings.enabled {
                return Err(AppError::Conflict("Downloads are not enabled".into()));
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
                .map_err(AppError::from)?
                .map(|a| a.user_id);
            let result = enqueue_downloads(&owned.app_db, tracks, settings, user)?;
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
                .map_err(AppError::from)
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
                .map_err(AppError::from)?
                .ok_or_else(|| AppError::NotFound("Download task not found".into()))?;
            {
                let mut active = owned.downloads.active.lock();
                if let Some(active) = active.as_mut().filter(|a| a.id == id) {
                    if active.committing {
                        return Err(AppError::Conflict(
                            "The file is being finalized. Try again shortly".into(),
                        ));
                    }
                    active.stop = StopIntent::from_action(action)?;
                    active.cancel.cancel();
                    return Ok(());
                }
            }
            if let Some(publication) = job.publication.clone() {
                if let Some(published) = publication.recover()? {
                    completion::complete_publication(
                        &owned.app_db,
                        &owned.downloads.files,
                        &mut job,
                        published,
                    )?;
                    owned.changes.publish(&[Domain::Downloads, Domain::Catalog]);
                } else {
                    job.publication = None;
                    owned.app_db.store_download(&job).map_err(AppError::from)?;
                }
            }
            match job.idle_action(action)? {
                IdleAction::Pause => job.pause(),
                IdleAction::Cancel => {
                    job.cancel();
                    let _ = std::fs::remove_file(worker::part(&owned, id));
                }
                IdleAction::Restart => {
                    if !owned.download_settings.get().enabled {
                        return Err(AppError::Conflict("Downloads are not enabled".into()));
                    }
                    let user = owned
                        .app_db
                        .active_ncm_account()
                        .map_err(AppError::from)?
                        .map(|a| a.user_id);
                    job.restart(user);
                }
                IdleAction::Remove => {
                    files::remove_owned(&job.owned_files)?;
                    let _ = std::fs::remove_file(worker::part(&owned, id));
                    owned
                        .app_db
                        .remove_download_record(id)
                        .map_err(AppError::from)?;
                    owned.downloads.files.invalidate([job.track.track_id]);
                    owned.changes.publish(&[Domain::Downloads, Domain::Catalog]);
                    owned.downloads.wake.notify_one();
                    return Ok(());
                }
            }
            owned.app_db.store_download(&job).map_err(AppError::from)?;
            owned.changes.publish(&[Domain::Downloads]);
            owned.downloads.wake.notify_one();
            Ok(())
        })
    }

    /// Explicit disk validation, also used by non-UI callers.
    pub fn downloaded_ids(&self) -> Result<Ticket<Vec<crate::TrackId>>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.db_jobs.spawn_blocking(move |cancel| {
            let snapshot =
                owned
                    .downloads
                    .files
                    .read(&owned.app_db, true, &cancel, &owned.closing)?;
            Ok(snapshot.ids.iter().copied().collect())
        })
    }

    /// Task notifications reuse verified facts. Startup, reactivation and manual
    /// refresh pass `refresh=true` to observe external deletion/replacement.
    pub fn downloaded_snapshot(
        &self,
        refresh: bool,
        cancel: super::jobs::Cancellation,
    ) -> Result<Ticket<DownloadedSnapshot>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.db_jobs.spawn_blocking(move |closing| {
            closing.check()?;
            owned
                .downloads
                .files
                .read(&owned.app_db, refresh, &cancel, &owned.closing)
        })
    }

    /// Returns a currently available completed file for a track, if present.
    /// Stored paths are revalidated against their publication fingerprint.
    pub fn downloaded_file(
        &self,
        track: crate::TrackId,
    ) -> Result<Ticket<Option<std::path::PathBuf>>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.db_jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            let file = downloaded_files::find_available_file(&owned.app_db, track)?;
            Ok(file.map(|file| file.path))
        })
    }

    pub fn clear_completed(&self) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            owned
                .app_db
                .clear_completed_downloads()
                .map_err(AppError::from)?;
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
        .map_err(AppError::from)?
        .map(|a| a.user_id);
    state
        .app_db
        .invalidate_download_account(user)
        .map_err(AppError::from)?;
    state.changes.publish(&[Domain::Downloads]);
    state.downloads.wake.notify_one();
    Ok(())
}

use super::tasks::{LoudnessResult, StartedTask, TaskKind, TaskOwner, TaskResult, TaskStatus};
use super::AnalysisCancelToken;
use crate::application::playback::source_access::{resolve_media_source, ResolvedMediaSource};
use crate::application::{
    jobs::{Cancellation, Ticket},
    queue::QueueSource,
    AppError, AppServices,
};
use serde::Serialize;

#[derive(Clone)]
pub struct AnalysisService(pub(super) AppServices);

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalysisSource {
    Cache,
    Fresh,
}

pub struct LoudnessAnalysis {
    pub source: AnalysisSource,
    pub track_loudness: LoudnessResult,
}

#[derive(Clone, Debug, Serialize)]
pub struct LoudnessSnapshot {
    pub integrated_lufs: f64,
    pub short_term_lufs: f64,
    pub momentary_lufs: f64,
    pub loudness_range: f64,
    pub true_peak_dbtp: f64,
    pub current_gain_db: f64,
    pub target_gain_db: f64,
}

impl AnalysisService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn loudness(&self) -> Result<Ticket<LoudnessSnapshot>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let info = owned.player.lock().get_loudness_info();
            Ok(LoudnessSnapshot {
                integrated_lufs: info.integrated_lufs,
                short_term_lufs: info.short_term_lufs,
                momentary_lufs: info.momentary_lufs,
                loudness_range: info.loudness_range,
                true_peak_dbtp: info.true_peak_dbtp,
                current_gain_db: info.current_gain_db,
                target_gain_db: info.target_gain_db,
            })
        })
    }

    pub fn scan_loudness(
        &self,
        source: QueueSource,
        cancel: Cancellation,
    ) -> Result<Ticket<LoudnessAnalysis>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        let captured = state.control.submit(move || {
            resolve_media_source(&owned.app_db, &source.path, source.source_key.as_deref())
                .map_err(AppError::InvalidInput)
        })?;
        let owned = state.clone();
        state.analysis.background_jobs.spawn_drain(async move {
            let token = AnalysisCancelToken::new();
            let operation = async {
                loudness_analysis(&owned, captured.result().await?, token.clone(), true).await
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => { token.cancel(); Err(AppError::Cancelled) }
                result = operation => result,
            }
        })
    }

    pub fn start_loudness(
        &self,
        source: QueueSource,
        store: bool,
    ) -> Result<Ticket<StartedTask>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            if owned.closing.is_cancelled() {
                return Err(AppError::Closing);
            }
            let resolved =
                resolve_media_source(&owned.app_db, &source.path, source.source_key.as_deref())
                    .map_err(AppError::InvalidInput)?;
            let token = AnalysisCancelToken::new();
            let started = owned.analysis_tasks.create(
                TaskKind::ScanLoudness,
                resolved.path.clone(),
                store,
                None,
                token.clone(),
            )?;
            let id = started.task_id;
            let worker_state = owned.clone();
            // Create the guard before submission so rejection also releases ownership.
            let owner = TaskOwner::new(owned.clone(), id);
            owned.analysis.background_jobs.spawn_drain(async move {
                let _owner = owner;
                worker_state
                    .analysis_tasks
                    .update(id, TaskStatus::Running, None, None)?;
                let result = loudness_analysis(&worker_state, resolved, token, store).await;
                match result {
                    Ok(result) => worker_state.analysis_tasks.update(
                        id,
                        TaskStatus::Success,
                        Some(TaskResult::Loudness(result.track_loudness)),
                        None,
                    ),
                    Err(error) => worker_state.analysis_tasks.update(
                        id,
                        status_for_error(&error),
                        None,
                        Some(error.to_string()),
                    ),
                }
            })?;
            Ok(started)
        })
    }
}

async fn loudness_analysis(
    state: &std::sync::Arc<crate::application::state::AppState>,
    resolved: ResolvedMediaSource,
    token: AnalysisCancelToken,
    store: bool,
) -> Result<LoudnessAnalysis, AppError> {
    let compute_state = state.clone();
    let frame_range = resolved.cue_range_frames;
    let path = resolved.path;
    let access = resolved.access;
    let (track, source) = state
        .analysis
        .runtime
        .run_with_token(token.clone(), move |cancel| {
            cancel.check()?;
            if frame_range.is_none() {
                if let Some(track) =
                    super::loudness::try_get_cached_loudness(&compute_state, &path, &access)
                {
                    return Ok((track, AnalysisSource::Cache));
                }
            }
            let track =
                super::loudness::analyze_track_loudness(path, access, frame_range, cancel.clone())?;
            cancel.check()?;
            Ok((track, AnalysisSource::Fresh))
        })
        .await?;
    if state.closing.is_cancelled() || token.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    let result = LoudnessResult::from(&track);
    if store && frame_range.is_none() {
        let owned = state.clone();
        state
            .control
            .submit_wait(move || {
                token.check()?;
                if owned.closing.is_cancelled() {
                    return Err(AppError::Closing);
                }
                super::loudness::try_store_loudness(&owned, &track);
                Ok(())
            })
            .await?
            .result()
            .await?;
    }
    Ok(LoudnessAnalysis {
        source,
        track_loudness: result,
    })
}

pub(super) fn status_for_error(error: &AppError) -> TaskStatus {
    match error {
        AppError::Cancelled | AppError::Closing => TaskStatus::Canceled,
        AppError::Timeout(_) => TaskStatus::Timeout,
        _ => TaskStatus::Error,
    }
}

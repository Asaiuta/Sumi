//! Queue-owned admission, lazy provider resolution and ordered publication.
use super::{AppError, AppServices, QueueItem, QueueService, Ticket};
use crate::track_metadata::ProviderTrackMetadata;
use crate::{
    TrackId,
    app_database::{OnlineQueueTrack, QueueEntryInput, QueueEntryRecord, QueuePlacement},
    application::{
        changes::Domain,
        jobs::Cancellation,
        ncm::{queue_resolver::QueueSession, types::NcmAccountIdentity},
        state::{AppState, PlaybackIntentToken},
    },
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const PREPARATION_TIMEOUT: Duration = Duration::from_secs(12);

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug)]
pub enum QueueAction {
    Play(usize),
    PlayNow,
    Append,
    Next,
    BatchNext,
}

impl QueueAction {
    fn start(self) -> Option<usize> {
        match self {
            Self::Play(index) => Some(index),
            Self::PlayNow => Some(0),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct QueueTrack {
    pub id: TrackId,
    pub metadata: ProviderTrackMetadata,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub artwork_url: Option<String>,
    pub display: crate::application::catalog::TrackDisplay,
}

struct Preparation {
    state: Arc<AppState>,
    cancel: Cancellation,
    deadline: Instant,
    intent: Option<PlaybackIntentToken>,
    ncm: Option<QueueSession>,
}

impl Preparation {
    fn check_current(&self) -> Result<(), AppError> {
        self.state.closing.check()?;
        self.cancel.check()?;
        if Instant::now() >= self.deadline {
            return Err(AppError::Timeout("Queue preparation timed out".into()));
        }
        if self
            .intent
            .is_some_and(|intent| !self.state.playback.is_intent_current(intent))
        {
            return Err(AppError::Conflict(
                "Playback changed while preparing queue entry".into(),
            ));
        }
        if let Some(ncm) = &self.ncm {
            ncm.check_current()?;
        }
        Ok(())
    }

    async fn resolve(&self, track: &OnlineQueueTrack) -> Result<String, AppError> {
        self.check_current()?;
        let cancel = Cancellation::default();
        let resolve = async {
            if track.track_id.ncm().is_some() {
                return self
                    .ncm
                    .as_ref()
                    .ok_or_else(|| {
                        AppError::InvalidInput("NetEase queue source has no account session".into())
                    })?
                    .resolve(track)
                    .await;
            }
            AppServices::from_state(&self.state)
                .authorized_catalog()
                .resolve_active_stream(
                    track.track_id,
                    Some(track.provider_metadata.clone()),
                    None,
                    true,
                    cancel.clone(),
                )?
                .result()
                .await
                .map(|stream| stream.url)
        };
        let result = tokio::select! {
            biased;
            _ = self.state.closing.cancelled() => Err(AppError::Cancelled),
            _ = self.cancel.cancelled() => Err(AppError::Cancelled),
            result = tokio::time::timeout_at(self.deadline.into(), resolve) =>
                result.unwrap_or_else(|_| Err(AppError::Timeout("Queue preparation timed out".into()))),
        };
        cancel.cancel();
        result
    }
}

impl QueueService {
    pub fn queue_tracks(
        &self,
        tracks: Vec<QueueTrack>,
        account: Option<NcmAccountIdentity>,
        action: QueueAction,
    ) -> Result<Ticket<()>, AppError> {
        let needs_ncm = tracks.iter().any(|track| track.id.ncm().is_some());
        let entries = inputs(account.and_then(|account| account.user_id), tracks)?;
        self.submit_queue(
            entries.len(),
            needs_ncm,
            account,
            action,
            Cancellation::default(),
            move |_| Ok(entries),
        )
    }

    /// Preserve mixed-list positions and apply the normal source checks on the control lane.
    pub fn queue_items(
        &self,
        items: Vec<QueueItem>,
        account: Option<NcmAccountIdentity>,
        action: QueueAction,
        cancel: Cancellation,
    ) -> Result<Ticket<()>, AppError> {
        let needs_ncm = items.iter().any(QueueItem::needs_ncm);
        let user = account.and_then(|account| account.user_id);
        validate_count(items.len())?;
        self.submit_queue(
            items.len(),
            needs_ncm,
            account,
            action,
            cancel,
            move |state| {
                items
                    .into_iter()
                    .map(|item| match item {
                        QueueItem::Source(source) => super::resolve_input(state, &source),
                        QueueItem::Online(track) => {
                            online_track(user, *track).map(QueueEntryInput::online_pending)
                        }
                    })
                    .collect()
            },
        )
    }

    fn submit_queue(
        &self,
        count: usize,
        needs_ncm: bool,
        account: Option<NcmAccountIdentity>,
        action: QueueAction,
        cancel: Cancellation,
        prepare_entries: impl FnOnce(&AppState) -> Result<Vec<QueueEntryInput>, AppError>
        + Send
        + 'static,
    ) -> Result<Ticket<()>, AppError> {
        if needs_ncm && account.is_none() {
            return Err(AppError::InvalidInput(
                "NetEase queue requires the selected account identity".into(),
            ));
        }
        if matches!(action, QueueAction::PlayNow) && count != 1 {
            return Err(AppError::InvalidInput("Play now requires one track".into()));
        }
        if let Some(index) = action.start()
            && index >= count
        {
            return Err(AppError::InvalidInput(
                "Playback position is outside the list".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = state.clone();
        let deadline = Instant::now() + PREPARATION_TIMEOUT;
        let admission = state.clone();
        state.playback.jobs.spawn_prepared(
            &state.control,
            move || {
                admission.closing.check()?;
                cancel.check()?;
                if Instant::now() >= deadline {
                    return Err(AppError::Timeout("Queue preparation timed out".into()));
                }
                let entries = prepare_entries(&admission)?;
                cancel.check()?;
                if Instant::now() >= deadline {
                    return Err(AppError::Timeout("Queue preparation timed out".into()));
                }
                let intent = action
                    .start()
                    .is_some()
                    .then(|| admission.playback.advance_intent());
                let ncm = if needs_ncm {
                    Some(QueueSession::capture(
                        &admission, account, None, intent, deadline,
                    )?)
                } else {
                    None
                };
                let prepared = Preparation {
                    state: admission,
                    cancel,
                    deadline,
                    intent,
                    ncm,
                };
                prepared.check_current()?;
                Ok((prepared, entries))
            },
            move |receive| async move {
                let (prepared, mut entries) =
                    wait_for_admission(&owned, deadline, async { receive?.result().await }).await?;
                if let Some(index) = action.start()
                    && let QueueEntryInput::OnlinePending(online) = &entries[index]
                {
                    let online = online.clone();
                    let path = prepared.resolve(&online).await?;
                    entries[index] = QueueEntryInput::resolved_online(path, online);
                }
                owned
                    .control
                    .submit_wait(move || {
                        prepared.check_current()?;
                        commit_entries(&prepared.state, entries, action)
                    })
                    .await?
                    .result()
                    .await
            },
        )
    }

    /// The caller's playback supervisor owns admission and lifetime.
    pub(in crate::application) async fn prepare_queue_entry(
        &self,
        entry: QueueEntryRecord,
        intent: PlaybackIntentToken,
    ) -> Result<QueueEntryRecord, AppError> {
        let online = entry
            .source
            .online()
            .ok_or_else(|| AppError::InvalidInput("队列行缺少在线曲目标识".into()))?;
        let track = OnlineQueueTrack {
            track_id: online.track_id,
            user_id: online.user_id,
            provider_metadata: online.metadata.clone(),
            display: online.display.clone(),
            title: entry.title.clone().unwrap_or_default(),
            artist: entry.artist.clone().unwrap_or_default(),
            album: entry.album.clone().unwrap_or_default(),
            duration_secs: entry.duration_secs.unwrap_or_default(),
            artwork_url: entry.external_artwork_url.clone(),
        };
        let state = self.0.state()?;
        let deadline = Instant::now() + PREPARATION_TIMEOUT;
        let needs_ncm = track.track_id.ncm().is_some();
        let owner = track.user_id;
        let admission = state.clone();
        let ticket = state.control.submit(move || {
            admission.closing.check()?;
            if Instant::now() >= deadline {
                return Err(AppError::Timeout("Queue preparation timed out".into()));
            }
            let ncm = if needs_ncm {
                Some(QueueSession::capture(
                    &admission,
                    None,
                    owner,
                    Some(intent),
                    deadline,
                )?)
            } else {
                None
            };
            let prepared = Preparation {
                state: admission,
                cancel: Cancellation::default(),
                deadline,
                intent: Some(intent),
                ncm,
            };
            prepared.check_current()?;
            Ok(prepared)
        })?;
        let prepared = wait_for_admission(&state, deadline, ticket.result()).await?;
        let stream_url = prepared.resolve(&track).await?;
        state
            .control
            .submit_wait(move || {
                prepared.check_current()?;
                let state = &prepared.state;
                if !state
                    .app_db
                    .refresh_queue_entry_source(
                        "active",
                        entry.entry_id,
                        entry.source.path(),
                        &stream_url,
                    )
                    .map_err(AppError::from)?
                {
                    return Err(AppError::Conflict("The queue has changed".into()));
                }
                record_provider_stream_source(state, &stream_url, track.track_id);
                state.changes.publish(&[Domain::Queue]);
                state
                    .app_db
                    .queue_entry_by_id("active", entry.entry_id)?
                    .ok_or_else(|| AppError::NotFound("The queue entry was removed".into()))
            })
            .await?
            .result()
            .await
    }
}

async fn wait_for_admission<T>(
    state: &AppState,
    deadline: Instant,
    admission: impl std::future::Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    tokio::select! {
        biased;
        _ = state.closing.cancelled() => Err(AppError::Cancelled),
        result = tokio::time::timeout_at(deadline.into(), admission) =>
            result.map_err(|_| AppError::Timeout("Queue preparation timed out".into()))?,
    }
}

fn validate_count(count: usize) -> Result<(), AppError> {
    if count == 0 || count > 10_000 {
        return Err(AppError::InvalidInput(
            "The playlist is empty or exceeds 10,000 tracks".into(),
        ));
    }
    Ok(())
}

pub(crate) fn inputs(
    user_id: Option<u64>,
    tracks: Vec<QueueTrack>,
) -> Result<Vec<QueueEntryInput>, AppError> {
    validate_count(tracks.len())?;
    tracks
        .into_iter()
        .map(|track| online_track(user_id, track).map(QueueEntryInput::online_pending))
        .collect()
}

fn online_track(user_id: Option<u64>, track: QueueTrack) -> Result<OnlineQueueTrack, AppError> {
    if !track.metadata.matches_track(track.id) {
        return Err(AppError::InvalidInput(
            "Queue track metadata belongs to another provider".into(),
        ));
    }
    Ok(OnlineQueueTrack {
        track_id: track.id,
        user_id: track.id.ncm().and(user_id),
        provider_metadata: track.metadata,
        display: track.display,
        title: track.title,
        artist: track.artist,
        album: track.album,
        duration_secs: track.duration_secs,
        artwork_url: track.artwork_url,
    })
}

fn record_provider_stream_source(state: &AppState, stream_url: &str, track_id: TrackId) {
    if track_id.ncm().is_some() || !crate::source_policy::looks_like_http_url(stream_url) {
        return;
    }
    if let Err(error) = state
        .app_db
        .record_online_track_source(stream_url, track_id, None)
    {
        log::warn!(
            "Failed to persist online track source for {}: {error}",
            track_id.provider()
        );
    }
}

fn commit_entries(
    state: &Arc<AppState>,
    entries: Vec<QueueEntryInput>,
    action: QueueAction,
) -> Result<(), AppError> {
    for entry in &entries {
        if let QueueEntryInput::Path {
            path,
            online: Some(online),
            ..
        } = entry
        {
            record_provider_stream_source(state, path, online.track_id);
        }
    }
    match action {
        QueueAction::Play(index) => {
            QueueService::replace_entries_and_play_on_control(state, entries, None, index, None)?;
        }
        QueueAction::PlayNow => {
            QueueService::play_entry_now_on_control(
                state,
                entries.into_iter().next().expect("one validated track"),
            )?;
        }
        QueueAction::Append | QueueAction::Next | QueueAction::BatchNext => {
            let base = state.changes.snapshot().queue;
            let result = if matches!(action, QueueAction::Next | QueueAction::BatchNext) {
                state.app_db.insert_or_move_queue_entries_next_with_sources(
                    "active",
                    &entries,
                    matches!(action, QueueAction::Next) && entries.len() == 1,
                )
            } else {
                state.app_db.insert_queue_entries_with_sources(
                    "active",
                    &entries,
                    QueuePlacement::End,
                )
            }
            .map_err(AppError::from)?;
            super::queue_order_changed_for_entries(
                state,
                base,
                &result.entry_ids,
                result.projection_requires_reload,
            );
        }
    }
    Ok(())
}

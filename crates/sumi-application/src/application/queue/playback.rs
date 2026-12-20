//! Queue playback, preloading, and next-track promotion.
use super::{AppError, AppServices, QueueService, QueueSource, QueueStart};
use crate::app_database::{QueueEntryRecord, QueueEntryStatus};
use crate::application::{
    jobs::Ticket,
    playback::{
        PlaybackSnapshot, lifecycle, load, queue_order,
        queue_source::{QueuePreparationId, QueuePreparationLease},
        source_access,
    },
    state::{AppState, PlaybackIntentToken},
};
use crate::player::ShuffleMode;
use std::sync::{Arc, atomic::Ordering};
struct NextPreparation {
    entry: QueueEntryRecord,
    playback_intent: PlaybackIntentToken,
    load_generation: u64,
}

fn validate_start_index(entry_count: usize, start_index: usize) -> Result<(), AppError> {
    if entry_count == 0 {
        return Err(AppError::InvalidInput(
            "queue entries cannot be empty".into(),
        ));
    }
    if start_index >= entry_count {
        return Err(AppError::InvalidInput(
            "queue start index is out of range".into(),
        ));
    }
    Ok(())
}

impl QueueService {
    pub fn play_source_now(
        &self,
        source: QueueSource,
    ) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| {
            let entry = super::resolve_input(state, &source)?;
            Self::play_entry_now_on_control(state, entry)
        })
    }

    pub(super) fn play_entry_now_on_control(
        state: &Arc<AppState>,
        entry: crate::app_database::QueueEntryInput,
    ) -> Result<PlaybackSnapshot, AppError> {
        super::cancel_pending_entry_before_queue_mutation(state, None)?;
        let base = state.changes.snapshot().queue;
        let result = state
            .app_db
            .insert_or_move_queue_entries_next_with_sources(
                "active",
                std::slice::from_ref(&entry),
                true,
            )?;
        // A single matching cursor entry is left in place by the insert/move transaction.
        let id = match result.entry_ids.first() {
            Some(&id) => id,
            None => state
                .app_db
                .get_queue_snapshot()?
                .and_then(|snapshot| snapshot.current_entry_id)
                .ok_or_else(|| AppError::NotFound("Queue cursor entry not found".into()))?,
        };
        let mut source_refreshed = false;
        let queued = (|| {
            let mut queued = state
                .app_db
                .queue_entry_by_id("active", id)?
                .ok_or_else(|| AppError::NotFound("Queue entry not found".into()))?;
            if let Some(path) = entry.media_path().filter(|path| {
                entry.online_track().is_some() && queued.source.path() != Some(*path)
            }) {
                if !state.app_db.refresh_queue_entry_source(
                    "active",
                    id,
                    queued.source.path(),
                    path,
                )? {
                    return Err(AppError::Conflict(
                        "Queue entry changed before playback".into(),
                    ));
                }
                queued.source.resolve_to(path.to_owned());
                source_refreshed = true;
            }
            Ok(queued)
        })();
        super::queue_order_changed_for_entries(
            state,
            base,
            &[id],
            result.projection_requires_reload,
        );
        let queued = queued?;
        let current = result.entry_ids.is_empty()
            && state.player_shared.current_queue_entry_id() == Some(id)
            && state.player_shared.track_identity().file_path.is_some();
        if current && !source_refreshed {
            return super::super::playback::apply_transport(
                state,
                super::super::playback::Transport::Play,
            );
        }
        if current && state.player_shared.current_session_requires_reload() {
            let position =
                crate::application::playback::resume_position_for_recovery(&state.player_shared);
            return load::load_queue_entry_at(
                state,
                queued,
                crate::player::PlayerState::Playing,
                position,
            )
            .map(|(snapshot, _)| snapshot);
        }
        load::load_queue_entry_for_playback(state, queued, true).map(|(snapshot, _)| snapshot)
    }

    pub fn replace_and_play(
        &self,
        sources: Vec<QueueSource>,
        start_index: usize,
    ) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        validate_start_index(sources.len(), start_index)?;
        self.submit(move |state| {
            let entries = super::resolve_inputs(state, &sources)?;
            Self::replace_entries_and_play_on_control(state, entries, None, start_index, None)
        })
    }

    /// Commit prepared entries and start the selected occurrence on the ordered control lane.
    pub(crate) fn replace_entries_and_play_on_control(
        state: &Arc<AppState>,
        entries: Vec<crate::app_database::QueueEntryInput>,
        owner_user_id: Option<u64>,
        start_index: usize,
        shuffle_after_replacement: Option<ShuffleMode>,
    ) -> Result<PlaybackSnapshot, AppError> {
        validate_start_index(entries.len(), start_index)?;

        super::cancel_pending_entry_before_queue_mutation(state, None)?;
        let entry_ids = state
            .app_db
            .replace_online_queue("active", &entries, owner_user_id)
            .map_err(AppError::from)?;
        if let Some(mode) = shuffle_after_replacement {
            state.player.lock().set_shuffle_mode(mode);
        }
        queue_order::queue_order_changed(state);
        let entry_id = entry_ids
            .get(start_index)
            .copied()
            .ok_or_else(|| AppError::Failed("Queue replacement omitted its start entry".into()))?;
        let entry = state
            .app_db
            .queue_entry_by_id("active", entry_id)?
            .ok_or_else(|| AppError::NotFound("Queue start track not found".into()))?;
        load::load_queue_entry_for_playback(state, entry, true).map(|(snapshot, _)| snapshot)
    }

    pub fn play(
        &self,
        entry_id: Option<i64>,
        source_path: Option<String>,
    ) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.start_entry(move |state| {
            let entry = match (entry_id, source_path.as_deref()) {
                (Some(id), path) => state
                    .app_db
                    .queue_entry_by_id("active", id)?
                    .filter(|entry| {
                        path.is_none_or(|path| {
                            entry.source.path().is_some_and(|source_path| {
                                source_access::same_media_identity(source_path, path)
                            })
                        })
                    }),
                (None, Some(path)) => state
                    .app_db
                    .first_queue_entry_for_path("active", path)
                    .map_err(AppError::Database)?,
                (None, None) => state
                    .app_db
                    .peek_next_queue_entry("active", None)
                    .map_err(AppError::Database)?,
            };
            entry.ok_or_else(|| AppError::NotFound("Queue entry not found".into()))
        })
    }

    pub fn previous(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.start_entry(|state| {
            if state.playback.radio.active() {
                return Err(AppError::Conflict(
                    "Personal FM does not support the previous track".into(),
                ));
            }
            let cursor = queue_order::current_queue_cursor_entry_id(state)
                .ok_or_else(|| AppError::NotFound("Previous queue entry not found".into()))?;
            let entry = state
                .app_db
                .peek_previous_queue_entry("active", Some(cursor))
                .map_err(AppError::Database)?
                .ok_or_else(|| AppError::NotFound("Previous queue entry not found".into()))?;
            Ok(entry)
        })
    }

    pub fn next(&self) -> Result<Ticket<QueueStart>, AppError> {
        let state = self.0.state()?;
        if state.playback.radio.active() {
            return self.0.playback().next_fm(false);
        }
        let owned = state.clone();
        let prepare = state.clone();
        state.playback.jobs.spawn_prepared(
            &state.control,
            move || admit_next(&prepare),
            move |prepared| async move { run_next(owned, prepared?.result().await?).await },
        )
    }

    pub fn cancel_preload(&self) -> Result<Ticket<()>, AppError> {
        self.submit(|state| {
            if !state.player.lock().cancel_preload() {
                return Err(AppError::Conflict(
                    "Gapless transition is already claimed".into(),
                ));
            }
            state.playback.advance_intent();
            Ok(())
        })
    }

    async fn requeue_preloading_entry_after_error(
        state: &Arc<AppState>,
        entry_id: i64,
        preload_generation: u64,
    ) {
        let owned = Arc::clone(state);
        let commit = Arc::clone(&owned);
        let result = owned
            .control
            .submit_wait(move || {
                let newer_preload_is_staged = commit.player_shared.pending_queue_entry_id()
                    == Some(entry_id)
                    && commit.player_shared.preload_generation() != preload_generation;
                if newer_preload_is_staged {
                    return Ok(());
                }
                let changed = commit
                    .app_db
                    .requeue_preloading_entry("active", entry_id)
                    .map_err(AppError::Database)?;
                if changed {
                    queue_order::sync_queue_snapshot_from_shared(&commit, &commit.player_shared);
                    queue_order::emit_queue_updated_from_shared(&commit.player_shared);
                }
                Ok(())
            })
            .await;
        if let Ok(ticket) = result
            && let Err(error) = ticket.result().await
        {
            log::warn!(
                "Failed to requeue media-server entry {entry_id} after preload error: {error}"
            );
        }
    }

    pub fn preload(
        &self,
        source: QueueSource,
        entry_id: Option<i64>,
    ) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let prepare = state.clone();
        let owned = state.clone();
        let source_for_selection = source.clone();
        let source_for_resolution = source;
        state.playback.jobs.spawn_prepared(
            &state.control,
            move || {
                let intent = prepare.playback.current_intent();
                let load_generation = prepare
                    .player_shared
                    .loading
                    .load_generation
                    .load(Ordering::Acquire);
                let preload_generation = prepare.player_shared.preload_generation();
                if prepare.playback.radio.active() {
                    return Ok((None, intent, load_generation, preload_generation, None, false));
                }
                let candidate = if let Some(entry_id) = entry_id {
                    prepare.app_db.queue_entry_by_id("active", entry_id)?
                } else {
                    prepare
                        .app_db
                        .peek_next_queue_entry(
                            "active",
                            queue_order::current_queue_cursor_entry_id(&prepare),
                        )
                        .map_err(AppError::Database)?
                };
                let candidate = candidate.filter(|entry| match &entry.source {
                    crate::app_database::QueueEntrySource::MediaServer { .. } => {
                        entry_id == Some(entry.entry_id) && source_for_selection.source_key.is_none()
                    }
                    _ => {
                        entry.source.path().is_some_and(|path| {
                            source_access::same_media_identity(path, &source_for_selection.path)
                        }) && source_for_selection
                            .source_key
                            .as_deref()
                            .is_none_or(|key| entry.source.source_key() == Some(key))
                    }
                });
                let is_media_server = candidate.as_ref().is_some_and(|entry| {
                    matches!(
                        &entry.source,
                        crate::app_database::QueueEntrySource::MediaServer { .. }
                    )
                });
                let preparation = if let Some(entry) = candidate.as_ref()
                    && is_media_server
                {
                    if prepare.player_shared.preload_blocks_new_request()
                        && prepare.player_shared.pending_queue_entry_id() == Some(entry.entry_id)
                    {
                        return Ok((None, intent, load_generation, preload_generation, None, true));
                    }
                    let Some(lease) = QueuePreparationLease::acquire(
                        &prepare,
                        QueuePreparationId {
                            entry_id: entry.entry_id,
                            playback_intent: intent,
                            load_generation,
                            preload_generation: Some(preload_generation),
                        },
                    ) else {
                        return Ok((None, intent, load_generation, preload_generation, None, true));
                    };
                    Some(lease)
                } else {
                    if let Some(entry) = candidate.as_ref() {
                        prepare
                            .app_db
                            .mark_queue_entry_status(
                                "active",
                                entry.entry_id,
                                QueueEntryStatus::Preloading,
                            )
                            .map_err(AppError::Database)?;
                    }
                    None
                };
                Ok((
                    candidate,
                    intent,
                    load_generation,
                    preload_generation,
                    preparation,
                    false,
                ))
            },
            move |receive| async move {
                let (candidate, intent, load_generation, preload_generation, preparation, deduplicated) =
                    receive?.result().await?;
                if deduplicated {
                    return Ok(());
                }
                let marked_preloading = candidate.is_some() && preparation.is_none();
                if owned.playback.radio.active()
                    || !owned.playback.is_intent_current(intent)
                    || owned.player_shared.loading.load_generation.load(Ordering::Acquire)
                        != load_generation
                    || preparation.as_ref().is_some_and(|lease| !lease.is_current())
                {
                    if marked_preloading
                        && let Some(entry) = candidate.as_ref()
                    {
                        Self::requeue_preloading_entry_after_error(
                            &owned,
                            entry.entry_id,
                            preload_generation,
                        )
                        .await;
                    }
                    return Ok(());
                }
                let prepared_result = async {
                    match candidate.as_ref() {
                        Some(entry)
                            if matches!(
                                &entry.source,
                                crate::app_database::QueueEntrySource::MediaServer { .. }
                            ) =>
                        {
                            let owner = Arc::clone(&owned);
                            let queued = entry.clone();
                            let cancel = preparation
                                .as_ref()
                                .map(QueuePreparationLease::cancellation);
                            owned
                                .media_server_jobs
                                .spawn(async move {
                                    if let Some(cancel) = cancel {
                                        tokio::select! {
                                            biased;
                                            _ = cancel.cancelled() => Err(AppError::Cancelled),
                                            resolved = source_access::resolve_queue_media_source_async(
                                                &owner,
                                                &queued,
                                            ) => resolved,
                                        }
                                    } else {
                                        source_access::resolve_queue_media_source_async(
                                            &owner, &queued,
                                        )
                                        .await
                                    }
                                })?
                                .result()
                                .await
                        }
                        Some(_) | None => Ok(None),
                    }
                }
                .await;
                let prepared = match prepared_result {
                    Ok(prepared) => prepared,
                    Err(AppError::Cancelled) if preparation.is_some() => return Ok(()),
                    Err(error) => {
                        if marked_preloading
                            && let Some(entry) = candidate.as_ref()
                        {
                            Self::requeue_preloading_entry_after_error(
                                &owned,
                                entry.entry_id,
                                preload_generation,
                            )
                            .await;
                        }
                        return Err(error);
                    }
                };
                let resolved = match prepared {
                    Some(resolved) => resolved,
                    None => match candidate.as_ref() {
                        Some(entry) => {
                            source_access::resolve_queue_media_source(&owned.app_db, entry)?
                        }
                        None => source_access::resolve_media_source(
                            &owned.app_db,
                            &source_for_resolution.path,
                            source_for_resolution.source_key.as_deref(),
                        )?,
                    },
                };
                let expected_source = candidate.as_ref().map(|entry| entry.source.clone());
                let pending_id = candidate.as_ref().map(|entry| entry.entry_id);
                let commit = Arc::clone(&owned);
                owned
                    .control
                    .submit_wait(move || {
                        if commit.playback.radio.active()
                            || !commit.playback.is_intent_current(intent)
                            || commit
                                .player_shared
                                .loading
                                .load_generation
                                .load(Ordering::Acquire)
                                != load_generation
                            || preparation.as_ref().is_some_and(|lease| !lease.is_current())
                        {
                            if marked_preloading
                                && let Some(id) = pending_id
                                && commit
                                    .app_db
                                    .requeue_preloading_entry("active", id)
                                    .map_err(AppError::Database)?
                            {
                                queue_order::sync_queue_snapshot_from_shared(
                                    &commit,
                                    &commit.player_shared,
                                );
                                queue_order::emit_queue_updated_from_shared(&commit.player_shared);
                            }
                            return Ok(());
                        }
                        if preparation.is_some()
                            && commit.player_shared.preload_blocks_new_request()
                        {
                            return Ok(());
                        }
                        if let Some(id) = pending_id {
                            let current = commit
                                .app_db
                                .queue_entry_by_id("active", id)?
                                .ok_or_else(|| {
                                    AppError::NotFound("Queue preload entry not found".into())
                                })?;
                            if let Some(expected) = expected_source.as_ref()
                                && &current.source != expected
                            {
                                return Ok(());
                            }
                            if preparation.is_some() {
                                if current.status != QueueEntryStatus::Queued {
                                    return Ok(());
                                }
                                source_access::validate_queue_media_server_revision(
                                    &commit.app_db,
                                    &current,
                                )?;
                                commit
                                    .app_db
                                    .mark_queue_entry_status(
                                        "active",
                                        id,
                                        QueueEntryStatus::Preloading,
                                    )
                                    .map_err(AppError::Database)?;
                            } else {
                                if current.status != QueueEntryStatus::Preloading {
                                    return Ok(());
                                }
                                source_access::validate_queue_media_server_revision(
                                    &commit.app_db,
                                    &current,
                                )?;
                            }
                        }
                        let (result, shared, path, position) = {
                            let player = commit.player.lock();
                            let result = player.queue_next_with_source_access(
                                &resolved.path,
                                &resolved.access,
                                pending_id,
                            );
                            let shared = player.shared_state();
                            let path = shared.track_identity().file_path.clone();
                            let position = shared.current_time_secs();
                            (result, shared, path, position)
                        };
                        if let Err(error) = result {
                            if let Some(id) = pending_id
                                && let Err(persist_error) =
                                    commit.app_db.requeue_preloading_entry("active", id)
                            {
                                log::warn!("Failed to restore queue entry {id} after next-track preload failed ({error}): {persist_error}");
                            }
                            return Err(AppError::Failed(error));
                        }
                        let session = *commit.playback.active_session_id.lock();
                        if let Some(session) = session {
                            let payload = serde_json::json!({"queued_path": resolved.path, "source_key": resolved.source_key, "entry_id": pending_id});
                            let history_path = path.as_deref().unwrap_or(&resolved.path);
                            if let Err(error) = lifecycle::append_playback_history_and_emit(
                                &commit, &shared, Some(session), history_path, "queue_next", Some(position), Some(&payload),
                            ) {
                                log::warn!("Failed to append queue_next history for session {session} at '{history_path}': {error}");
                            }
                        }
                        queue_order::sync_queue_snapshot_from_shared(&commit, &shared);
                        queue_order::emit_queue_updated_from_shared(&shared);
                        Ok(())
                    })
                    .await?
                    .result()
                    .await
            },
        )
    }

    fn start_entry(
        &self,
        select: impl FnOnce(&Arc<AppState>) -> Result<QueueEntryRecord, AppError> + Send + 'static,
    ) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        let prepare = state.clone();
        state.playback.jobs.spawn_prepared(
            &state.control,
            move || {
                let entry = select(&prepare)?;
                let shared = &prepare.player_shared;
                let retry = shared.current_queue_entry_id() == Some(entry.entry_id)
                    && shared.current_session_requires_reload();
                let position = if retry {
                    crate::application::playback::resume_position_for_recovery(shared)
                } else {
                    0.0
                };
                let refresh_online =
                    entry.source.is_pending() || (retry && entry.source.online().is_some());
                let intent = prepare.playback.advance_intent();
                let load_generation = prepare
                    .player_shared
                    .loading
                    .load_generation
                    .load(Ordering::Acquire);
                Ok((entry, refresh_online, intent, load_generation, position))
            },
            move |receive| async move {
                let (entry, refresh_online, intent, load_generation, position) =
                    receive?.result().await?;
                let entry = if refresh_online {
                    QueueService::new(AppServices::from_state(&owned))
                        .prepare_queue_entry(entry, intent)
                        .await?
                } else {
                    entry
                };
                let commit = owned.clone();
                let prepared_source = if matches!(
                    &entry.source,
                    crate::app_database::QueueEntrySource::MediaServer { .. }
                ) {
                    let owner = Arc::clone(&owned);
                    let queued = entry.clone();
                    owned
                        .media_server_jobs
                        .spawn(async move {
                            source_access::resolve_queue_media_source_async(&owner, &queued).await
                        })?
                        .result()
                        .await?
                } else {
                    None
                };

                owned
                    .control
                    .submit_wait(move || {
                        if !commit.playback.is_intent_current(intent)
                            || commit
                                .player_shared
                                .loading
                                .load_generation
                                .load(Ordering::Acquire)
                                != load_generation
                        {
                            return Err(AppError::Conflict(
                                "Playback changed while preparing queue entry".into(),
                            ));
                        }
                        load::load_queue_entry_at_pre_resolved(
                            &commit,
                            entry,
                            crate::player::PlayerState::Playing,
                            position,
                            prepared_source,
                        )
                        .map(|(snapshot, _)| snapshot)
                    })
                    .await?
                    .result()
                    .await
            },
        )
    }
}
fn admit_next(state: &Arc<AppState>) -> Result<NextPreparation, AppError> {
    if state.playback.radio.active() {
        return Err(AppError::Conflict(
            "Playback mode changed. Try again".into(),
        ));
    }
    let cursor = queue_order::current_queue_cursor_entry_id(state)
        .ok_or_else(|| AppError::NotFound("Next queue entry not found".into()))?;
    let entry = state
        .app_db
        .peek_next_queue_entry("active", Some(cursor))?
        .ok_or_else(|| AppError::NotFound("Next queue entry not found".into()))?;
    let shared = &state.player_shared;
    shared.release_armed_manual_promote();
    let intent = state.playback.advance_intent();
    Ok(NextPreparation {
        entry,
        playback_intent: intent,
        load_generation: shared.loading.load_generation.load(Ordering::Acquire),
    })
}

async fn run_next(owned: Arc<AppState>, prepared: NextPreparation) -> Result<QueueStart, AppError> {
    let NextPreparation {
        entry,
        playback_intent: intent,
        load_generation: generation,
    } = prepared;
    let entry = prepare_next_entry(&owned, entry, intent).await?;
    let promote_outcome = request_next_promotion(&owned, &entry, intent, generation).await?;
    let prepared_source = if matches!(
        &entry.source,
        crate::app_database::QueueEntrySource::MediaServer { .. }
    ) && matches!(
        promote_outcome,
        load::ManualPromoteOutcome::Unavailable
            | load::ManualPromoteOutcome::TimedOut
            | load::ManualPromoteOutcome::Abandoned
    ) {
        if !owned.playback.is_intent_current(intent)
            || owned
                .player_shared
                .loading
                .load_generation
                .load(Ordering::Acquire)
                != generation
        {
            return Err(AppError::Conflict(
                "Playback changed while preparing next media-server source".into(),
            ));
        }
        let owner = Arc::clone(&owned);
        let queued = entry.clone();
        owned
            .media_server_jobs
            .spawn(async move {
                source_access::resolve_queue_media_source_async(&owner, &queued).await
            })?
            .result()
            .await?
    } else {
        None
    };
    commit_next_entry(
        &owned,
        entry,
        intent,
        generation,
        promote_outcome,
        prepared_source,
    )
    .await
}

async fn prepare_next_entry(
    owned: &Arc<AppState>,
    entry: QueueEntryRecord,
    intent: PlaybackIntentToken,
) -> Result<QueueEntryRecord, AppError> {
    let entry = if entry.source.is_pending() {
        QueueService::new(AppServices::from_state(owned))
            .prepare_queue_entry(entry, intent)
            .await?
    } else {
        entry
    };

    // Never hold the control lane while the decoder prepares a pending buffer.
    let expected_path = source_access::queue_identity_path(&entry)?;
    let _ready = tokio::select! {
        biased;
        _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
        ready = load::wait_for_pending_promotion_ready(
            &owned.player_shared,
            expected_path.as_str(),
            entry.entry_id,
        ) => ready,
    };
    Ok(entry)
}

async fn request_next_promotion(
    owned: &Arc<AppState>,
    entry: &QueueEntryRecord,
    intent: PlaybackIntentToken,
    generation: u64,
) -> Result<load::ManualPromoteOutcome, AppError> {
    let prepare = owned.clone();
    let entry_id = entry.entry_id;
    let path = source_access::queue_identity_path(entry)?;
    let request = owned
        .control
        .submit_wait(move || {
            load::request_manual_promote_for_playback(&prepare, entry_id, &path, intent, generation)
        })
        .await?
        .result()
        .await?;

    match request {
        Some(request) => tokio::select! {
            biased;
            _ = owned.closing.cancelled() => {
                owned.player_shared.disarm_manual_promote();
                Err(AppError::Cancelled)
            }
            outcome = load::wait_for_manual_promote(
                owned,
                &owned.player_shared,
                intent,
                request,
            ) => outcome,
        },
        None => Ok(load::ManualPromoteOutcome::Unavailable),
    }
}

async fn commit_next_entry(
    owned: &Arc<AppState>,
    entry: QueueEntryRecord,
    intent: PlaybackIntentToken,
    generation: u64,
    promote_outcome: load::ManualPromoteOutcome,
    prepared_source: Option<source_access::ResolvedMediaSource>,
) -> Result<QueueStart, AppError> {
    let commit = owned.clone();
    owned
        .control
        .submit_wait(move || {
            let result = load::commit_manual_next_for_playback(
                &commit,
                entry,
                intent,
                generation,
                promote_outcome,
                prepared_source,
            )?;
            Ok(match result {
                load::ManualNextCommit::Preloaded(snapshot) => QueueStart {
                    snapshot,
                    from_preload: true,
                },
                load::ManualNextCommit::ColdLoaded(snapshot) => QueueStart {
                    snapshot,
                    from_preload: false,
                },
            })
        })
        .await?
        .result()
        .await
}

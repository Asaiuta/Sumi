//! Queue playback, preloading, and next-track promotion.
use super::{AppError, AppServices, QueueService, QueueSource, QueueStart};
use crate::app_database::{QueueEntryRecord, QueueEntryStatus};
use crate::application::{
    jobs::Ticket,
    playback::{lifecycle, load, queue_order, source_access, PlaybackSnapshot},
    state::AppState,
};
use crate::player::ShuffleMode;
use std::sync::{atomic::Ordering, Arc};
struct NextPreparation {
    entry: QueueEntryRecord,
    playback_intent: u64,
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
        if result.entry_ids.is_empty()
            && state.player_shared.current_queue_entry_id() == Some(id)
            && state.player_shared.track_identity().file_path.is_some()
        {
            return super::super::playback::apply_transport(
                state,
                super::super::playback::Transport::Play,
            );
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
            state.playback.intent.fetch_add(1, Ordering::AcqRel);
            Ok(())
        })
    }

    pub fn preload(
        &self,
        source: QueueSource,
        entry_id: Option<i64>,
    ) -> Result<Ticket<()>, AppError> {
        self.submit(move |state| {
            if state.playback.radio.active() { return Ok(()); }
            let candidate = if let Some(entry_id) = entry_id {
                state.app_db.queue_entry_by_id("active", entry_id)?
            } else {
                state.app_db.peek_next_queue_entry("active", queue_order::current_queue_cursor_entry_id(state)).map_err(AppError::Database)?
            };
            let candidate = candidate.filter(|entry| entry.source.path().is_some_and(|path| source_access::same_media_identity(path, &source.path))
                && source.source_key.as_deref().is_none_or(|key| entry.source.source_key() == Some(key)));
            let resolved = match candidate.as_ref() {
                Some(entry) => source_access::resolve_queue_media_source(&state.app_db, entry),
                None => source_access::resolve_media_source(&state.app_db, &source.path, source.source_key.as_deref()),
            }?;
            let pending_id = candidate.as_ref().map(|entry| entry.entry_id);
            if let Some(id) = pending_id { state.app_db.mark_queue_entry_status("active", id, QueueEntryStatus::Preloading).map_err(AppError::Database)?; }
            let (result, shared, path, position) = {
                let player = state.player.lock();
                let result = player.queue_next_with_source_access(&resolved.path, &resolved.access, pending_id);
                let shared = player.shared_state();
                let path = shared.track_identity().file_path.clone();
                let position = shared.current_time_secs();
                (result, shared, path, position)
            };
            if let Err(error) = result {
                if let Some(id) = pending_id {
                    if let Err(persist_error) =
                        state.app_db.mark_queue_entry_status("active", id, QueueEntryStatus::Queued)
                    {
                        log::warn!(
                            "Failed to restore queue entry {id} after next-track preload failed ({error}): {persist_error}"
                        );
                    }
                }
                return Err(AppError::Failed(error));
            }
            let session = *state.playback.active_session_id.lock();
            if let Some(session) = session {
                let payload = serde_json::json!({"queued_path": resolved.path, "source_key": resolved.source_key, "entry_id": pending_id});
                let history_path = path.as_deref().unwrap_or(&resolved.path);
                if let Err(error) = lifecycle::append_playback_history_and_emit(
                    state,
                    &shared,
                    Some(session),
                    history_path,
                    "queue_next",
                    Some(position),
                    Some(&payload),
                ) {
                    log::warn!(
                        "Failed to append queue_next history for session {session} at '{history_path}': {error}"
                    );
                }
            }
            queue_order::sync_queue_snapshot_from_shared(state, &shared);
            queue_order::emit_queue_updated_from_shared(&shared);
            Ok(())
        })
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
                let intent = prepare.playback.intent.fetch_add(1, Ordering::AcqRel) + 1;
                Ok((entry, intent))
            },
            move |receive| async move {
                let (entry, intent) = receive?.result().await?;
                let entry = if entry.source.is_pending() {
                    QueueService::new(AppServices::from_state(&owned))
                        .prepare_queue_entry(entry, intent)
                        .await?
                } else {
                    entry
                };
                let commit = owned.clone();
                owned
                    .control
                    .submit_wait(move || {
                        if commit.playback.intent.load(Ordering::Acquire) != intent {
                            return Err(AppError::Conflict(
                                "Playback changed while preparing queue entry".into(),
                            ));
                        }
                        load::load_queue_entry_for_playback(&commit, entry, true)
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
    load::release_armed_manual_promote(shared);
    let intent = state.playback.intent.fetch_add(1, Ordering::AcqRel) + 1;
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
    commit_next_entry(&owned, entry, intent, generation, promote_outcome).await
}

async fn prepare_next_entry(
    owned: &Arc<AppState>,
    entry: QueueEntryRecord,
    intent: u64,
) -> Result<QueueEntryRecord, AppError> {
    let entry = if entry.source.is_pending() {
        QueueService::new(AppServices::from_state(owned))
            .prepare_queue_entry(entry, intent)
            .await?
    } else {
        entry
    };

    // Never hold the control lane while the decoder prepares a pending buffer.
    let _ready = tokio::select! {
        biased;
        _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
        ready = load::wait_for_pending_promotion_ready(
            &owned.player_shared,
            entry.source.require_path().map_err(AppError::Failed)?,
            entry.entry_id,
        ) => ready,
    };
    Ok(entry)
}

async fn request_next_promotion(
    owned: &Arc<AppState>,
    entry: &QueueEntryRecord,
    intent: u64,
    generation: u64,
) -> Result<load::ManualPromoteOutcome, AppError> {
    let prepare = owned.clone();
    let entry_id = entry.entry_id;
    let path = entry
        .source
        .require_path()
        .map_err(AppError::Failed)?
        .to_owned();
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
    intent: u64,
    generation: u64,
    promote_outcome: load::ManualPromoteOutcome,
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

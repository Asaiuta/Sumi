use super::emit_playback_event_from_shared;
use super::ncm_scrobble::{begin_ncm_scrobble_session, finish_ncm_scrobble_session};
use super::source_access::{
    resolve_cue_media_source, resolve_media_source, resolve_public_media_source,
    resolve_queue_media_source, ResolvedMediaSource,
};
use crate::app_database::PlaybackRuntimeSnapshot;
use crate::app_database::{
    media_id_for_path, LibraryCleanupReport, QueueEntryInput, QueueEntryRecord,
};
use crate::application::playback::PlaybackSnapshot;
use crate::application::state::AppState;
use crate::application::state_view::{
    build_runtime_snapshot, enrich_player_state, get_player_state,
};
use crate::player::{
    pending_promotion_readiness, PendingPromotionReadiness, PlayerState, RepeatMode, SharedState,
};
use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// Upper bound on waiting for a preload before falling back to a cold load.
///
/// This is a *cost* bound, not a preference. A cold streaming load measures
/// 456-925 ms end to end on the reference host, so waiting past that can only
/// make the user wait longer than giving up would have. The previous 4 s value
/// exceeded the entire cold-load budget several times over, which is why a
/// manual next during the last five seconds of a track sat for ~4020 ms and
/// then still paid ~800 ms to load.
const MANUAL_NEXT_PRELOAD_WAIT: Duration = Duration::from_millis(900);

/// The v2 promote handshake is one callback period plus scheduling. It is far
/// shorter than a cold load, so it gets its own tight bound: the callback only
/// needs a few blocks to observe the request and perform the swap.
const MANUAL_NEXT_PROMOTE_WAIT: Duration = Duration::from_millis(250);

pub(crate) fn sync_queue_snapshot_from_shared(
    data: &Arc<AppState>,
    shared_state: &Arc<SharedState>,
) {
    if data.online.radio.active() {
        return;
    }
    let current_track_path = shared_state.current_track_path.read().clone();
    let pending_track_path = shared_state.pending_file_path.read().clone();
    let needs_preload = shared_state.needs_preload.load(Ordering::Acquire);
    let pending_ready =
        crate::player::current_preload_readiness(shared_state) == PendingPromotionReadiness::Ready;

    if let Err(e) = data.app_db.upsert_queue_snapshot(
        shared_state.current_queue_entry_id(),
        current_track_path.as_deref(),
        pending_track_path.as_deref(),
        needs_preload,
        pending_ready,
    ) {
        log::warn!("Failed to persist queue snapshot: {}", e);
    }
}

pub(crate) fn reconcile_runtime_after_library_cleanup(
    data: &Arc<AppState>,
    cleanup: &LibraryCleanupReport,
) {
    let path_was_removed = |candidate: &str| {
        cleanup
            .removed_runtime_paths
            .iter()
            .any(|removed| same_media_identity(candidate, removed))
    };

    let shared_state = {
        let mut player = data.player.lock();
        let shared = player.shared_state();
        let current_path = shared.current_track_path.read().clone();
        let file_path = shared.file_path.read().clone();
        let pending_path = shared.pending_file_path.read().clone();
        let current_was_removed = current_path
            .as_deref()
            .or(file_path.as_deref())
            .is_some_and(path_was_removed);
        let pending_was_removed = pending_path.as_deref().is_some_and(path_was_removed);

        if pending_was_removed {
            player.cancel_preload();
        }
        if current_was_removed {
            let stopped_loading = shared.is_loading.load(Ordering::Acquire);
            if stopped_loading {
                player.stop();
            }
            {
                let mut current = shared.current_track_path.write();
                if current.as_deref().is_some_and(path_was_removed) {
                    *current = None;
                }
            }
            if stopped_loading {
                let mut file = shared.file_path.write();
                if file.as_deref().is_some_and(path_was_removed) {
                    *file = None;
                }
            }
        }
        shared
    };

    if !cleanup.removed_session_ids.is_empty() {
        let mut active_session_id = data.playback.active_session_id.lock();
        if active_session_id.is_some_and(|session_id| {
            cleanup
                .removed_session_ids
                .binary_search(&session_id)
                .is_ok()
        }) {
            active_session_id.take();
        }
        drop(active_session_id);

        data.playback
            .ncm_scrobble
            .lock()
            .sessions
            .retain(|session_id, _| {
                cleanup
                    .removed_session_ids
                    .binary_search(session_id)
                    .is_err()
            });
    }

    sync_queue_snapshot_from_shared(data, &shared_state);
    shared_state.event_flags.fetch_or(
        crate::player::EVENT_QUEUE_UPDATED | crate::player::EVENT_PLAYBACK_HISTORY_UPDATED,
        Ordering::Release,
    );
    // Deleting media cascades into local_track_likes. Notify every consumer,
    // including clients that did not initiate the cleanup.
    if cleanup.removed_media_count > 0 {
        crate::application::events::publish(
            data,
            crate::application::messages::Event::LikesUpdated,
        );
    }
}

/// The one invalidation point for queue mutations that can change which entry
/// follows the cursor: append, remove, clear, replace, shuffle, and insert/move.
/// A preload staged for an entry that is no longer the successor is cancelled
/// and its row returned to `queued`. Inside the end-of-track window the
/// callback raises `needs_preload` again on its next block, so the supervisor
/// stages the new successor.
pub(crate) fn queue_order_changed(data: &Arc<AppState>) {
    match data.app_db.heartbeat_user() {
        Ok(user) => {
            data.playback
                .heartbeat_user
                .store(user.unwrap_or(0), Ordering::Release);
        }
        Err(error) => log::error!("Cannot read queue mode: {error}"),
    }
    data.changes
        .publish(&[crate::application::changes::Domain::Transport]);
    let _ = queue_order_changed_with_projection(data, None);
}

pub(crate) fn queue_order_changed_with_projection(
    data: &Arc<AppState>,
    projection: Option<(u64, Vec<QueueEntryRecord>)>,
) -> Option<Vec<QueueEntryRecord>> {
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    let shared = data.player.lock().shared_state();
    let mut projection_valid = projection.is_some();
    let mut affected_entry_ids = Vec::new();
    if let Some(current) = shared.current_queue_entry_id() {
        match data.app_db.queue_entry_exists("active", current) {
            Ok(true) => {}
            Ok(false) => shared.set_current_queue_entry_id(None),
            Err(error) => log::warn!("Failed to validate the queue cursor: {error}"),
        }
    }
    let successor = data
        .app_db
        .peek_next_queue_entry("active", shared.current_queue_entry_id())
        .unwrap_or_else(|error| {
            log::warn!("Failed to inspect the queue successor: {error}");
            projection_valid = false;
            None
        });
    if let Some(staged) = shared.pending_queue_entry_id() {
        // An unreadable queue cannot vouch for the staged entry: cancel it.
        if successor.as_ref().map(|entry| entry.entry_id) != Some(staged) {
            data.player.lock().cancel_preload();
            if let Err(error) = data
                .app_db
                .mark_queue_entry_status("active", staged, "queued")
            {
                log::warn!("Failed to requeue cancelled preload entry {staged}: {error}");
                projection_valid = false;
            } else {
                affected_entry_ids.push(staged);
            }
            sync_queue_snapshot_from_shared(data, &shared);
        }
    }
    let successor_id = successor.as_ref().map(|entry| entry.entry_id);
    if let Some(failed_entry) = shared.clear_preload_failure_if_next_changed(successor_id) {
        match data.app_db.requeue_preloading_entry("active", failed_entry) {
            Ok(true) => {
                sync_queue_snapshot_from_shared(data, &shared);
                affected_entry_ids.push(failed_entry);
            }
            Ok(false) => {}
            Err(error) => {
                log::warn!("Failed to requeue displaced preload entry {failed_entry}: {error}");
                projection_valid = false;
            }
        }
    }
    sync_queue_snapshot_from_shared(data, &shared);
    let mut queue_notified = false;
    let projected_entries = projection.and_then(|(base_revision, mut entries)| {
        if !projection_valid {
            return None;
        }
        for entry_id in affected_entry_ids {
            match data.app_db.queue_entry_by_id("active", entry_id) {
                Ok(Some(entry)) => {
                    entries.retain(|existing| existing.entry_id != entry_id);
                    entries.push(entry);
                }
                Ok(None) => return None,
                Err(error) => {
                    log::warn!("Failed to read changed queue entry {entry_id}: {error}");
                    return None;
                }
            }
        }
        queue_notified = true;
        data.changes
            .publish_queue_delta(base_revision, entries.clone())
            .then_some(entries)
    });
    if !queue_notified {
        data.changes
            .publish(&[crate::application::changes::Domain::Queue]);
    }
    let _ = data
        .playback
        .events
        .send(crate::application::messages::Event::QueueUpdated);
    projected_entries
}

pub(crate) async fn handle_preload_failures(data: &Arc<AppState>, shared: &Arc<SharedState>) {
    let Some(failure) = shared.take_preload_failure_entry() else {
        return;
    };

    let retry_shared = Arc::clone(shared);
    let owned = Arc::clone(data);
    let retry = Some(failure);
    let work = data
        .control
        .submit_wait(move || {
            let (entry_id, preload_generation) = failure;
            let newer_preload_is_staged = retry_shared.pending_queue_entry_id() == Some(entry_id)
                && retry_shared.preload_generation.load(Ordering::Acquire) != preload_generation;
            if newer_preload_is_staged {
                return Ok(None);
            }
            let changed = match owned.app_db.requeue_preloading_entry("active", entry_id) {
                Ok(updated) => updated,
                Err(error) => {
                    log::warn!("Failed to requeue failed preload entry {entry_id}: {error}");
                    return Ok(Some(failure));
                }
            };
            if changed {
                sync_queue_snapshot_from_shared(&owned, &retry_shared);
                emit_queue_updated_from_shared(&retry_shared);
                owned
                    .changes
                    .publish(&[crate::application::changes::Domain::Queue]);
            }
            Ok(None)
        })
        .await;

    match work {
        Ok(ticket) => match ticket.result().await {
            Ok(retry) => shared.restore_preload_failure_entry(retry),
            Err(crate::application::AppError::Closing) => {}
            Err(error) => {
                log::warn!("Failed to process gapless preload failures: {error}");
                shared.restore_preload_failure_entry(retry);
            }
        },
        Err(crate::application::AppError::Closing) => {}
        Err(error) => {
            log::warn!("Failed to schedule gapless preload failure handling: {error}");
            shared.restore_preload_failure_entry(retry);
        }
    }
}

pub(crate) fn preload_was_cancelled(shared: &SharedState, entry: i64) -> bool {
    shared.pending_queue_entry_id() != Some(entry)
        && shared.current_queue_entry_id() != Some(entry)
        && !shared.preload_swap_claimed()
}

pub(crate) fn requeue_cancelled_preload(
    data: &Arc<AppState>,
    entry: i64,
) -> Result<(), super::AppError> {
    data.app_db
        .mark_queue_entry_status("active", entry, "queued")
        .map_err(super::AppError::Failed)?;
    let shared = data.player.lock().shared_state();
    sync_queue_snapshot_from_shared(data, &shared);
    emit_queue_updated_from_shared(&shared);
    data.changes
        .publish(&[crate::application::changes::Domain::Queue]);
    Ok(())
}

pub(crate) fn emit_queue_updated_from_shared(shared: &Arc<SharedState>) {
    shared
        .event_flags
        .fetch_or(crate::player::EVENT_QUEUE_UPDATED, Ordering::Release);
}

fn emit_playback_history_updated_from_shared(shared: &Arc<SharedState>) {
    shared.event_flags.fetch_or(
        crate::player::EVENT_PLAYBACK_HISTORY_UPDATED,
        Ordering::Release,
    );
}

pub(crate) fn append_playback_history_and_emit(
    data: &Arc<AppState>,
    shared: &Arc<SharedState>,
    session_id: Option<i64>,
    source_path: &str,
    event_type: &str,
    position_secs: Option<f64>,
    payload: Option<&serde_json::Value>,
) -> Result<(), String> {
    data.app_db.append_playback_history(
        session_id,
        source_path,
        event_type,
        position_secs,
        payload,
    )?;
    emit_playback_history_updated_from_shared(shared);
    Ok(())
}

pub(crate) fn playback_runtime_snapshot_from_state(
    state: &PlaybackSnapshot,
) -> PlaybackRuntimeSnapshot {
    PlaybackRuntimeSnapshot {
        position_secs: Some(state.current_time),
        duration_secs: Some(state.duration),
        volume: Some(state.volume),
        device_id: state.device_id,
        exclusive_mode: state.exclusive_mode,
    }
}

fn mark_queue_entry_as_played_from_shared(
    data: &Arc<AppState>,
    shared_state: &Arc<SharedState>,
    entry_id: Option<i64>,
    current_path: &str,
) {
    let Some(entry_id) = entry_id else {
        return;
    };
    if let Err(e) = data
        .app_db
        .mark_queue_entry_status("active", entry_id, "played")
    {
        log::warn!(
            "Failed to mark queue entry {} as played for '{}': {}",
            entry_id,
            current_path,
            e
        );
    } else {
        emit_queue_updated_from_shared(shared_state);
    }
}

pub(crate) fn load_queue_entry_for_playback(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    autoplay: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    crate::application::ncm::radio::exit(data);
    data.playback.queue_source_refresh_attempt.lock().take();
    load_queue_entry(data, entry, autoplay)
}

pub(crate) fn load_queue_entry_for_playback_with_state(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: PlayerState,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    crate::application::ncm::radio::exit(data);
    data.playback.queue_source_refresh_attempt.lock().take();
    load_queue_entry_with_state(data, entry, playback_state)
}

fn load_queue_entry(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    autoplay: bool,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    load_queue_entry_with_state(
        data,
        entry,
        if autoplay {
            PlayerState::Playing
        } else {
            PlayerState::Stopped
        },
    )
}

fn load_queue_entry_with_state(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: PlayerState,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    let autoplay = playback_state == PlayerState::Playing;
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    if entry.source_path.is_empty() && entry.track_id.is_some() {
        schedule_online_entry(data, entry, Some(playback_state))?;
        let (snapshot, shared) = {
            let player = data.player.lock();
            (get_player_state(&player), player.shared_state())
        };
        return Ok((enrich_player_state(data, snapshot), shared));
    }
    let resolved = resolve_queue_media_source(&data.app_db, &entry)?;
    data.playback
        .queue_load_autoplay
        .store(autoplay, Ordering::Release);

    let (state_response, shared_state) = {
        let mut player = data.player.lock();
        player.load_with_source_identity_and_range(
            &resolved.path,
            &resolved.identity_path,
            &resolved.access,
            resolved.cue_range_ticks,
            autoplay,
        )?;
        if !autoplay && playback_state == PlayerState::Paused {
            player.pause()?;
        }
        (get_player_state(&player), player.shared_state())
    };
    finish_queue_entry_playback_start(data, &entry, autoplay, state_response, shared_state)
}

pub(crate) fn refresh_failed_queue_source(data: &Arc<AppState>, shared: &Arc<SharedState>) {
    let resolver =
        crate::application::ncm::NcmService::new(crate::application::AppServices::from_state(data));
    refresh_failed_queue_source_with(data, shared, move |request| async move {
        resolver.resolve_track(request)?.result().await
    });
}

fn refresh_failed_queue_source_with<F, Fut>(
    data: &Arc<AppState>,
    shared: &Arc<SharedState>,
    resolve: F,
) where
    F: FnOnce(crate::application::ncm::types::ResolveNcmTrackRequest) -> Fut + Send + 'static,
    Fut: Future<Output = Result<crate::application::ncm::types::ResolvedNcmTrack, super::AppError>>
        + Send
        + 'static,
{
    use crate::application::ncm::types::ResolveNcmTrackRequest;

    let Some(entry_id) = shared.current_queue_entry_id() else {
        return;
    };
    let Some(source_path) = shared.current_track_path.read().clone() else {
        return;
    };
    let generation = shared.load_generation.load(Ordering::Acquire);
    let intent = data.playback.intent.load(Ordering::Acquire);
    let Ok(Some(entry)) = data.app_db.queue_entry_by_id("active", entry_id) else {
        return;
    };
    if entry.source_path != source_path || entry.source_identity != "public" {
        return;
    }
    let Ok(Some(track_source)) = data.app_db.online_track_source_for_path(&source_path) else {
        return;
    };
    let Some(song_id) = track_source.track_id.ncm() else {
        return;
    };
    let attempt = (entry_id, generation);
    {
        let mut attempted = data.playback.queue_source_refresh_attempt.lock();
        if *attempted == Some(attempt) {
            return;
        }
        *attempted = Some(attempt);
    }

    let request = ResolveNcmTrackRequest {
        song_id: track_source.track_id,
        failed_source: Some(source_path.clone()),
        level: None,
        source_page_url: track_source
            .source_page_url
            .unwrap_or_else(|| format!("https://music.163.com/song?id={song_id}")),
        title: entry.title.clone(),
        artist: entry.artist.clone(),
        album: entry.album.clone(),
        duration_secs: entry.duration_secs,
        artwork_url: entry.external_artwork_url.clone(),
    };
    let owned = Arc::clone(data);
    let retry_shared = Arc::clone(shared);
    let autoplay = data.playback.queue_load_autoplay.load(Ordering::Acquire);
    let job = data.playback.jobs.spawn_drain(async move {
        let resolved = match resolve(request).await {
            Ok(track) => track,
            Err(error) => {
                clear_queue_source_refresh_attempt(&owned, attempt);
                log::warn!("Queue source refresh failed for entry {entry_id}: {error}");
                return Ok(());
            }
        };
        let fresh_path = resolved.stream_url;
        let mut refreshed = entry;
        refreshed.source_path = fresh_path.clone();
        refreshed.media_id = Some(crate::app_database::media_id_for_path(&fresh_path));
        refreshed.title = resolved.title.or(refreshed.title);
        refreshed.artist = resolved.artist.or(refreshed.artist);
        refreshed.album = resolved.album.or(refreshed.album);
        refreshed.duration_secs = resolved.duration_secs.or(refreshed.duration_secs);
        refreshed.external_artwork_url = resolved.cover_url.or(refreshed.external_artwork_url);
        let commit = Arc::clone(&owned);
        let outcome = owned
            .control
            .submit_wait(move || {
                if !queue_source_refresh_is_current(
                    &commit,
                    &retry_shared,
                    entry_id,
                    &source_path,
                    intent,
                    generation,
                    attempt,
                ) {
                    return Err(super::AppError::Conflict(
                        "Queue source changed while refreshing an expired URL".into(),
                    ));
                }
                if !commit
                    .app_db
                    .refresh_queue_entry_source("active", entry_id, &source_path, &fresh_path)
                    .map_err(super::AppError::Failed)?
                {
                    return Err(super::AppError::Conflict(
                        "Queue entry changed while refreshing an expired URL".into(),
                    ));
                }
                emit_queue_updated_from_shared(&retry_shared);
                commit
                    .changes
                    .publish(&[crate::application::changes::Domain::Queue]);
                let retry_generation = generation + 1;
                *commit.playback.queue_source_refresh_attempt.lock() =
                    Some((entry_id, retry_generation));
                if let Err(error) = load_queue_entry(&commit, refreshed, autoplay) {
                    clear_queue_source_refresh_attempt(&commit, (entry_id, retry_generation));
                    return Err(super::AppError::Failed(error));
                }
                Ok(())
            })
            .await;
        let result = match outcome {
            Ok(commit) => commit.result().await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            clear_queue_source_refresh_attempt(&owned, attempt);
            log::warn!("Queue source refresh commit failed for entry {entry_id}: {error}");
        }
        Ok(())
    });
    if let Err(error) = job {
        clear_queue_source_refresh_attempt(data, attempt);
        log::warn!("Failed to start queue source refresh for entry {entry_id}: {error}");
    }
}

fn clear_queue_source_refresh_attempt(data: &AppState, attempt: (i64, u64)) {
    let mut attempted = data.playback.queue_source_refresh_attempt.lock();
    if *attempted == Some(attempt) {
        *attempted = None;
    }
}

fn queue_source_refresh_is_current(
    data: &AppState,
    shared: &SharedState,
    entry_id: i64,
    source_path: &str,
    intent: u64,
    generation: u64,
    attempt: (i64, u64),
) -> bool {
    data.playback.intent.load(Ordering::Acquire) == intent
        && shared.load_generation.load(Ordering::Acquire) == generation
        && shared.current_queue_entry_id() == Some(entry_id)
        && shared.current_track_path.read().as_deref() == Some(source_path)
        && *data.playback.queue_source_refresh_attempt.lock() == Some(attempt)
}

pub(crate) fn promote_ready_queue_entry_for_playback(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
) -> Result<Option<(PlaybackSnapshot, Arc<SharedState>)>, String> {
    let (promoted, state_response, shared_state) = {
        let mut player = data.player.lock();
        let promoted =
            player.promote_pending_if_matching(&entry.source_path, Some(entry.entry_id))?;
        (promoted, get_player_state(&player), player.shared_state())
    };

    if !promoted {
        // The legacy full-buffer preload could not serve this entry. A ready
        // windowed v2 preload can, but its swap belongs to the callback, so this
        // asks for it and waits for the bounded handshake result.
        let shared_state = {
            let player = data.player.lock();
            player.shared_state()
        };
        if !promote_pending_streaming(&entry, &shared_state) {
            return Ok(None);
        }
        let state_response = {
            let player = data.player.lock();
            get_player_state(&player)
        };
        data.playback.intent.fetch_add(1, Ordering::AcqRel);
        return finish_queue_entry_playback_start(data, &entry, true, state_response, shared_state)
            .map(Some);
    }

    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    finish_queue_entry_playback_start(data, &entry, true, state_response, shared_state).map(Some)
}

/// Ask the callback to swap the ready v2 preload in, then wait for its bounded
/// verdict. Returns `true` only when the callback reports `ACTIVATED`.
fn promote_pending_streaming(entry: &QueueEntryRecord, shared: &SharedState) -> bool {
    use crate::player::{OUTCOME_ACTIVATED, OUTCOME_PENDING};
    if !shared.streaming_pending_ready.load(Ordering::Acquire) {
        return false;
    }
    let generation = shared.load_generation.load(Ordering::Acquire);
    if !shared.arm_manual_promote(generation) {
        return false;
    }
    // The callback resolves the request on its next render. This wait is a
    // callback round trip, not a decode, so it is far shorter than a cold load by
    // construction; expiring here means the swap is not converging and the cheap
    // fallback is the honest answer.
    let deadline = std::time::Instant::now() + MANUAL_NEXT_PROMOTE_WAIT;
    while std::time::Instant::now() < deadline {
        if shared.streaming_promote_outcome.load(Ordering::Acquire) != OUTCOME_PENDING {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let outcome = shared.streaming_promote_outcome.load(Ordering::Acquire);
    if outcome == OUTCOME_ACTIVATED {
        log::info!(
            "Promoted v2 preload for manual next: '{}' (entry {})",
            entry.source_path,
            entry.entry_id
        );
        return true;
    }
    shared.disarm_manual_promote();
    false
}

pub(crate) async fn wait_for_pending_promotion_ready(
    shared: &SharedState,
    expected_path: &str,
    expected_entry_id: i64,
) -> bool {
    let deadline = std::time::Instant::now() + MANUAL_NEXT_PRELOAD_WAIT;
    loop {
        match pending_promotion_readiness(shared, expected_path, Some(expected_entry_id)) {
            PendingPromotionReadiness::Ready => {
                shared
                    .manual_next_ready_count
                    .fetch_add(1, Ordering::Relaxed);
                return true;
            }
            PendingPromotionReadiness::Mismatch | PendingPromotionReadiness::Unavailable => {
                shared
                    .manual_next_unavailable_count
                    .fetch_add(1, Ordering::Relaxed);
                return false;
            }
            PendingPromotionReadiness::Waiting => {
                if std::time::Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

fn finish_queue_entry_playback_start(
    data: &Arc<AppState>,
    entry: &QueueEntryRecord,
    autoplay: bool,
    mut state_response: PlaybackSnapshot,
    shared_state: Arc<SharedState>,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    data.playback
        .queue_load_autoplay
        .store(autoplay, Ordering::Release);
    shared_state.set_current_queue_entry_id(Some(entry.entry_id));
    state_response.current_queue_entry_id = Some(entry.entry_id);
    let state_response = enrich_player_state(data, state_response);

    let media_id = data.app_db.record_media_stub(&entry.source_path);
    if let Err(e) = &media_id {
        log::warn!(
            "Failed to ensure media item for queued '{}': {}",
            entry.source_path,
            e
        );
    }
    let snapshot = playback_runtime_snapshot_from_state(&state_response);

    let previous_session = { data.playback.active_session_id.lock().take() };
    super::listening::finish(data)?;
    if let Some(session_id) = previous_session {
        finish_ncm_scrobble_session(data, session_id, "replaced");
        if let Err(e) = data
            .app_db
            .finish_playback_session(session_id, "replaced", &snapshot)
        {
            log::warn!(
                "Failed to close replaced playback session {}: {}",
                session_id,
                e
            );
        }
    }

    let session_status = if state_response.is_paused {
        "paused"
    } else if autoplay {
        "playing"
    } else {
        "loaded"
    };
    let session_id =
        data.app_db
            .start_playback_session(&entry.source_path, session_status, &snapshot)?;
    *data.playback.active_session_id.lock() = Some(session_id);
    begin_ncm_scrobble_session(
        data,
        session_id,
        &entry.source_path,
        state_response.is_playing && !state_response.is_loading,
    );
    let payload = serde_json::json!({
        "media_id": media_id.ok(),
        "kind": if autoplay { "queue_autoplay" } else { "queue_load" },
        "entry_id": entry.entry_id
    });
    append_playback_history_and_emit(
        data,
        &shared_state,
        Some(session_id),
        &entry.source_path,
        "load_requested",
        snapshot.position_secs,
        Some(&payload),
    )?;

    data.app_db
        .mark_queue_entry_playing("active", entry.entry_id)?;
    sync_queue_snapshot_from_shared(data, &shared_state);
    emit_queue_updated_from_shared(&shared_state);
    Ok((state_response, shared_state))
}

pub(crate) fn load_validated_path_for_playback(
    data: &Arc<AppState>,
    path: &str,
    source_key: Option<&str>,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    crate::application::ncm::radio::exit(data);
    let resolved = resolve_media_source(&data.app_db, path, source_key)?;
    load_resolved_media_source_for_playback(data, resolved, autoplay, history_kind)
}

pub(crate) fn load_public_path_for_playback(
    data: &Arc<AppState>,
    path: &str,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    if history_kind != "personal_fm" {
        crate::application::ncm::radio::exit(data);
    }
    let resolved = match resolve_cue_media_source(&data.app_db, path)? {
        Some(cue) => cue,
        None => resolve_public_media_source(path)?,
    };
    load_resolved_media_source_for_playback(data, resolved, autoplay, history_kind)
}

fn load_resolved_media_source_for_playback(
    data: &Arc<AppState>,
    resolved: ResolvedMediaSource,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    let path = resolved.path;
    let identity_path = resolved.identity_path;

    let (state_response, shared_state) = {
        let mut player = data.player.lock();
        player.load_with_source_identity_and_range(
            &path,
            &identity_path,
            &resolved.access,
            resolved.cue_range_ticks,
            autoplay,
        )?;
        (get_player_state(&player), player.shared_state())
    };
    let state_response = enrich_player_state(data, state_response);

    let media_id = data.app_db.record_media_stub(&identity_path);
    if let Err(e) = &media_id {
        log::warn!("Failed to ensure media item for '{}': {}", identity_path, e);
    }
    let snapshot = playback_runtime_snapshot_from_state(&state_response);

    let previous_session = { data.playback.active_session_id.lock().take() };
    super::listening::finish(data)?;
    if let Some(session_id) = previous_session {
        finish_ncm_scrobble_session(data, session_id, "replaced");
        if let Err(e) = data
            .app_db
            .finish_playback_session(session_id, "replaced", &snapshot)
        {
            log::warn!(
                "Failed to close replaced playback session {}: {}",
                session_id,
                e
            );
        }
    }

    match data.app_db.start_playback_session(
        &identity_path,
        if autoplay { "playing" } else { "loaded" },
        &snapshot,
    ) {
        Ok(session_id) => {
            *data.playback.active_session_id.lock() = Some(session_id);
            begin_ncm_scrobble_session(
                data,
                session_id,
                &identity_path,
                state_response.is_playing && !state_response.is_loading,
            );
            let payload = serde_json::json!({
                "media_id": media_id.ok(),
                "kind": history_kind
            });
            if let Err(e) = append_playback_history_and_emit(
                data,
                &shared_state,
                Some(session_id),
                &identity_path,
                "load_requested",
                snapshot.position_secs,
                Some(&payload),
            ) {
                log::warn!("Failed to append load history: {}", e);
            }
        }
        Err(e) => log::warn!(
            "Failed to start playback session for '{}': {}",
            identity_path,
            e
        ),
    }

    sync_queue_snapshot_from_shared(data, &shared_state);
    Ok((state_response, shared_state))
}

pub(crate) fn same_media_identity(left: &str, right: &str) -> bool {
    media_id_for_path(left) == media_id_for_path(right)
}

pub(crate) fn current_queue_cursor_entry_id(data: &Arc<AppState>) -> Option<i64> {
    let player = data.player.lock();
    let shared = player.shared_state();
    shared.current_queue_entry_id()
}

fn finish_active_session_on_natural_end(data: &Arc<AppState>) {
    let (snapshot, current_path, current_entry_id, shared_state) = {
        let player = data.player.lock();
        let shared = player.shared_state();
        let snapshot = build_runtime_snapshot(&player);
        let current_path = shared.current_track_path.read().clone();
        let file_path = shared.file_path.read().clone();
        let current_entry_id = shared.current_queue_entry_id();
        (
            snapshot,
            current_path.or(file_path),
            current_entry_id,
            shared,
        )
    };

    if let Some(ref path) = current_path {
        mark_queue_entry_as_played_from_shared(data, &shared_state, current_entry_id, path);
    }

    if let Some(session_id) = data.playback.active_session_id.lock().take() {
        finish_ncm_scrobble_session(data, session_id, "ended");
        if let Err(e) = data
            .app_db
            .finish_playback_session(session_id, "ended", &snapshot)
        {
            log::warn!(
                "Failed to finish playback session {} on natural end: {}",
                session_id,
                e
            );
        }
        if let Some(ref path) = current_path {
            let payload = serde_json::json!({ "reason": "natural_end" });
            if let Err(e) = append_playback_history_and_emit(
                data,
                &shared_state,
                Some(session_id),
                path,
                "playback_ended",
                snapshot.position_secs,
                Some(&payload),
            ) {
                log::warn!("Failed to append playback_ended history: {}", e);
            }
        }
    }

    emit_playback_event_from_shared(&shared_state, crate::player::EVENT_PLAYBACK_ENDED);
}

pub(crate) fn handle_natural_playback_end(data: &Arc<AppState>) {
    requeue_failed_preload_candidate(data);
    if super::sleep_timer::take_pending_end(data) {
        if let Err(error) = super::listening::finish(data) {
            log::error!("Listening finalization failed: {error}");
        }
        finish_active_session_on_natural_end(data);
        return;
    }
    if data.online.radio.active() {
        finish_active_session_on_natural_end(data);
        crate::application::ncm::radio::advance_on_end(data);
        return;
    }
    if super::ab_loop::handle_natural_end(data) {
        return;
    }
    // Repeat-one creates a separate listening record for each completed lap.
    if let Err(error) = super::listening::finish(data) {
        log::error!("Listening finalization failed: {error}");
    }
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };
    let repeat_mode = shared_state.repeat_mode();
    let current_path = shared_state
        .current_track_path
        .read()
        .clone()
        .or_else(|| shared_state.file_path.read().clone());
    let current_entry_id = shared_state.current_queue_entry_id();

    if repeat_mode == RepeatMode::One {
        if let Some(ref path) = current_path {
            log::info!("Repeat one restarting '{}'", path);
            let restart_result = {
                let mut player = data.player.lock();
                player.seek(0.0).and_then(|_| player.play())
            };
            if let Err(e) = restart_result {
                log::warn!(
                    "Failed to restart repeat-one playback for '{}': {}",
                    path,
                    e
                );
                finish_active_session_on_natural_end(data);
            } else {
                emit_playback_event_from_shared(
                    &shared_state,
                    crate::player::EVENT_PLAYBACK_SEEKED | crate::player::EVENT_PLAYBACK_STARTED,
                );
            }
            return;
        }
    }

    match data
        .app_db
        .peek_next_queue_entry("active", current_entry_id)
    {
        Ok(Some(entry)) => {
            finish_active_session_on_natural_end(data);
            if let Err(e) = load_queue_entry_for_playback(data, entry, true) {
                log::warn!("Failed to advance queue after natural end: {}", e);
            }
            return;
        }
        Ok(None) => {}
        Err(e) => log::warn!(
            "Failed to inspect next queue entry after natural end: {}",
            e
        ),
    }

    if repeat_mode == RepeatMode::All {
        match data.app_db.reset_queue_cycle_for_repeat_all("active") {
            Ok(Some(entry)) => {
                log::info!("Repeat all wrapping to '{}'", entry.source_path);
                finish_active_session_on_natural_end(data);
                if let Err(e) = load_queue_entry_for_playback(data, entry, true) {
                    log::warn!("Failed to wrap repeat-all queue: {}", e);
                }
                return;
            }
            Ok(None) => {}
            Err(e) => log::warn!("Failed to reset queue cycle for repeat-all: {}", e),
        }
    }

    finish_active_session_on_natural_end(data);
}

fn requeue_failed_preload_candidate(data: &Arc<AppState>) {
    let shared = data.player.lock().shared_state();
    let load_generation = shared.load_generation.load(Ordering::Acquire);
    let Some(entry_id) = shared.failed_preload_entry_for_load(load_generation) else {
        return;
    };
    match data.app_db.requeue_preloading_entry("active", entry_id) {
        Ok(true) => {
            sync_queue_snapshot_from_shared(data, &shared);
            emit_queue_updated_from_shared(&shared);
            data.changes
                .publish(&[crate::application::changes::Domain::Queue]);
        }
        Ok(false) => {}
        Err(error) => log::warn!("Failed to requeue failed preload entry {entry_id}: {error}"),
    }
}

pub(crate) fn queue_next_from_persistent_queue(
    data: &Arc<AppState>,
) -> Result<Option<String>, String> {
    if data.online.radio.active() {
        return Ok(None);
    }
    let (current_entry_id, shared_state) = {
        let player = data.player.lock();
        let shared = player.shared_state();
        (shared.current_queue_entry_id(), shared)
    };
    let load_generation = shared_state.load_generation.load(Ordering::Acquire);

    let next_entry = match data
        .app_db
        .peek_next_queue_entry("active", current_entry_id)
    {
        Ok(entry) => entry,
        Err(error) => {
            shared_state.suppress_preload_after_failure(load_generation, None);
            return Err(error);
        }
    };

    let Some(entry) = next_entry else {
        shared_state.suppress_preload_after_failure(load_generation, None);
        return Ok(None);
    };

    if entry.source_path.is_empty() && entry.track_id.is_some() {
        schedule_online_entry(data, entry, None)?;
        return Ok(None);
    }

    if let Err(error) = data
        .app_db
        .mark_queue_entry_status("active", entry.entry_id, "preloading")
    {
        shared_state.suppress_preload_after_failure(load_generation, Some(entry.entry_id));
        return Err(error);
    }
    emit_queue_updated_from_shared(&shared_state);

    let resolved = match resolve_queue_media_source(&data.app_db, &entry) {
        Ok(resolved) => resolved,
        Err(error) => {
            let preload_generation = shared_state.preload_generation.load(Ordering::Acquire);
            shared_state.report_preload_failure(
                load_generation,
                preload_generation,
                Some(entry.entry_id),
            );
            return Err(error);
        }
    };

    let (queue_result, shared_state) = {
        let player = data.player.lock();
        let result = player.queue_next_with_source_identity_and_range(
            &resolved.path,
            &resolved.identity_path,
            &resolved.access,
            resolved.cue_range_ticks,
            Some(entry.entry_id),
        );
        (result, player.shared_state())
    };

    match queue_result {
        Ok(()) => {
            sync_queue_snapshot_from_shared(data, &shared_state);
            emit_queue_updated_from_shared(&shared_state);
            Ok(Some(entry.source_path))
        }
        Err(e) => {
            let _ = data
                .app_db
                .requeue_preloading_entry("active", entry.entry_id);
            shared_state.suppress_preload_after_failure(load_generation, Some(entry.entry_id));
            emit_queue_updated_from_shared(&shared_state);
            Err(e)
        }
    }
}

/// The bridge never waits for a provider on the control lane. The same entry
/// is checked again before loading/preloading; a new transport intent retires it.
struct QueuePreparationLease {
    state: Arc<AppState>,
    key: (i64, u64, u64),
}
impl Drop for QueuePreparationLease {
    fn drop(&mut self) {
        let mut pending = self.state.playback.queue_preparation.lock();
        if *pending == Some(self.key) {
            *pending = None;
        }
    }
}

fn schedule_online_entry(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: Option<PlayerState>,
) -> Result<(), String> {
    let intent = data.playback.intent.load(Ordering::Acquire);
    let shared = data.player.lock().shared_state();
    let generation = shared.load_generation.load(Ordering::Acquire);
    let key = (entry.entry_id, intent, generation);
    {
        let mut pending = data.playback.queue_preparation.lock();
        if *pending == Some(key) {
            return Ok(());
        }
        *pending = Some(key);
    }
    let lease = QueuePreparationLease {
        state: data.clone(),
        key,
    };
    let owned = data.clone();
    let service = crate::application::AppServices::from_state(data).ncm();
    data.playback
        .jobs
        .spawn_drain(async move {
            let _lease = lease;
            let result = async {
                let entry = service.prepare_queue_entry(entry, intent)?.result().await?;
                let commit = owned.clone();
                owned
                    .control
                    .submit_wait(move || {
                        if commit.playback.intent.load(Ordering::Acquire) != intent
                            || shared.load_generation.load(Ordering::Acquire) != generation
                        {
                            return Err(super::AppError::Conflict(
                                "Playback changed while preparing online entry".into(),
                            ));
                        }
                        if let Some(playback_state) = playback_state {
                            load_queue_entry_with_state(&commit, entry, playback_state)
                                .map_err(super::AppError::Failed)?;
                        } else {
                            queue_next_from_persistent_queue(&commit)
                                .map_err(super::AppError::Failed)?;
                        }
                        Ok(())
                    })
                    .await?
                    .result()
                    .await
            }
            .await;
            if let Err(error) = result {
                log::warn!("Online queue preparation failed: {error}");
            }
            Ok(())
        })
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn append_queue_entries_with_sources_to_persistent_queue(
    data: &Arc<AppState>,
    entries: &[QueueEntryInput],
) -> Result<(), String> {
    data.app_db
        .append_queue_entries_with_sources("active", entries)?;
    queue_order_changed(data);
    Ok(())
}

pub(crate) fn resume_preload(state: &Arc<AppState>) {
    queue_order_changed(state);
    let player = state.player.lock();
    let shared = player.shared_state();
    let remaining = shared.duration_secs() - shared.current_time_secs();
    if player.can_preload_next_track()
        && shared.state.load() == PlayerState::Playing
        && !shared.preload_failed_for_load(shared.load_generation.load(Ordering::Acquire))
        && remaining > 0.0
        && remaining < 5.0
    {
        shared.needs_preload.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        handle_preload_failures, queue_source_refresh_is_current,
        reconcile_runtime_after_library_cleanup, refresh_failed_queue_source_with,
        same_media_identity, MANUAL_NEXT_PRELOAD_WAIT, MANUAL_NEXT_PROMOTE_WAIT,
    };
    use crate::app_database::{LibraryCleanupReport, QueueEntryInput};
    use crate::application::{state::AppState, test_support::test_app_state_for_analysis};
    use crate::player::PlayerState;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn cleanup_test_state(name: &str) -> (Arc<AppState>, PathBuf) {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let temp_dir = std::env::temp_dir().join(format!(
            "audio-player-library-cleanup-{name}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let data = test_app_state_for_analysis(&temp_dir, 1, 1);
        (data, temp_dir)
    }

    fn queue_source_refresh_fixture(
        name: &str,
    ) -> (
        Arc<AppState>,
        PathBuf,
        Arc<crate::player::SharedState>,
        String,
        String,
        i64,
    ) {
        let (data, temp_dir) = cleanup_test_state(name);
        let expired_path = "https://music.163.com/fixture/expired.mp3".to_string();
        let fresh_path = temp_dir.join("refreshed.wav");
        let data_bytes = 44_100_u32 * 2;
        let mut wave = Vec::with_capacity(44 + data_bytes as usize);
        wave.extend_from_slice(b"RIFF");
        wave.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wave.extend_from_slice(b"WAVEfmt ");
        wave.extend_from_slice(&16_u32.to_le_bytes());
        wave.extend_from_slice(&1_u16.to_le_bytes());
        wave.extend_from_slice(&1_u16.to_le_bytes());
        wave.extend_from_slice(&44_100_u32.to_le_bytes());
        wave.extend_from_slice(&88_200_u32.to_le_bytes());
        wave.extend_from_slice(&2_u16.to_le_bytes());
        wave.extend_from_slice(&16_u16.to_le_bytes());
        wave.extend_from_slice(b"data");
        wave.extend_from_slice(&data_bytes.to_le_bytes());
        wave.resize(44 + data_bytes as usize, 0);
        std::fs::write(&fresh_path, wave).unwrap();
        let fresh_path = fresh_path
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        data.app_db
            .append_queue_entry_with_source("active", &QueueEntryInput::public(&expired_path))
            .unwrap();
        data.app_db
            .record_online_track_source(
                &expired_path,
                crate::TrackId::Ncm(42),
                Some("https://music.163.com/song?id=42"),
            )
            .unwrap();
        let entry = data.app_db.list_queue_entries("active").unwrap().remove(0);
        let shared = data.player.lock().shared_state();
        shared.set_current_queue_entry_id(Some(entry.entry_id));
        *shared.current_track_path.write() = Some(expired_path.clone());
        shared.load_generation.store(4, Ordering::Release);
        data.playback.intent.store(10, Ordering::Release);
        data.playback
            .queue_load_autoplay
            .store(true, Ordering::Release);
        (
            data,
            temp_dir,
            shared,
            expired_path,
            fresh_path,
            entry.entry_id,
        )
    }

    #[test]
    fn same_media_identity_normalizes_windows_paths() {
        assert!(same_media_identity(
            r"D:\Music\Artist\Track.FLAC",
            r"\\?\D:\Music\Artist\Track.flac"
        ));
    }

    #[test]
    fn refreshed_queue_source_cannot_commit_after_newer_playback_intent() {
        let (data, temp_dir) = cleanup_test_state("stale-source-refresh");
        let shared = data.player.lock().shared_state();
        shared.set_current_queue_entry_id(Some(7));
        *shared.current_track_path.write() = Some("https://music.example.test/old.mp3".into());
        shared.load_generation.store(4, Ordering::Release);
        data.playback.intent.store(10, Ordering::Release);
        *data.playback.queue_source_refresh_attempt.lock() = Some((7, 4));

        assert!(queue_source_refresh_is_current(
            &data,
            &shared,
            7,
            "https://music.example.test/old.mp3",
            10,
            4,
            (7, 4),
        ));
        data.playback.intent.fetch_add(1, Ordering::AcqRel);
        assert!(!queue_source_refresh_is_current(
            &data,
            &shared,
            7,
            "https://music.example.test/old.mp3",
            10,
            4,
            (7, 4),
        ));
        assert_eq!(
            *data.playback.queue_source_refresh_attempt.lock(),
            Some((7, 4))
        );

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[tokio::test]
    async fn expired_provider_fixture_refreshes_and_plays_the_same_queue_entry() {
        let (data, temp_dir, shared, expired_path, fresh_path, entry_id) =
            queue_source_refresh_fixture("provider-refresh-play");
        let fixture_data = Arc::clone(&data);
        let fixture_path = fresh_path.clone();
        refresh_failed_queue_source_with(&data, &shared, move |request| async move {
            assert_eq!(request.song_id, crate::TrackId::Ncm(42));
            assert_eq!(
                request.failed_source.as_deref(),
                Some(expired_path.as_str())
            );
            fixture_data
                .app_db
                .record_online_track_source(
                    &fixture_path,
                    crate::TrackId::Ncm(42),
                    Some("https://music.163.com/song?id=42"),
                )
                .unwrap();
            Ok(crate::application::ncm::types::ResolvedNcmTrack {
                song_id: crate::TrackId::Ncm(42),
                stream_url: fixture_path,
                source_page_url: "https://music.163.com/song?id=42".into(),
                title: Some("Fixture Song".into()),
                artist: Some("Fixture Artist".into()),
                album: None,
                cover_url: None,
                duration_secs: Some(1.0),
                actual_level: Some("standard".into()),
            })
        });
        data.playback.jobs.drain().await.unwrap();

        let entry = data
            .app_db
            .queue_entry_by_id("active", entry_id)
            .unwrap()
            .unwrap();
        assert_eq!(entry.entry_id, entry_id);
        assert_eq!(entry.source_path, fresh_path);
        assert_eq!(entry.status, "playing");
        assert_eq!(shared.current_queue_entry_id(), Some(entry_id));
        assert_eq!(
            shared.current_track_path.read().as_deref(),
            Some(fresh_path.as_str())
        );
        assert_eq!(shared.state.load(), PlayerState::Playing);
        assert_eq!(
            *data.playback.queue_source_refresh_attempt.lock(),
            Some((entry_id, 5))
        );

        drop(shared);
        drop(data);
        std::fs::remove_dir_all(temp_dir).unwrap();
    }

    #[tokio::test]
    async fn expired_provider_fixture_cannot_commit_after_a_newer_intent() {
        let (data, temp_dir, shared, expired_path, fresh_path, entry_id) =
            queue_source_refresh_fixture("provider-refresh-stale-intent");
        let (started, request_ready) = tokio::sync::oneshot::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let fixture_path = fresh_path.clone();
        refresh_failed_queue_source_with(&data, &shared, move |request| async move {
            let _ = started.send(request.failed_source);
            wait.await.unwrap();
            Ok(crate::application::ncm::types::ResolvedNcmTrack {
                song_id: crate::TrackId::Ncm(42),
                stream_url: fixture_path,
                source_page_url: "https://music.163.com/song?id=42".into(),
                title: None,
                artist: None,
                album: None,
                cover_url: None,
                duration_secs: None,
                actual_level: Some("standard".into()),
            })
        });
        let request = request_ready.await.unwrap();
        assert_eq!(request.as_deref(), Some(expired_path.as_str()));
        data.playback.intent.fetch_add(1, Ordering::AcqRel);
        release.send(()).unwrap();
        data.playback.jobs.drain().await.unwrap();

        let entry = data
            .app_db
            .queue_entry_by_id("active", entry_id)
            .unwrap()
            .unwrap();
        assert_eq!(entry.entry_id, entry_id);
        assert_eq!(entry.source_path, expired_path);
        assert_eq!(shared.current_queue_entry_id(), Some(entry_id));
        assert_eq!(
            shared.current_track_path.read().as_deref(),
            Some(expired_path.as_str())
        );
        assert_eq!(*data.playback.queue_source_refresh_attempt.lock(), None);

        drop(shared);
        drop(data);
        std::fs::remove_dir_all(temp_dir).unwrap();
    }

    #[tokio::test]
    async fn preload_failure_requeues_only_the_row_still_marked_preloading() {
        let (data, temp_dir) = cleanup_test_state("preload-failure");
        data.app_db
            .append_queue_entries("active", &["first.wav".to_string(), "next.wav".to_string()])
            .unwrap();
        let entries = data.app_db.list_queue_entries("active").unwrap();
        let shared = data.player.lock().shared_state();
        shared.load_generation.store(3, Ordering::Release);

        data.app_db
            .mark_queue_entry_status("active", entries[1].entry_id, "preloading")
            .unwrap();
        shared.report_preload_failure(3, 7, Some(entries[1].entry_id));
        handle_preload_failures(&data, &shared).await;
        assert_eq!(
            data.app_db.list_queue_entries("active").unwrap()[1].status,
            "queued"
        );
        assert_eq!(
            data.app_db
                .peek_next_queue_entry("active", Some(entries[0].entry_id))
                .unwrap()
                .unwrap()
                .entry_id,
            entries[1].entry_id
        );

        data.app_db
            .mark_queue_entry_status("active", entries[1].entry_id, "preloading")
            .unwrap();
        shared.report_preload_failure(3, 8, Some(entries[1].entry_id));
        data.app_db
            .mark_queue_entry_status("active", entries[1].entry_id, "playing")
            .unwrap();
        handle_preload_failures(&data, &shared).await;
        assert_eq!(
            data.app_db.list_queue_entries("active").unwrap()[1].status,
            "playing"
        );

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn library_cleanup_detaches_removed_runtime_queue_and_session_state() {
        let (data, temp_dir) = cleanup_test_state("runtime");
        let removed_path = r"\\?\D:\Music\Legacy.flac";
        let shared = {
            let player = data.player.lock();
            player.shared_state()
        };
        *shared.current_track_path.write() = Some(removed_path.to_string());
        *shared.file_path.write() = Some(removed_path.to_string());
        *shared.pending_file_path.write() = Some(r"D:\Music\Legacy.flac".to_string());
        shared.needs_preload.store(true, Ordering::Release);
        shared.pending_ready.store(true, Ordering::Release);
        *data.playback.active_session_id.lock() = Some(42);
        data.app_db
            .upsert_queue_snapshot(
                None,
                Some(removed_path),
                Some(r"D:\Music\Legacy.flac"),
                true,
                true,
            )
            .unwrap();

        let cleanup = LibraryCleanupReport {
            removed_runtime_paths: vec![r"D:/Music/Legacy.flac".to_string()],
            removed_session_ids: vec![42],
            ..LibraryCleanupReport::default()
        };
        reconcile_runtime_after_library_cleanup(&data, &cleanup);

        assert!(shared.current_track_path.read().is_none());
        assert_eq!(shared.file_path.read().as_deref(), Some(removed_path));
        assert!(shared.pending_file_path.read().is_none());
        assert!(!shared.needs_preload.load(Ordering::Acquire));
        assert!(!shared.pending_ready.load(Ordering::Acquire));
        assert!(data.playback.active_session_id.lock().is_none());
        let cleanup_events =
            crate::player::EVENT_QUEUE_UPDATED | crate::player::EVENT_PLAYBACK_HISTORY_UPDATED;
        assert_eq!(
            shared.event_flags.load(Ordering::Acquire) & cleanup_events,
            cleanup_events
        );
        let snapshot = data.app_db.get_queue_snapshot().unwrap().unwrap();
        assert!(snapshot.current_track_path.is_none());
        assert!(snapshot.pending_track_path.is_none());

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn library_cleanup_stops_a_matching_inflight_load() {
        let (data, temp_dir) = cleanup_test_state("inflight-load");
        let removed_path = r"D:\Music\Loading.flac";
        let shared = {
            let player = data.player.lock();
            player.shared_state()
        };
        *shared.current_track_path.write() = Some(removed_path.to_string());
        *shared.file_path.write() = Some(removed_path.to_string());
        shared.state.store(PlayerState::Playing);
        shared.is_loading.store(true, Ordering::Release);
        let load_generation = shared.load_generation.load(Ordering::Acquire);

        let cleanup = LibraryCleanupReport {
            removed_runtime_paths: vec![removed_path.to_string()],
            ..LibraryCleanupReport::default()
        };
        reconcile_runtime_after_library_cleanup(&data, &cleanup);

        assert_eq!(shared.state.load(), PlayerState::Stopped);
        assert!(!shared.is_loading.load(Ordering::Acquire));
        assert_eq!(
            shared.load_generation.load(Ordering::Acquire),
            load_generation + 1
        );
        assert!(shared.current_track_path.read().is_none());
        assert!(shared.file_path.read().is_none());

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn the_manual_next_wait_stays_below_the_cold_load_it_is_avoiding() {
        // Reference measurement (2026-11-12 baseline): a cold streaming load
        // reaches first audible position in 456-925 ms. A wait budget at or above
        // that can only make the user wait longer than giving up would have; the
        // 4 s predecessor turned one manual next into 4020 ms of waiting followed
        // by the same ~800 ms cold load.
        const MEASURED_COLD_LOAD_P95: Duration = Duration::from_millis(925);
        assert!(
            MANUAL_NEXT_PRELOAD_WAIT < MEASURED_COLD_LOAD_P95,
            "{MANUAL_NEXT_PRELOAD_WAIT:?} must stay under {MEASURED_COLD_LOAD_P95:?}"
        );
        // The v2 handshake is a callback round trip, not a decode: if this ever
        // grows toward the preload budget it means the swap is not converging and
        // the cheap fallback is the honest answer.
        assert!(MANUAL_NEXT_PROMOTE_WAIT < MANUAL_NEXT_PRELOAD_WAIT);
    }
}

use super::emit_playback_event_from_shared;
use super::ncm_scrobble::{begin_ncm_scrobble_session, finish_ncm_scrobble_session};
use super::source_access::{
    resolve_media_source, resolve_public_media_source, resolve_queue_media_source,
    ResolvedMediaSource,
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
    pending_promotion_readiness, PendingPromotionReadiness, RepeatMode, SharedState,
};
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
    let current_track_path = shared_state.current_track_path.read().clone();
    let pending_track_path = shared_state.pending_file_path.read().clone();
    let needs_preload = shared_state.needs_preload.load(Ordering::Acquire);
    let pending_ready = shared_state.pending_ready.load(Ordering::Acquire);

    if let Err(e) = data.app_db.upsert_queue_snapshot(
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
/// follows the cursor: remove, clear, replace, shuffle, and later insert/move.
/// A preload staged for an entry that is no longer the successor is cancelled
/// and its row returned to `queued`. Inside the end-of-track window the
/// callback raises `needs_preload` again on its next block, so the supervisor
/// stages the new successor.
pub(crate) fn queue_order_changed(data: &Arc<AppState>) {
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    let shared = data.player.lock().shared_state();
    if let Some(staged) = shared.pending_queue_entry_id() {
        // An unreadable queue cannot vouch for the staged entry: cancel it.
        let successor = data
            .app_db
            .peek_next_queue_entry("active", shared.current_queue_entry_id())
            .unwrap_or_else(|error| {
                log::warn!("Failed to inspect the queue successor: {error}");
                None
            });
        if successor.map(|entry| entry.entry_id) != Some(staged) {
            data.player.lock().cancel_preload();
            if let Err(error) = data
                .app_db
                .mark_queue_entry_status("active", staged, "queued")
            {
                log::warn!("Failed to requeue cancelled preload entry {staged}: {error}");
            }
            sync_queue_snapshot_from_shared(data, &shared);
        }
    }
    emit_queue_updated_from_shared(&shared);
}

pub(crate) fn emit_queue_updated(data: &Arc<AppState>) {
    let player = data.player.lock();
    let shared = player.shared_state();
    emit_queue_updated_from_shared(&shared);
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
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
    let resolved = resolve_queue_media_source(&data.app_db, &entry)?;

    let (state_response, shared_state) = {
        let mut player = data.player.lock();
        if autoplay {
            player.load_with_source_access_and_autoplay(&resolved.path, &resolved.access)?;
        } else {
            player.load_with_source_access(&resolved.path, &resolved.access)?;
        }
        (get_player_state(&player), player.shared_state())
    };
    finish_queue_entry_playback_start(data, &entry, autoplay, state_response, shared_state)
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
    state_response: PlaybackSnapshot,
    shared_state: Arc<SharedState>,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    shared_state.set_current_queue_entry_id(Some(entry.entry_id));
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

    let session_id = data.app_db.start_playback_session(
        &entry.source_path,
        if autoplay { "playing" } else { "loaded" },
        &snapshot,
    )?;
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
    let resolved = resolve_media_source(&data.app_db, path, source_key)?;
    load_resolved_media_source_for_playback(data, resolved, autoplay, history_kind)
}

pub(crate) fn load_public_path_for_playback(
    data: &Arc<AppState>,
    path: &str,
    autoplay: bool,
    history_kind: &'static str,
) -> Result<(PlaybackSnapshot, Arc<SharedState>), String> {
    let resolved = resolve_public_media_source(path)?;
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

    let (state_response, shared_state) = {
        let mut player = data.player.lock();
        if autoplay {
            player.load_with_source_access_and_autoplay(&path, &resolved.access)?;
        } else {
            player.load_with_source_access(&path, &resolved.access)?;
        }
        (get_player_state(&player), player.shared_state())
    };
    let state_response = enrich_player_state(data, state_response);

    let media_id = data.app_db.record_media_stub(&path);
    if let Err(e) = &media_id {
        log::warn!("Failed to ensure media item for '{}': {}", path, e);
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
        &path,
        if autoplay { "playing" } else { "loaded" },
        &snapshot,
    ) {
        Ok(session_id) => {
            *data.playback.active_session_id.lock() = Some(session_id);
            begin_ncm_scrobble_session(
                data,
                session_id,
                &path,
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
                &path,
                "load_requested",
                snapshot.position_secs,
                Some(&payload),
            ) {
                log::warn!("Failed to append load history: {}", e);
            }
        }
        Err(e) => log::warn!("Failed to start playback session for '{}': {}", path, e),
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
    if super::sleep_timer::take_pending_end(data) {
        if let Err(error) = super::listening::finish(data) {
            log::error!("Listening finalization failed: {error}");
        }
        finish_active_session_on_natural_end(data);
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

pub(crate) fn queue_next_from_persistent_queue(
    data: &Arc<AppState>,
) -> Result<Option<String>, String> {
    let (current_entry_id, shared_state) = {
        let player = data.player.lock();
        let shared = player.shared_state();
        (shared.current_queue_entry_id(), shared)
    };

    let next_entry = data
        .app_db
        .peek_next_queue_entry("active", current_entry_id)?;

    let Some(entry) = next_entry else {
        return Ok(None);
    };

    data.app_db
        .mark_queue_entry_status("active", entry.entry_id, "preloading")?;
    emit_queue_updated_from_shared(&shared_state);

    let resolved = resolve_queue_media_source(&data.app_db, &entry)?;

    let (queue_result, shared_state) = {
        let player = data.player.lock();
        let result = player.queue_next_with_source_access(
            &resolved.path,
            &resolved.access,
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
                .mark_queue_entry_status("active", entry.entry_id, "queued");
            emit_queue_updated_from_shared(&shared_state);
            Err(e)
        }
    }
}

pub(crate) fn append_queue_entries_with_sources_to_persistent_queue(
    data: &Arc<AppState>,
    entries: &[QueueEntryInput],
) -> Result<Vec<QueueEntryRecord>, String> {
    data.app_db
        .append_queue_entries_with_sources("active", entries)?;
    emit_queue_updated(data);
    data.app_db.list_queue_entries("active")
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

pub(crate) fn resume_preload(state: &Arc<AppState>) {
    queue_order_changed(state);
    let player = state.player.lock();
    let shared = player.shared_state();
    let remaining = shared.duration_secs() - shared.current_time_secs();
    if player.can_preload_next_track()
        && shared.state.load() == crate::player::PlayerState::Playing
        && remaining > 0.0
        && remaining < 5.0
    {
        shared.needs_preload.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        reconcile_runtime_after_library_cleanup, same_media_identity, MANUAL_NEXT_PRELOAD_WAIT,
        MANUAL_NEXT_PROMOTE_WAIT,
    };
    use crate::app_database::LibraryCleanupReport;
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

    #[test]
    fn same_media_identity_normalizes_windows_paths() {
        assert!(same_media_identity(
            r"D:\Music\Artist\Track.FLAC",
            r"\\?\D:\Music\Artist\Track.flac"
        ));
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

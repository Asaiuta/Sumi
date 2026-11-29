use super::source_access::same_media_identity;
use crate::app_database::{LibraryCleanupReport, QueueEntryInput, QueueEntryRecord};
use crate::application::state::AppState;
use crate::player::{PendingPromotionReadiness, SharedState};
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub(crate) fn sync_queue_snapshot_from_shared(
    data: &Arc<AppState>,
    shared_state: &Arc<SharedState>,
) {
    if data.online.radio.active() {
        return;
    }
    let current_track_path = shared_state.current_track_path.read().clone();
    let pending_track_path = shared_state.preload.pending_file_path.read().clone();
    let needs_preload = shared_state.preload.needs_preload.load(Ordering::Acquire);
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
        let pending_path = shared.preload.pending_file_path.read().clone();
        let current_was_removed = current_path
            .as_deref()
            .or(file_path.as_deref())
            .is_some_and(path_was_removed);
        let pending_was_removed = pending_path.as_deref().is_some_and(path_was_removed);

        if pending_was_removed {
            player.cancel_preload();
        }
        if current_was_removed {
            let stopped_loading = shared.loading.is_loading.load(Ordering::Acquire);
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
    shared_state.events.event_flags.fetch_or(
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
    let shared = &data.player_shared;
    super::load::release_armed_manual_promote(shared);
    data.playback.intent.fetch_add(1, Ordering::AcqRel);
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
            if data.player.lock().cancel_preload() {
                if let Err(error) = data
                    .app_db
                    .mark_queue_entry_status("active", staged, "queued")
                {
                    log::warn!("Failed to requeue cancelled preload entry {staged}: {error}");
                    projection_valid = false;
                } else {
                    affected_entry_ids.push(staged);
                }
                sync_queue_snapshot_from_shared(data, shared);
            } else {
                projection_valid = false;
            }
        }
    }
    let successor_id = successor.as_ref().map(|entry| entry.entry_id);
    if let Some(failed_entry) = shared.clear_preload_failure_if_next_changed(successor_id) {
        match data.app_db.requeue_preloading_entry("active", failed_entry) {
            Ok(true) => {
                sync_queue_snapshot_from_shared(data, shared);
                affected_entry_ids.push(failed_entry);
            }
            Ok(false) => {}
            Err(error) => {
                log::warn!("Failed to requeue displaced preload entry {failed_entry}: {error}");
                projection_valid = false;
            }
        }
    }
    sync_queue_snapshot_from_shared(data, shared);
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

pub(crate) fn emit_queue_updated_from_shared(shared: &Arc<SharedState>) {
    shared
        .events
        .event_flags
        .fetch_or(crate::player::EVENT_QUEUE_UPDATED, Ordering::Release);
}

pub(crate) fn current_queue_cursor_entry_id(data: &Arc<AppState>) -> Option<i64> {
    let player = data.player.lock();
    let shared = player.shared_state();
    shared.current_queue_entry_id()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::test_support::playback_test_state;
    use crate::player::PlayerState;

    #[test]
    fn library_cleanup_detaches_removed_runtime_queue_and_session_state() {
        let (data, temp_dir) = playback_test_state("runtime");
        let removed_path = r"\\?\D:\Music\Legacy.flac";
        let shared = {
            let player = data.player.lock();
            player.shared_state()
        };
        *shared.current_track_path.write() = Some(removed_path.to_string());
        *shared.file_path.write() = Some(removed_path.to_string());
        shared
            .begin_preload(r"D:\Music\Legacy.flac".to_string(), None)
            .unwrap();
        shared.preload.needs_preload.store(true, Ordering::Release);
        shared
            .preload
            .streaming_pending_ready
            .store(true, Ordering::Release);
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
        assert!(shared.preload.pending_file_path.read().is_none());
        assert!(!shared.preload.needs_preload.load(Ordering::Acquire));
        assert_eq!(
            crate::player::current_preload_readiness(&shared),
            crate::player::PendingPromotionReadiness::Unavailable
        );
        assert!(data.playback.active_session_id.lock().is_none());
        let cleanup_events =
            crate::player::EVENT_QUEUE_UPDATED | crate::player::EVENT_PLAYBACK_HISTORY_UPDATED;
        assert_eq!(
            shared.events.event_flags.load(Ordering::Acquire) & cleanup_events,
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
        let (data, temp_dir) = playback_test_state("inflight-load");
        let removed_path = r"D:\Music\Loading.flac";
        let shared = {
            let player = data.player.lock();
            player.shared_state()
        };
        *shared.current_track_path.write() = Some(removed_path.to_string());
        *shared.file_path.write() = Some(removed_path.to_string());
        shared.state.store(PlayerState::Playing);
        shared.loading.is_loading.store(true, Ordering::Release);
        let load_generation = shared.loading.load_generation.load(Ordering::Acquire);

        let cleanup = LibraryCleanupReport {
            removed_runtime_paths: vec![removed_path.to_string()],
            ..LibraryCleanupReport::default()
        };
        reconcile_runtime_after_library_cleanup(&data, &cleanup);

        assert_eq!(shared.state.load(), PlayerState::Stopped);
        assert!(!shared.loading.is_loading.load(Ordering::Acquire));
        assert_eq!(
            shared.loading.load_generation.load(Ordering::Acquire),
            load_generation + 1
        );
        assert!(shared.current_track_path.read().is_none());
        assert!(shared.file_path.read().is_none());

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }
}

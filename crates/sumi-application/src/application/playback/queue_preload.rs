use super::queue_order::{
    emit_queue_updated_from_shared, queue_order_changed, sync_queue_snapshot_from_shared,
};
use super::queue_source::schedule_online_entry;
use super::source_access::resolve_queue_media_source;
use crate::app_database::QueueEntryStatus;
use crate::application::state::AppState;
use crate::player::{PlayerState, SharedState};
use std::sync::Arc;
use std::sync::atomic::Ordering;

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
                && retry_shared.preload_generation() != preload_generation;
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
        .mark_queue_entry_status("active", entry, QueueEntryStatus::Queued)
        .map_err(super::AppError::Database)?;
    let shared = &data.player_shared;
    sync_queue_snapshot_from_shared(data, shared);
    emit_queue_updated_from_shared(shared);
    data.changes
        .publish(&[crate::application::changes::Domain::Queue]);
    Ok(())
}

pub(super) fn requeue_failed_preload_candidate(data: &Arc<AppState>) {
    let shared = &data.player_shared;
    let load_generation = shared.loading.load_generation.load(Ordering::Acquire);
    let Some(entry_id) = shared.failed_preload_entry_for_load(load_generation) else {
        return;
    };
    match data.app_db.requeue_preloading_entry("active", entry_id) {
        Ok(true) => {
            sync_queue_snapshot_from_shared(data, shared);
            emit_queue_updated_from_shared(shared);
            data.changes
                .publish(&[crate::application::changes::Domain::Queue]);
        }
        Ok(false) => {}
        Err(error) => log::warn!("Failed to requeue failed preload entry {entry_id}: {error}"),
    }
}

pub(crate) fn queue_next_from_persistent_queue(
    data: &Arc<AppState>,
) -> Result<Option<String>, super::AppError> {
    if data.playback.radio.active() {
        return Ok(None);
    }
    let (current_entry_id, shared_state) = {
        let player = data.player.lock();
        let shared = player.shared_state();
        (shared.current_queue_entry_id(), shared)
    };
    let load_generation = shared_state.loading.load_generation.load(Ordering::Acquire);
    if shared_state.preload_blocks_new_request() {
        return Ok(None);
    }

    let next_entry = match data
        .app_db
        .peek_next_queue_entry("active", current_entry_id)
    {
        Ok(entry) => entry,
        Err(error) => {
            shared_state.suppress_preload_after_failure(load_generation, None);
            return Err(error.into());
        }
    };

    let Some(entry) = next_entry else {
        shared_state.suppress_preload_after_failure(load_generation, None);
        return Ok(None);
    };

    if entry.source.is_pending() {
        schedule_online_entry(data, entry, None)?;
        return Ok(None);
    }

    if matches!(
        &entry.source,
        crate::app_database::QueueEntrySource::MediaServer { .. }
    ) {
        schedule_media_server_preload(data, entry, load_generation)?;
        return Ok(None);
    }

    let resolved = resolve_queue_media_source(&data.app_db, &entry).inspect_err(|_| {
        shared_state.suppress_preload_after_failure(load_generation, Some(entry.entry_id));
    })?;
    stage_preload(data, entry.entry_id, load_generation, &resolved)?;
    Ok(Some(resolved.path))
}

fn stage_preload(
    data: &Arc<AppState>,
    entry_id: i64,
    load_generation: u64,
    resolved: &super::source_access::ResolvedMediaSource,
) -> Result<(), super::AppError> {
    let shared_state = &data.player_shared;
    if shared_state.preload_blocks_new_request() {
        return Ok(());
    }
    if let Err(error) =
        data.app_db
            .mark_queue_entry_status("active", entry_id, QueueEntryStatus::Preloading)
    {
        shared_state.suppress_preload_after_failure(load_generation, Some(entry_id));
        return Err(error.into());
    }
    emit_queue_updated_from_shared(shared_state);

    let (queue_result, shared_state) = {
        let player = data.player.lock();
        let result = player.queue_next_with_source_identity_and_range(
            &resolved.path,
            &resolved.identity_path,
            &resolved.access,
            resolved.cue_range_ticks,
            Some(entry_id),
        );
        (result, player.shared_state())
    };

    match queue_result {
        Ok(()) => {
            sync_queue_snapshot_from_shared(data, &shared_state);
            emit_queue_updated_from_shared(&shared_state);
            Ok(())
        }
        Err(e) => {
            let _ = data.app_db.requeue_preloading_entry("active", entry_id);
            shared_state.suppress_preload_after_failure(load_generation, Some(entry_id));
            emit_queue_updated_from_shared(&shared_state);
            Err(super::AppError::Failed(e))
        }
    }
}

fn schedule_media_server_preload(
    data: &Arc<AppState>,
    entry: crate::app_database::QueueEntryRecord,
    load_generation: u64,
) -> Result<(), super::AppError> {
    use super::queue_source::{QueuePreparationId, QueuePreparationLease};

    // Keep the row queued until the decoder can actually be staged. Dropping
    // the future (including rejected admission) releases only this preparation.
    let identity = QueuePreparationId {
        entry_id: entry.entry_id,
        playback_intent: data.playback.current_intent(),
        load_generation,
        preload_generation: Some(data.player_shared.preload_generation()),
    };
    let Some(lease) = QueuePreparationLease::acquire(data, identity) else {
        return Ok(());
    };
    let cancel = lease.cancellation();
    let owned = Arc::clone(data);
    data.media_server_jobs.spawn(async move {
        let source = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(()),
            source = super::source_access::resolve_queue_media_source_async(&owned, &entry) => source,
        };
        let commit = Arc::clone(&owned);
        let ticket = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(()),
            ticket = owned.control.submit_wait(move || {
                let shared = &commit.player_shared;
                if !lease.is_current()
                    || !shared.preload.needs_preload.load(Ordering::Acquire)
                    || shared.preload_blocks_new_request()
                    || !commit.player.lock().can_preload_next_track()
                {
                    return Ok(());
                }
                let next = match commit
                    .app_db
                    .peek_next_queue_entry("active", shared.current_queue_entry_id())
                {
                    Ok(next) => next,
                    Err(error) => {
                        shared.suppress_preload_after_failure(load_generation, Some(entry.entry_id));
                        return Err(error.into());
                    }
                };
                if !next.is_some_and(|next| {
                    next.entry_id == entry.entry_id && next.source == entry.source
                }) {
                    return Ok(());
                }
                let resolved = match source {
                    Ok(resolved) => match super::source_access::validate_queue_media_server_revision(
                        &commit.app_db,
                        &entry,
                    ) {
                        Ok(()) => match resolved {
                            Some(resolved) => resolved,
                            None => {
                                shared.suppress_preload_after_failure(
                                    load_generation,
                                    Some(entry.entry_id),
                                );
                                return Err(super::AppError::Conflict(
                                    "Queue server source was not resolved".into(),
                                ));
                            }
                        },
                        Err(error) => {
                            shared.suppress_preload_after_failure(
                                load_generation,
                                Some(entry.entry_id),
                            );
                            return Err(error);
                        }
                    },
                    Err(error @ (super::AppError::Closing | super::AppError::Cancelled)) => {
                        return Err(error);
                    }
                    Err(error) => {
                        shared.suppress_preload_after_failure(load_generation, Some(entry.entry_id));
                        return Err(error);
                    }
                };
                stage_preload(&commit, entry.entry_id, load_generation, &resolved)
            }) => ticket?,
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(()),
            result = ticket.result() => result,
        };
        if let Err(error) = result
            && !matches!(error, super::AppError::Closing | super::AppError::Cancelled)
        {
            log::warn!("Media-server queue preload failed: {error}");
        }
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn resume_preload(state: &Arc<AppState>) {
    queue_order_changed(state);
    let player = state.player.lock();
    let shared = player.shared_state();
    let remaining = shared.duration_secs() - shared.current_time_secs();
    if player.can_preload_next_track()
        && shared.state.load() == PlayerState::Playing
        && !shared.preload_failed_for_load(shared.loading.load_generation.load(Ordering::Acquire))
        && remaining > 0.0
        && remaining < 5.0
    {
        shared.preload.needs_preload.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::test_support::playback_test_state;

    #[tokio::test]
    async fn media_server_preparation_is_unique_and_stale_work_leaves_the_row_queued() {
        use crate::app_database::{MediaServerProtocol, MediaServerUpsert, QueueEntryInput};
        let (data, temp_dir) = playback_test_state("server-preparation");
        let server = data
            .app_db
            .upsert_media_server(&MediaServerUpsert {
                server_id: "library".into(),
                protocol: MediaServerProtocol::Subsonic,
                origin: "https://music.example.test".into(),
                base_path: String::new(),
                display_name: "Music".into(),
                username: Some("alice".into()),
                secret: Some("fixture".into()),
                is_default: false,
            })
            .unwrap();
        data.app_db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::media_server("library", "song-42", server.revision),
            )
            .unwrap();
        data.player_shared
            .preload
            .needs_preload
            .store(true, Ordering::Release);
        // Hold the control lane so that no resolution can commit between ticks.
        let owned = data.clone();
        data.control
            .submit(move || {
                for _ in 0..8 {
                    queue_next_from_persistent_queue(&owned)?;
                }
                assert!(owned.playback.queue_preparation.lock().is_some());
                assert_eq!(
                    owned.app_db.list_queue_entries("active")?[0].status,
                    QueueEntryStatus::Queued
                );
                // Three of the four permits must still be available.
                for _ in 0..3 {
                    owned
                        .media_server_jobs
                        .spawn(std::future::pending::<Result<(), super::super::AppError>>())?;
                }
                // A fourth unrelated task is rejected while the single preparation holds permit 1.
                assert!(matches!(
                    owned
                        .media_server_jobs
                        .spawn(std::future::pending::<Result<(), super::super::AppError>>()),
                    Err(super::super::AppError::Busy)
                ));
                owned.playback.advance_intent();
                assert!(owned.playback.queue_preparation.lock().is_none());
                Ok(())
            })
            .unwrap()
            .result()
            .await
            .unwrap();
        // Wait for the cancelled preparation to exit and release its permit, then saturate all 4.
        let mut reclaimed = false;
        for _ in 0..50 {
            if data
                .media_server_jobs
                .spawn(std::future::pending::<Result<(), super::super::AppError>>())
                .is_ok()
            {
                reclaimed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            reclaimed,
            "cancelled preparation should release its media-server job permit"
        );
        let busy_check = data.clone();
        data.control
            .submit(move || {
                assert!(matches!(
                    queue_next_from_persistent_queue(&busy_check),
                    Err(super::super::AppError::Busy)
                ));
                assert!(busy_check.playback.queue_preparation.lock().is_none());
                Ok(())
            })
            .unwrap()
            .result()
            .await
            .unwrap();
        data.media_server_jobs.close();
        data.media_server_jobs.drain().await.unwrap();
        assert_eq!(
            data.app_db.list_queue_entries("active").unwrap()[0].status,
            QueueEntryStatus::Queued
        );
        assert!(data.player_shared.pending_queue_entry_id().is_none());
        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[tokio::test]
    async fn media_server_preload_failure_suppresses_retries_and_keeps_row_queued() {
        use crate::app_database::{MediaServerProtocol, MediaServerUpsert, QueueEntryInput};
        let (data, temp_dir) = playback_test_state("server-preload-failure");
        let server = data
            .app_db
            .upsert_media_server(&MediaServerUpsert {
                server_id: "library".into(),
                protocol: MediaServerProtocol::Subsonic,
                origin: "https://music.example.test".into(),
                base_path: String::new(),
                display_name: "Music".into(),
                username: Some("alice".into()),
                secret: Some("fixture".into()),
                is_default: false,
            })
            .unwrap();
        data.app_db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::media_server("library", "song-99", server.revision),
            )
            .unwrap();
        // Bump the server revision after queueing so async preload fails with Conflict.
        data.app_db
            .upsert_media_server(&MediaServerUpsert {
                server_id: "library".into(),
                protocol: MediaServerProtocol::Subsonic,
                origin: "https://music.example.test".into(),
                base_path: String::new(),
                display_name: "Music Renamed".into(),
                username: Some("alice".into()),
                secret: Some("fixture".into()),
                is_default: false,
            })
            .unwrap();
        let load_generation = data
            .player_shared
            .loading
            .load_generation
            .load(Ordering::Acquire);
        data.player_shared
            .preload
            .needs_preload
            .store(true, Ordering::Release);

        let owned = data.clone();
        data.control
            .submit(move || queue_next_from_persistent_queue(&owned).map(|_| ()))
            .unwrap()
            .result()
            .await
            .unwrap();

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while !data.player_shared.preload_failed_for_load(load_generation) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "failed media-server preload did not suppress retries"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            !data
                .player_shared
                .preload
                .needs_preload
                .load(Ordering::Acquire)
        );
        assert_eq!(
            data.app_db.list_queue_entries("active").unwrap()[0].status,
            QueueEntryStatus::Queued
        );
        assert!(data.playback.queue_preparation.lock().is_none());
        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[tokio::test]
    async fn preload_failure_requeues_only_the_row_still_marked_preloading() {
        let (data, temp_dir) = playback_test_state("preload-failure");
        data.app_db
            .append_queue_entries("active", &["first.wav".to_string(), "next.wav".to_string()])
            .unwrap();
        let entries = data.app_db.list_queue_entries("active").unwrap();
        let shared = &data.player_shared;
        shared.loading.load_generation.store(3, Ordering::Release);

        data.app_db
            .mark_queue_entry_status("active", entries[1].entry_id, QueueEntryStatus::Preloading)
            .unwrap();
        shared.report_preload_failure(3, 7, Some(entries[1].entry_id));
        handle_preload_failures(&data, shared).await;
        assert_eq!(
            data.app_db.list_queue_entries("active").unwrap()[1].status,
            QueueEntryStatus::Queued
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
            .mark_queue_entry_status("active", entries[1].entry_id, QueueEntryStatus::Preloading)
            .unwrap();
        shared.report_preload_failure(3, 8, Some(entries[1].entry_id));
        data.app_db
            .mark_queue_entry_status("active", entries[1].entry_id, QueueEntryStatus::Playing)
            .unwrap();
        handle_preload_failures(&data, shared).await;
        assert_eq!(
            data.app_db.list_queue_entries("active").unwrap()[1].status,
            QueueEntryStatus::Playing
        );

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }
}

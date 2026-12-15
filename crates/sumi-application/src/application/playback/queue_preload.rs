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

    if let Err(error) =
        data.app_db
            .mark_queue_entry_status("active", entry.entry_id, QueueEntryStatus::Preloading)
    {
        shared_state.suppress_preload_after_failure(load_generation, Some(entry.entry_id));
        return Err(error.into());
    }
    emit_queue_updated_from_shared(&shared_state);

    if matches!(
        &entry.source,
        crate::app_database::QueueEntrySource::MediaServer { .. }
    ) {
        schedule_media_server_preload(
            data,
            data.playback.current_intent(),
            entry.clone(),
            Arc::clone(&shared_state),
            load_generation,
            shared_state.preload_generation(),
        )?;
        return Ok(Some(format!("media-server-entry:{}", entry.entry_id)));
    }

    let resolved = match resolve_queue_media_source(&data.app_db, &entry) {
        Ok(resolved) => resolved,
        Err(error) => {
            let preload_generation = shared_state.preload_generation();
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
            Ok(Some(resolved.path.clone()))
        }
        Err(e) => {
            let _ = data
                .app_db
                .requeue_preloading_entry("active", entry.entry_id);
            shared_state.suppress_preload_after_failure(load_generation, Some(entry.entry_id));
            emit_queue_updated_from_shared(&shared_state);
            Err(super::AppError::Failed(e))
        }
    }
}

fn schedule_media_server_preload(
    data: &Arc<AppState>,
    playback_intent: crate::application::state::PlaybackIntentToken,
    entry: crate::app_database::QueueEntryRecord,
    shared_state: Arc<SharedState>,
    load_generation: u64,
    preload_generation: u64,
) -> Result<(), super::AppError> {
    let owned = Arc::clone(data);
    data.media_server_jobs.spawn(async move {
        let result = async {
            let resolved = super::source_access::resolve_queue_media_source_async(&owned, &entry)
                .await?
                .ok_or_else(|| {
                    super::AppError::Conflict("Queue server source was not resolved".into())
                })?;
            let committed = Arc::clone(&owned);
            let entry_id = entry.entry_id;
            owned
                .control
                .submit_wait(move || {
                    if committed
                        .player_shared
                        .loading
                        .load_generation
                        .load(Ordering::Acquire)
                        != load_generation
                        || committed.playback.current_intent() != playback_intent
                    {
                        if committed
                            .app_db
                            .requeue_preloading_entry("active", entry_id)
                            .map_err(super::AppError::Database)?
                        {
                            sync_queue_snapshot_from_shared(&committed, &committed.player_shared);
                            emit_queue_updated_from_shared(&committed.player_shared);
                        }
                        return Ok(());
                    }
                    let current = committed.app_db.queue_entry_by_id("active", entry_id)?;
                    let Some(current) = current else {
                        return Ok(());
                    };
                    if current.status != QueueEntryStatus::Preloading {
                        return Ok(());
                    }
                    super::source_access::validate_queue_media_server_revision(
                        &committed.app_db,
                        &current,
                    )?;
                    let (queue_result, shared) = {
                        let player = committed.player.lock();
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
                            sync_queue_snapshot_from_shared(&committed, &shared);
                            emit_queue_updated_from_shared(&shared);
                            Ok(())
                        }
                        Err(error) => {
                            let _ = committed
                                .app_db
                                .requeue_preloading_entry("active", entry_id);
                            shared.report_preload_failure(
                                load_generation,
                                preload_generation,
                                Some(entry_id),
                            );
                            emit_queue_updated_from_shared(&shared);
                            Err(super::AppError::Failed(error))
                        }
                    }
                })
                .await?
                .result()
                .await
        }
        .await;
        if let Err(error) = result
            && !matches!(error, super::AppError::Closing | super::AppError::Cancelled)
        {
            shared_state.report_preload_failure(
                load_generation,
                preload_generation,
                Some(entry.entry_id),
            );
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

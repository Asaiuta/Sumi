use super::emit_playback_event_from_shared;
use super::load::load_queue_entry_for_playback;
use super::ncm_scrobble::finish_ncm_scrobble_session;
use super::queue_order::emit_queue_updated_from_shared;
use super::queue_preload::requeue_failed_preload_candidate;
use crate::app_database::{PlaybackRuntimeSnapshot, QueueEntryStatus};
use crate::application::state_view::{
    PlaybackSnapshot, build_runtime_snapshot, capture_player_state, enrich_player_state,
    playback_runtime_snapshot,
};
use crate::application::{AppError, state::AppState};
use crate::player::{PlayerState, RepeatMode, SharedState};
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub(super) fn activate_session(
    data: &Arc<AppState>,
    session_id: i64,
    source_path: &str,
    playback: &PlaybackSnapshot,
) {
    *data.playback.active_session_id.lock() = Some(session_id);
    super::ncm_scrobble::begin_ncm_scrobble_session(data, session_id, source_path, playback);
    super::lastfm_dispatch::begin(data, session_id, playback);
}

fn emit_playback_history_updated_from_shared(shared: &Arc<SharedState>) {
    shared.events.event_flags.fetch_or(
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
) -> Result<(), AppError> {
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

fn mark_queue_entry_as_played_from_shared(
    data: &Arc<AppState>,
    shared_state: &Arc<SharedState>,
    entry_id: Option<i64>,
    current_path: &str,
) {
    let Some(entry_id) = entry_id else {
        return;
    };
    if let Err(e) =
        data.app_db
            .mark_queue_entry_status("active", entry_id, QueueEntryStatus::Played)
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

fn finish_active_session_on_natural_end(data: &Arc<AppState>) {
    let (snapshot, current_path, current_entry_id, shared_state) = {
        let player = data.player.lock();
        let shared = player.shared_state();
        let snapshot = build_runtime_snapshot(&player);
        let (current_path, file_path) = {
            let identity = shared.track_identity();
            (identity.current_path.clone(), identity.file_path.clone())
        };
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

    if let Some(session_id) = finish_ended_session(data, &snapshot)
        && let Some(ref path) = current_path
    {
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
    if data.playback.radio.active() {
        finish_active_session_on_natural_end(data);
        crate::application::playback::radio::advance_on_end(data);
        return;
    }
    if super::ab_loop::handle_natural_end(data) {
        return;
    }
    // Every completed lap ends its own listening record, even on repeat-one.
    if let Err(error) = super::listening::finish(data) {
        log::error!("Listening finalization failed: {error}");
    }
    let shared_state = {
        let player = data.player.lock();
        player.shared_state()
    };
    let repeat_mode = shared_state.repeat_mode();
    let current_path = shared_state.track_identity().path().map(str::to_owned);
    let current_entry_id = shared_state.current_queue_entry_id();

    if repeat_mode == RepeatMode::One
        && let Some(ref path) = current_path
    {
        log::info!("Repeat one restarting '{}'", path);
        let (ended, restart_result) = {
            let mut player = data.player.lock();
            let ended = build_runtime_snapshot(&player);
            (ended, player.seek(0.0).and_then(|_| player.play()))
        };
        if let Err(e) = restart_result {
            log::warn!(
                "Failed to restart repeat-one playback for '{}': {}",
                path,
                e
            );
            finish_active_session_on_natural_end(data);
        } else {
            // A repeat stays on the same queue entry. Do not mark it played or
            // publish a transport stop between laps.
            finish_ended_session(data, &ended);
            let mut raw = capture_player_state(&data.player.lock());
            raw.current_time = 0.0;
            let runtime = playback_runtime_snapshot(&raw);
            match data
                .app_db
                .start_playback_session(path, "playing", &runtime)
            {
                Ok(id) => activate_session(data, id, path, &enrich_player_state(data, raw)),
                Err(error) => log::warn!("Failed to start repeat-one session: {error}"),
            }
            emit_playback_event_from_shared(
                &shared_state,
                crate::player::EVENT_PLAYBACK_SEEKED | crate::player::EVENT_PLAYBACK_STARTED,
            );
        }
        return;
    }

    match data
        .app_db
        .peek_next_queue_entry("active", current_entry_id)
    {
        Ok(Some(entry)) => {
            finish_active_session_on_natural_end(data);
            if matches!(
                &entry.source,
                crate::app_database::QueueEntrySource::MediaServer { .. }
            ) {
                if let Err(error) = super::load::schedule_media_server_queue_load(
                    data,
                    entry,
                    current_entry_id,
                    PlayerState::Playing,
                    0.0,
                    true,
                ) {
                    log::warn!("Failed to schedule media-server natural-end playback: {error}");
                }
                return;
            }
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
                log::info!("Repeat all wrapping to queue entry {}", entry.entry_id);
                finish_active_session_on_natural_end(data);
                if matches!(
                    &entry.source,
                    crate::app_database::QueueEntrySource::MediaServer { .. }
                ) {
                    if let Err(error) = super::load::schedule_media_server_queue_load(
                        data,
                        entry,
                        None,
                        PlayerState::Playing,
                        0.0,
                        true,
                    ) {
                        log::warn!("Failed to schedule media-server repeat-all playback: {error}");
                    }
                    return;
                }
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

pub(super) fn finish_replaced_session(data: &Arc<AppState>) -> Result<(), AppError> {
    if let Some(id) = settle_active_session(data, "replaced")
        && let Err(error) = data.app_db.replace_playback_session(id)
    {
        log::warn!("Failed to close replaced playback session {id}: {error}");
    }
    super::listening::finish(data)?;
    Ok(())
}

fn settle_active_session(data: &Arc<AppState>, reason: &str) -> Option<i64> {
    let id = data.playback.active_session_id.lock().take()?;
    finish_ncm_scrobble_session(data, id, reason);
    super::lastfm_dispatch::finish(data, id);
    Some(id)
}

fn finish_ended_session(data: &Arc<AppState>, snapshot: &PlaybackRuntimeSnapshot) -> Option<i64> {
    let id = settle_active_session(data, "ended")?;
    if let Err(error) = data.app_db.finish_playback_session(id, "ended", snapshot) {
        log::warn!("Failed to close ended playback session {id}: {error}");
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{online::NcmScrobbleMode, test_support};
    use std::time::Duration;

    #[tokio::test]
    async fn repeat_one_settles_the_previous_scrobble_and_starts_a_fresh_lap() {
        let (data, root) = test_support::playback_test_state("repeat-scrobble");
        test_support::enable_test_scrobbling(&data, NcmScrobbleMode::Ncbl);
        let path = "repeat.wav";
        data.app_db
            .record_online_track_source(path, crate::TrackId::Ncm(83), None)
            .unwrap();
        let shared = &data.player_shared;
        shared.test_track_identity().current_path = Some(path.into());
        shared.set_repeat_mode(RepeatMode::One);
        shared.set_current_queue_entry_id(Some(12));
        shared.state.store(PlayerState::Playing);
        let raw = capture_player_state(&data.player.lock());
        let id = data
            .app_db
            .start_playback_session(path, "playing", &playback_runtime_snapshot(&raw))
            .unwrap();
        activate_session(&data, id, path, &enrich_player_state(&data, raw));
        crate::application::playback::ncm_scrobble::stop_ncm_scrobble_segment(&data, id);
        data.playback
            .ncm_scrobble
            .lock()
            .sessions
            .get_mut(&id)
            .unwrap()
            .accumulated = Duration::from_secs(26);
        test_support::stage_ready_gapless_preload(shared, "next.wav", 13);
        test_support::render_across_track_end(shared);
        assert_eq!(shared.state.load(), PlayerState::Stopped);
        assert_eq!(shared.events.playback_end_count.load(Ordering::Acquire), 1);
        assert!(!shared.preload_swap_claimed());
        handle_natural_playback_end(&data);
        data.playback.ncm_scrobble_jobs.drain().await.unwrap();
        let next = data.playback.active_session_id.lock().unwrap();
        assert_ne!(next, id);
        assert_eq!(shared.current_queue_entry_id(), Some(12));
        let sessions = data.app_db.recent_playback_sessions(2).unwrap();
        assert_eq!(sessions[0].session_id, next);
        assert_eq!(sessions[0].position_secs, Some(0.0));
        assert_eq!(sessions[1].status, "ended");
        {
            let state = data.playback.ncm_scrobble.lock();
            assert_eq!(state.reports, [(NcmScrobbleMode::Ncbl, 83, Some(26))]);
            assert_eq!(state.sessions.len(), 1);
            assert_eq!(state.sessions[&next].accumulated, Duration::ZERO);
        }
        drop(data);
        std::fs::remove_dir_all(root).unwrap();
    }
}

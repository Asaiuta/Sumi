//! Sole engine-event reader and playback side effects, independent of subscribers.
use super::default_output_monitor::{self, DefaultOutputChange};
use super::state_view::{capture_player_state, enrich_player_state};
use super::{AppError, state::AppState};
use super::{changes::Domain, messages::Event};
use crate::player::{
    EVENT_LOAD_COMPLETE, EVENT_LOAD_ERROR, EVENT_NEEDS_PRELOAD_RESET, EVENT_PLAYBACK_ENDED,
    EVENT_PLAYBACK_HISTORY_UPDATED, EVENT_PLAYBACK_PAUSED, EVENT_PLAYBACK_SEEKED,
    EVENT_PLAYBACK_STARTED, EVENT_PLAYBACK_STOPPED, EVENT_PRELOAD_FAILED, EVENT_QUEUE_UPDATED,
    EVENT_TRACK_CHANGED, EVENT_TRANSPORT_INVALIDATED,
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::time::interval;
const ENGINE_TICK_INTERVAL_MS: u64 = 50;
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn spawn_engine_event_bridge(state: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    spawn_engine_event_bridge_with_default_output_changes(
        state,
        Some(default_output_monitor::start()),
    )
}

#[cfg(test)]
fn spawn_engine_event_bridge_without_device_monitor(
    state: &Arc<AppState>,
) -> tokio::task::JoinHandle<()> {
    spawn_engine_event_bridge_with_default_output_changes(state, None)
}

fn spawn_engine_event_bridge_with_default_output_changes(
    state: &Arc<AppState>,
    default_output_changes: Option<tokio::sync::mpsc::Receiver<DefaultOutputChange>>,
) -> tokio::task::JoinHandle<()> {
    let weak_state = Arc::downgrade(state);
    let cancel = state.closing.clone();
    let shared_state = Arc::clone(&state.player_shared);
    let mut settings_rx = state.audio_settings.subscribe();
    tokio::spawn(async move {
        let mut timer = interval(Duration::from_millis(ENGINE_TICK_INTERVAL_MS));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut position_ticks = 0_u32;
        let mut default_output_changes = default_output_changes;
        let mut default_output_monitor_active = default_output_changes.is_some();
        loop {
            let default_output_change = tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                changed = settings_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let Some(state) = weak_state.upgrade() else { break };
                    let snapshot = settings_rx.borrow_and_update().clone();
                    state.changes.publish_event( Event::SettingsChanged(Arc::new(snapshot)));
                    continue;
                }
                _ = timer.tick() => None,
                change = async {
                    default_output_changes
                        .as_mut()
                        .expect("active default-output monitor has a receiver")
                        .recv()
                        .await
                }, if default_output_monitor_active => {
                    if change.is_none() {
                        default_output_monitor_active = false;
                    }
                    change
                }
            };
            let Some(state) = weak_state.upgrade() else {
                break;
            };
            let data = state;
            let mut events = shared_state.events.event_flags.swap(0, Ordering::AcqRel);
            // The callback cannot wake this worker. Fold its effective
            // playback-control changes into the same readback invalidation as
            // output startup/teardown; the bit is not an output event.
            if shared_state.stretch.take_changed() {
                events |= EVENT_TRANSPORT_INVALIDATED;
            }
            if events != 0 {
                handle_control_events(&data, &shared_state, events).await;
            }
            if let Some(change) = default_output_change {
                handle_default_output_change(&data, change).await;
            }
            if matches!(
                shared_state.state.load(),
                crate::player::PlayerState::Playing
            ) {
                position_ticks += 1;
                if position_ticks >= 20 {
                    position_ticks = 0;
                    data.changes.publish_event(Event::Position {
                        position: shared_state.current_time_secs(),
                        timestamp: now_millis(),
                    });
                }
            } else {
                position_ticks = 0;
            }
        }
    })
}

async fn handle_default_output_change(data: &Arc<AppState>, change: DefaultOutputChange) {
    let owned = Arc::clone(data);
    match data.control.submit(move || {
        let Some(plan) = owned.audio_settings.plan_default_output_change(
            change.previous_stable_id.as_deref(),
            change.current_stable_id.as_deref(),
        ) else {
            return Ok(());
        };

        if plan.pause_before_switch {
            let mut player = owned.player.lock();
            if let Err(error) = player.pause_for_output_switch(plan.pause_before_switch) {
                log::warn!("Could not pause before following the default output: {error}");
            }
        }

        if let Some(patch) = plan.volume_update
            && let Err(error) = owned
                .audio_settings
                .commit(&owned.player, patch, None, None)
        {
            log::warn!("Could not update remembered output volume: {error}");
        }

        if let Err(error) = owned.player.lock().reinitialize_output() {
            log::warn!("Could not queue default output reinitialization: {error}");
        }
        Ok::<(), AppError>(())
    }) {
        Ok(ticket) => {
            if let Err(error) = ticket.result().await {
                log::warn!("Default output change handling failed: {error}");
            }
        }
        Err(error) => log::warn!("Could not schedule default output change: {error}"),
    }
}

async fn handle_control_events(
    data: &Arc<AppState>,
    shared_state: &Arc<crate::player::SharedState>,
    events: u32,
) {
    // Output startup/teardown and effective playback-control changes can finish
    // after their command events. Invalidate readback without inventing a
    // transport action or clock tick.
    if events & EVENT_TRANSPORT_INVALIDATED != 0 {
        data.changes.publish(&[Domain::Transport]);
    }
    let mut payloads = Vec::new();
    let timestamp = now_millis();

    if events & EVENT_LOAD_COMPLETE != 0 && events & EVENT_LOAD_ERROR == 0 {
        payloads.push(handle_load_complete_event(data, shared_state).await);
    }

    if events & EVENT_LOAD_ERROR != 0
        && let Some(error) = shared_state.loading.load_error.read().clone()
    {
        if super::playback::queue_source::refresh_failed_queue_source(data, shared_state) {
            data.changes.publish(&[Domain::Transport]);
        } else {
            payloads.push(Event::LoadError(error));
        }
    }

    if events & EVENT_PRELOAD_FAILED != 0 {
        super::playback::queue_preload::handle_preload_failures(data, shared_state).await;
    }

    if events & EVENT_TRACK_CHANGED != 0 {
        payloads.push(handle_track_changed_event(data, shared_state).await);
    }

    if events & EVENT_QUEUE_UPDATED != 0 {
        payloads.push(Event::QueueUpdated);
    }

    if events & (EVENT_TRACK_CHANGED | EVENT_LOAD_COMPLETE | EVENT_PLAYBACK_STOPPED) != 0 {
        super::playback::ab_loop::reconcile(data);
    }

    let transport_flags = EVENT_PLAYBACK_STARTED
        | EVENT_PLAYBACK_PAUSED
        | EVENT_PLAYBACK_STOPPED
        | EVENT_PLAYBACK_ENDED;
    if events & transport_flags != 0 {
        // Flags coalesce and carry no ordering. A pause followed by play within
        // one bridge tick must publish the final state, not a fabricated history
        // whose fixed flag order can leave subscribers paused indefinitely.
        let position = shared_state.current_time_secs();
        payloads.push(match shared_state.state.load() {
            crate::player::PlayerState::Playing => Event::Play {
                position,
                timestamp,
            },
            crate::player::PlayerState::Paused => Event::Pause {
                position,
                timestamp,
            },
            crate::player::PlayerState::Stopped if events & EVENT_PLAYBACK_ENDED != 0 => {
                Event::PlaybackEnded(position)
            }
            crate::player::PlayerState::Stopped => Event::Stop {
                position,
                timestamp,
            },
        });
    }

    if events & EVENT_PLAYBACK_SEEKED != 0 {
        payloads.push(Event::Seek {
            position: shared_state.current_time_secs(),
            timestamp,
            revision: shared_state
                .diagnostics
                .seek_revision
                .load(Ordering::Acquire),
        });
    }

    if events & EVENT_PLAYBACK_HISTORY_UPDATED != 0 {
        payloads.push(Event::HistoryUpdated(timestamp));
    }

    if events & EVENT_NEEDS_PRELOAD_RESET != 0 {
        payloads.push(Event::PreloadReset);
    }

    for payload in payloads {
        data.changes.publish_event(payload);
    }
}

async fn handle_load_complete_event(
    data: &Arc<AppState>,
    shared_state: &Arc<crate::player::SharedState>,
) -> Event {
    let error = shared_state.loading.load_error.read().clone();
    let file_path = shared_state.track_identity().file_path.clone();
    if error.is_none() {
        persist_current_runtime_metadata(data, shared_state, file_path.as_deref(), true).await;
    }

    if let Some(error) = error {
        Event::LoadError(error)
    } else {
        Event::LoadComplete {
            file_path,
            duration: shared_state.duration_secs(),
        }
    }
}

async fn handle_track_changed_event(
    data: &Arc<AppState>,
    shared_state: &Arc<crate::player::SharedState>,
) -> Event {
    let gapless = apply_gapless_swap_side_effects(data, shared_state).await;

    let file_path = shared_state.track_identity().current_path.clone();
    persist_current_runtime_metadata(data, shared_state, file_path.as_deref(), gapless).await;
    let raw_state = {
        let player = data.player.lock();
        capture_player_state(&player)
    };
    let state = enrich_player_state(data, raw_state);
    Event::TrackChanged(Arc::new(state))
}

async fn apply_gapless_swap_side_effects(
    data: &Arc<AppState>,
    shared_state: &Arc<crate::player::SharedState>,
) -> bool {
    let load_generation = shared_state.loading.load_generation.load(Ordering::Acquire);
    let Some(preload_generation) = shared_state.gapless_swap_generation() else {
        return false;
    };
    let mut owner_receipt = shared_state.subscribe_gapless_owner_receipt();
    loop {
        match shared_state.gapless_completion(load_generation, preload_generation) {
            crate::player::GaplessCompletion::Activated => break,
            crate::player::GaplessCompletion::Abandoned
            | crate::player::GaplessCompletion::Stale => {
                return false;
            }
            crate::player::GaplessCompletion::Pending => {}
        }
        tokio::select! {
            biased;
            _ = data.closing.cancelled() => return false,
            changed = owner_receipt.changed() => {
                if changed.is_err() {
                    return false;
                }
            }
        }
    }

    let owned = data.clone();
    let shared = shared_state.clone();
    let work = data
        .control
        .submit_wait(move || {
            super::playback::load::publish_gapless_swap_for_playback(
                &owned,
                &shared,
                load_generation,
                preload_generation,
                None,
            )
            .map(|result| result != super::playback::load::GaplessPublication::NotReady)
        })
        .await;
    let result = match work {
        Ok(ticket) => ticket.result().await,
        Err(error) => Err(error),
    };
    match result {
        Ok(applied) => applied,
        Err(error) => {
            data.event_failure.lock().get_or_insert(error);
            false
        }
    }
}

/// The sole event reader dispatches metadata and persistence in order. Work is
/// tracked until its blocking closure exits; shutdown waits for accepted effects.
async fn persist_current_runtime_metadata(
    data: &Arc<AppState>,
    shared_state: &Arc<crate::player::SharedState>,
    path: Option<&str>,
    enrich_lofty: bool,
) {
    let Some(path) = path else {
        return;
    };
    let Some(captured) = shared_state.capture_track_metadata(path) else {
        return;
    };
    let path = path.to_owned();
    let owned = data.clone();
    let shared = shared_state.clone();
    run_event_job(data, move || {
        let mut metadata = captured.metadata;
        let mut metadata_is_current = true;
        if enrich_lofty {
            match crate::metadata::extract_lofty_metadata(&path) {
                Ok(Some(lofty)) => {
                    crate::metadata::merge_lofty_into(&mut metadata, &lofty);
                    metadata_is_current = shared.publish_enriched_metadata(
                        captured.generation,
                        captured.entry_id,
                        &path,
                        metadata.clone(),
                    );
                }
                Ok(None) => {}
                Err(error) => log::warn!("Lofty enrichment failed for '{path}': {error}"),
            }
        }
        let result = owned
            .app_db
            .record_media_metadata(
                &path,
                &metadata,
                Some(captured.duration_secs),
                Some(captured.sample_rate),
                Some(captured.channels),
            )
            .map_err(AppError::Database);
        if metadata_is_current {
            super::playback::lastfm_dispatch::apply_resolved_metadata(
                &owned,
                &shared,
                captured.generation,
                captured.entry_id,
                &path,
                &metadata,
                captured.duration_secs,
            );
        }
        result
    })
    .await;
}

async fn run_event_job<T: Send + 'static>(
    data: &Arc<AppState>,
    work: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) {
    let result = match data.event_jobs.submit_wait(work).await {
        Ok(ticket) => ticket.result().await,
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        log::error!("Engine event persistence failed: {error}");
        data.event_failure.lock().get_or_insert(error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::QueueEntryStatus;

    fn finish_test_gapless_owner_install(shared: &crate::player::SharedState, token: u64) {
        let (generation, phase) = shared.preload_claim_snapshot();
        assert_eq!(generation, token);
        if matches!(
            phase,
            crate::player::PreloadClaimPhase::Staged | crate::player::PreloadClaimPhase::Armed
        ) {
            assert!(shared.publish_pending_preload_owner(token));
        }
        let (_, phase) = shared.preload_claim_snapshot();
        if matches!(
            phase,
            crate::player::PreloadClaimPhase::Published
                | crate::player::PreloadClaimPhase::PublishedArmed
        ) {
            let manual = shared.claim_preload_for_activation(token).unwrap();
            assert!(shared.mark_preload_swapped(token, manual));
        } else if matches!(
            phase,
            crate::player::PreloadClaimPhase::ClaimedNatural
                | crate::player::PreloadClaimPhase::ClaimedManual
        ) {
            assert!(shared.mark_preload_swapped(
                token,
                phase == crate::player::PreloadClaimPhase::ClaimedManual
            ));
        }
        assert!(shared.mark_preload_installed(token).is_some());
        shared.publish_gapless_owner_receipt();
    }

    #[tokio::test]
    async fn progress_clock_advances_without_receivers_and_late_subscriber_gets_positions() {
        let root =
            std::env::temp_dir().join(format!("sumi-position-bridge-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let shared = Arc::clone(&state.player_shared);
        shared.sample_rate.store(48_000, Ordering::Relaxed);
        shared.total_frames.store(480_000, Ordering::Relaxed);
        shared.state.store(crate::player::PlayerState::Playing);
        let mut revisions = state.changes.subscribe();
        assert_eq!(state.changes.event_receiver_count(), 0);
        let bridge = spawn_engine_event_bridge_without_device_monitor(&state);
        let next = tokio::time::timeout(Duration::from_secs(3), revisions.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(next.clock > revisions.initial.clock);
        assert_eq!(next.transport, revisions.initial.transport);
        let mut events = state.changes.subscribe_events();
        let position = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(Event::Position { position, .. }) = events.recv().await {
                    break position;
                }
            }
        })
        .await
        .unwrap();
        assert!(position.is_finite());
        state.closing.cancel();
        bridge.await.unwrap();
        drop(events);
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn queued_gapless_publication_retains_metadata_and_rejects_replaced_load() {
        let root =
            std::env::temp_dir().join(format!("sumi-gapless-publish-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let shared = Arc::clone(&state.player_shared);
        let token = shared
            .begin_preload("promoted.wav".into(), Some(7))
            .unwrap();
        finish_test_gapless_owner_install(&shared, token);
        let (release, wait) = std::sync::mpsc::channel();
        let blocker = state
            .control
            .submit(move || {
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        let mut publication = Box::pin(apply_gapless_swap_side_effects(&state, &shared));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut publication)
                .await
                .is_err()
        );
        assert!(shared.gapless_swap_pending());
        assert!(
            shared
                .begin_preload("following.wav".into(), Some(8))
                .is_err()
        );
        // A replacement load invalidates the queued completion before control resumes.
        shared
            .loading
            .load_generation
            .fetch_add(1, Ordering::AcqRel);
        state.player.lock().cancel_preload();
        shared.test_track_identity().current_path = Some("replacement.wav".into());
        release.send(()).unwrap();
        blocker.result().await.unwrap();
        assert!(!publication.as_mut().await);
        drop(publication);
        assert_eq!(
            shared.track_identity().current_path.as_deref(),
            Some("replacement.wav")
        );
        assert!(state.event_failure.lock().is_none());
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn cancel_after_callback_swap_still_publishes_the_promoted_track() {
        use crate::application::test_support::{
            STAGED_NEXT_SAMPLE, render_across_track_end, stage_ready_gapless_preload,
        };
        let root =
            std::env::temp_dir().join(format!("sumi-gapless-cancel-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        state
            .app_db
            .replace_queue_entries("active", &["first.wav".into(), "second.wav".into()])
            .unwrap();
        let entries = state.app_db.list_queue_entries("active").unwrap();
        let shared = Arc::clone(&state.player_shared);
        shared.test_track_identity().current_path = Some("first.wav".into());
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        stage_ready_gapless_preload(&shared, "second.wav", entries[1].entry_id);

        // The callback crosses the boundary and swaps the staged track in.
        let output = render_across_track_end(&shared);
        assert!(
            output[4..]
                .iter()
                .all(|sample| (*sample - STAGED_NEXT_SAMPLE).abs() < 0.001),
            "fixture: the second track must be audible, got {output:?}"
        );
        let token = shared.gapless_swap_generation().unwrap();
        finish_test_gapless_owner_install(&shared, token);
        // A control-side cancel lands before the bridge publishes the swap.
        state.player.lock().cancel_preload();
        apply_gapless_swap_side_effects(&state, &shared).await;

        assert_eq!(
            shared.track_identity().current_path.as_deref(),
            Some("second.wav"),
            "audio moved to the next track but its path was never published"
        );
        assert_eq!(shared.current_queue_entry_id(), Some(entries[1].entry_id));
        assert!(state.event_failure.lock().is_none());
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn track_change_without_a_swap_leaves_the_staged_preload_swappable() {
        use crate::application::test_support::{
            STAGED_NEXT_SAMPLE, render_across_track_end, stage_ready_gapless_preload,
        };
        let root =
            std::env::temp_dir().join(format!("sumi-gapless-no-swap-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let shared = Arc::clone(&state.player_shared);
        shared.test_track_identity().current_path = Some("first.wav".into());
        stage_ready_gapless_preload(&shared, "second.wav", 2);

        // Every completed load raises a track change too. On a track shorter
        // than the preload window its handler runs after the successor is staged.
        assert!(!apply_gapless_swap_side_effects(&state, &shared).await);

        let output = render_across_track_end(&shared);
        assert!(
            output[4..]
                .iter()
                .all(|sample| (*sample - STAGED_NEXT_SAMPLE).abs() < 0.001),
            "a track change that swapped nothing withdrew the staged preload: {output:?}"
        );
        assert_eq!(
            shared.track_identity().current_path.as_deref(),
            Some("first.wav")
        );
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn gapless_scrobbles_each_occurrence_once_across_natural_and_manual_swaps() {
        use crate::application::{online::NcmScrobbleMode, playback, test_support};
        use crate::player::PlayerState;
        for mode in NcmScrobbleMode::ALL {
            let (state, root) = test_support::playback_test_state("gapless-scrobble");
            test_support::enable_test_scrobbling(&state, mode);
            let paths = [
                "first.wav".to_owned(),
                "second.wav".to_owned(),
                "first.wav".to_owned(),
            ];
            state
                .app_db
                .replace_queue_entries("active", &paths)
                .unwrap();
            for (path, id) in paths.iter().zip([11, 22]) {
                state
                    .app_db
                    .record_online_track_source(path, crate::TrackId::Ncm(id), None)
                    .unwrap();
            }
            let shared = &state.player_shared;
            shared.state.store(PlayerState::Playing);
            shared.sample_rate.store(44100, Ordering::Release);
            let entries = state.app_db.list_queue_entries("active").unwrap();
            for (i, entry) in entries.iter().enumerate() {
                shared
                    .total_frames
                    .store((180 + i as u64) * 44100, Ordering::Release);
                let token = shared
                    .begin_preload(paths[i].clone(), Some(entry.entry_id))
                    .unwrap();
                if i == 2 {
                    assert!(shared.arm_manual_promote(token));
                }
                finish_test_gapless_owner_install(shared, token);
                assert!(apply_gapless_swap_side_effects(&state, shared).await);
                let id = state.playback.active_session_id.lock().unwrap();
                let sessions = state.app_db.recent_playback_sessions(8).unwrap();
                assert_eq!(sessions.len(), i + 1);
                assert_eq!(sessions[0].source_path, paths[i]);
                for (j, session) in sessions.iter().rev().enumerate() {
                    assert_eq!(session.duration_secs, Some(180.0 + j as f64));
                    assert_eq!(session.ended_at_epoch_secs.is_some(), j < i);
                }
                assert_eq!(
                    playback::load::publish_gapless_swap_for_playback(
                        &state, shared, 0, token, None
                    )
                    .unwrap(),
                    playback::load::GaplessPublication::AlreadyCommitted
                );
                assert_eq!(*state.playback.active_session_id.lock(), Some(id));
                playback::ncm_scrobble::stop_ncm_scrobble_segment(&state, id);
                let mut scrobbles = state.playback.ncm_scrobble.lock();
                assert_eq!(scrobbles.sessions.len(), 1);
                let session = scrobbles.sessions.get_mut(&id).unwrap();
                assert!(session.started);
                assert_eq!(session.song_id, [11, 22, 11][i]);
                session.accumulated = Duration::from_secs([31, 42, 53][i]);
            }
            playback::apply_transport(&state, playback::Transport::Stop).unwrap();
            state.playback.ncm_scrobble_jobs.drain().await.unwrap();
            let mut reports = state.playback.ncm_scrobble.lock().reports.clone();
            let mut expected = vec![
                (mode, 11, Some(31)),
                (mode, 22, Some(42)),
                (mode, 11, Some(53)),
            ];
            if mode == NcmScrobbleMode::Legacy {
                expected.extend([(mode, 11, None), (mode, 22, None), (mode, 11, None)]);
            }
            reports.sort_by_key(|r| (r.1, r.2));
            expected.sort_by_key(|r| (r.1, r.2));
            assert_eq!(reports, expected);
            assert!(
                state
                    .app_db
                    .latest_open_playback_session()
                    .unwrap()
                    .is_none()
            );
            drop(state);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[tokio::test]
    async fn gapless_commit_uses_queue_occurrence_and_is_consumed_once_without_subscribers() {
        let root =
            std::env::temp_dir().join(format!("sumi-gapless-identity-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let path = root.join("same.wav").to_string_lossy().into_owned();
        state
            .app_db
            .replace_queue_entries("active", &[path.clone(), path.clone()])
            .unwrap();
        let entries = state.app_db.list_queue_entries("active").unwrap();
        let shared = Arc::clone(&state.player_shared);
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        let token = shared
            .begin_preload(path.clone(), Some(entries[1].entry_id))
            .unwrap();
        shared
            .pending_metadata
            .write()
            .replace(crate::decoder::TrackMetadata {
                title: Some("Second occurrence".into()),
                ..Default::default()
            });
        finish_test_gapless_owner_install(&shared, token);
        assert_eq!(state.changes.event_receiver_count(), 0);
        assert!(apply_gapless_swap_side_effects(&state, &shared).await);
        assert_eq!(
            super::super::playback::load::publish_gapless_swap_for_playback(
                &state, &shared, 0, token, None,
            )
            .unwrap(),
            super::super::playback::load::GaplessPublication::AlreadyCommitted,
        );
        assert_eq!(shared.current_queue_entry_id(), Some(entries[1].entry_id));
        assert_eq!(
            shared.track_identity().current_path.as_deref(),
            Some(path.as_str())
        );
        assert_eq!(
            shared.track_identity().metadata.title.as_deref(),
            Some("Second occurrence")
        );
        let saved = state.app_db.list_queue_entries("active").unwrap();
        assert_eq!(saved[0].status, QueueEntryStatus::Played);
        assert_eq!(saved[1].status, QueueEntryStatus::Playing);
        assert_eq!(
            state
                .app_db
                .get_queue_snapshot()
                .unwrap()
                .unwrap()
                .current_entry_id,
            Some(entries[1].entry_id)
        );
        assert!(
            shared
                .begin_preload("following.wav".into(), Some(8))
                .is_ok()
        );
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn output_changes_after_transport_events_refresh_only_transport_and_snapshot() {
        use crate::application::changes::Revisions;
        use crate::player::{OutputInfo, PlayerState};
        let root =
            std::env::temp_dir().join(format!("sumi-output-events-{}", rand::random::<u64>()));
        let data = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let shared = Arc::clone(&data.player_shared);
        assert!(capture_player_state(&data.player.lock()).output.is_none());
        // Source/configuration and quantizer values must never fabricate an endpoint.
        shared.sample_rate.store(192_000, Ordering::Relaxed);
        shared.channels.store(6, Ordering::Relaxed);
        shared.device_id.store(7, Ordering::Relaxed);
        shared.exclusive_mode.store(true, Ordering::Relaxed);
        shared
            .output_runtime
            .output_bits
            .store(16, Ordering::Relaxed);
        assert!(capture_player_state(&data.player.lock()).output.is_none());
        let mut events = data.changes.subscribe_events();
        shared.state.store(PlayerState::Playing);
        handle_control_events(&data, &shared, EVENT_PLAYBACK_STARTED).await;
        assert!(matches!(events.try_recv().unwrap(), Event::Play { .. }));
        let mut revisions = data.changes.subscribe();
        let before_start = revisions.initial;
        let accepted = OutputInfo {
            device_name: "Actual default endpoint".to_string(),
            sample_rate: 48_000,
            channels: 2,
            sample_format: "32 位浮点".to_string(),
            bits_per_sample: 32,
            exclusive_mode: false,
        };
        shared.publish_output(Some(accepted.clone()));
        handle_control_events(
            &data,
            &shared,
            shared.events.event_flags.swap(0, Ordering::AcqRel),
        )
        .await;
        let started = tokio::time::timeout(Duration::from_secs(1), revisions.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            started,
            Revisions {
                sequence: before_start.sequence + 1,
                transport: before_start.sequence + 1,
                ..before_start
            }
        );
        assert_eq!(
            capture_player_state(&data.player.lock()).output,
            Some(accepted.clone())
        );
        assert!(events.try_recv().is_err());

        shared.state.store(PlayerState::Stopped);
        handle_control_events(&data, &shared, EVENT_PLAYBACK_STOPPED).await;
        assert!(matches!(events.try_recv().unwrap(), Event::Stop { .. }));
        let stopped = tokio::time::timeout(Duration::from_secs(1), revisions.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            capture_player_state(&data.player.lock()).output,
            Some(accepted)
        );
        shared.clear_active_output_stream();
        handle_control_events(
            &data,
            &shared,
            shared.events.event_flags.swap(0, Ordering::AcqRel),
        )
        .await;
        let cleared = tokio::time::timeout(Duration::from_secs(1), revisions.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            cleared,
            Revisions {
                sequence: stopped.sequence + 1,
                transport: stopped.sequence + 1,
                ..stopped
            }
        );
        assert!(capture_player_state(&data.player.lock()).output.is_none());
        assert!(events.try_recv().is_err());
        drop(data);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn coalesced_transport_flags_publish_only_the_final_state_to_every_subscriber() {
        use crate::player::PlayerState;
        let root = std::env::temp_dir().join(format!("sumi-event-order-{}", rand::random::<u64>()));
        let data = crate::application::test_support::test_app_state_for_analysis(&root, 30, 1);
        let shared = Arc::clone(&data.player_shared);
        let mut first = data.changes.subscribe_events();
        let mut second = data.changes.subscribe_events();
        let flags = EVENT_QUEUE_UPDATED
            | EVENT_PLAYBACK_STARTED
            | EVENT_PLAYBACK_PAUSED
            | EVENT_PLAYBACK_STOPPED;
        for final_state in [
            PlayerState::Playing,
            PlayerState::Paused,
            PlayerState::Stopped,
        ] {
            shared.state.store(final_state);
            handle_control_events(&data, &shared, flags).await;
            for receiver in [&mut first, &mut second] {
                assert!(matches!(receiver.try_recv().unwrap(), Event::QueueUpdated));
                let event = receiver.try_recv().unwrap();
                assert!(matches!(
                    (final_state, event),
                    (PlayerState::Playing, Event::Play { .. })
                        | (PlayerState::Paused, Event::Pause { .. })
                        | (PlayerState::Stopped, Event::Stop { .. })
                ));
                assert!(receiver.try_recv().is_err());
            }
        }
        // Natural end followed by a newer play cannot publish an obsolete end.
        shared.state.store(PlayerState::Playing);
        handle_control_events(
            &data,
            &shared,
            EVENT_PLAYBACK_ENDED | EVENT_PLAYBACK_STARTED,
        )
        .await;
        assert!(matches!(first.try_recv().unwrap(), Event::Play { .. }));
        assert!(first.try_recv().is_err());
        shared.state.store(PlayerState::Stopped);
        handle_control_events(&data, &shared, EVENT_PLAYBACK_ENDED).await;
        assert!(matches!(first.try_recv().unwrap(), Event::PlaybackEnded(_)));
        drop(data);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn coordinator_broadcasts_settings_to_every_subscriber() {
        let root =
            std::env::temp_dir().join(format!("sumi-settings-fanout-{}", rand::random::<u64>()));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let mut first = state.changes.subscribe_events();
        let mut second = state.changes.subscribe_events();
        let coordinator = spawn_engine_event_bridge(&state);
        {
            let mut player = state.player.lock();
            state
                .audio_settings
                .preview_volume(&mut player, "ws-preview", 1, 0.2)
                .unwrap();
        }
        let preview = tokio::time::timeout(Duration::from_secs(2), first.recv())
            .await
            .unwrap()
            .unwrap();
        let Event::SettingsChanged(preview) = preview else {
            panic!("expected settings snapshot");
        };
        assert!(preview.has_active_preview);
        let Event::SettingsChanged(other) = second.recv().await.unwrap() else {
            panic!("expected fanout");
        };
        assert!(Arc::ptr_eq(&preview, &other));
        {
            let mut player = state.player.lock();
            state
                .audio_settings
                .cancel_preview(&mut player, "ws-preview")
                .unwrap();
        }
        let cancelled = tokio::time::timeout(Duration::from_secs(2), first.recv())
            .await
            .unwrap()
            .unwrap();
        let Event::SettingsChanged(cancelled) = cancelled else {
            panic!("expected settings snapshot");
        };
        assert!(!cancelled.has_active_preview);
        assert!(cancelled.state_revision > preview.state_revision);
        let Event::SettingsChanged(other) = second.recv().await.unwrap() else {
            panic!("expected fanout");
        };
        assert!(Arc::ptr_eq(&cancelled, &other));
        coordinator.abort();
        let _ = coordinator.await;
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn engine_metadata_persists_without_subscribers_before_bridge_close() {
        let root = std::env::temp_dir().join(format!(
            "sumi-events-no-subscriber-{}",
            rand::random::<u64>()
        ));
        let state = crate::application::test_support::test_app_state_for_analysis(&root, 1, 1);
        let shared = Arc::clone(&state.player_shared);
        let path = root
            .join("local-fixture.wav")
            .to_string_lossy()
            .into_owned();
        shared.test_track_identity().file_path = Some(path.clone());
        shared.test_track_identity().current_path = Some(path.clone());
        shared.test_track_identity().metadata.title = Some("Owned event fixture".into());
        shared.total_frames.store(48_000, Ordering::Release);
        shared.sample_rate.store(48_000, Ordering::Release);
        assert_eq!(state.changes.event_receiver_count(), 0);
        let bridge = spawn_engine_event_bridge_without_device_monitor(&state);
        shared
            .events
            .event_flags
            .fetch_or(EVENT_LOAD_COMPLETE, Ordering::Release);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if state
                    .app_db
                    .media_metadata_for_path(&path)
                    .unwrap()
                    .is_some()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        state.closing.cancel();
        bridge.await.unwrap();
        assert!(state.event_failure.lock().is_none());
        assert_eq!(state.changes.event_receiver_count(), 0);
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }
}

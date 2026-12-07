use super::*;
use crate::app_database::QueueEntryStatus;
use crate::application::playback::lifecycle;
use crate::application::test_support::{stage_ready_gapless_preload, test_app_state_for_analysis};
use std::path::PathBuf;

struct Fixture {
    state: Option<Arc<AppState>>,
    directory: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("sumi-ab-api-{}", rand::random::<u64>()));
        let state = test_app_state_for_analysis(&directory, 30, 1);
        let shared = std::sync::Arc::clone(&state.player_shared);
        shared.sample_rate.store(8_000, Ordering::Release);
        shared.channels.store(1, Ordering::Release);
        shared.total_frames.store(8_000 * 60, Ordering::Release);
        crate::player::bench_support::install_pcm_window_for_bench(
            &shared,
            &vec![0.0; 8_000 * 60],
            1,
            8_000,
        );
        shared.test_track_identity().file_path = Some("ab-fixture.wav".into());
        shared.test_track_identity().current_path = Some("ab-fixture.wav".into());
        shared.state.store(PlayerState::Playing);
        Self {
            state: Some(state),
            directory,
        }
    }

    fn state(&self) -> &Arc<AppState> {
        self.state.as_ref().unwrap()
    }

    fn services(&self) -> AppServices {
        AppServices::from_state(self.state())
    }

    fn generation(&self) -> u64 {
        self.state().player.lock().ab_loop_snapshot().generation
    }

    fn update(&self, action: AbLoopAction) -> PlaybackSnapshot {
        self.services()
            .playback()
            .update_ab_loop(self.generation(), action)
            .unwrap()
            .blocking_result()
            .unwrap()
    }

    fn enable(&self) {
        self.update(AbLoopAction::SetA(2.0));
        self.update(AbLoopAction::SetB(6.0));
        self.update(AbLoopAction::SetEnabled(true));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(state) = self.state.take() {
            state.closing.cancel();
            state.control.drain().unwrap();
            drop(state);
        }
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

#[test]
fn ab_capture_uses_ordered_position_and_rejects_late_track_edits() {
    let fixture = Fixture::new();
    let state = fixture.state();
    let shared = std::sync::Arc::clone(&state.player_shared);
    let playback = fixture.services().playback();
    let generation = fixture.generation();
    let (release, wait) = std::sync::mpsc::channel();
    let held = state
        .control
        .submit(move || {
            wait.recv().unwrap();
            Ok(())
        })
        .unwrap();
    let capture = playback
        .update_ab_loop(generation, AbLoopAction::CaptureA)
        .unwrap();
    shared
        .playback_clock
        .callback
        .position_frames
        .store(24_000, Ordering::Release);
    release.send(()).unwrap();
    held.blocking_result().unwrap();
    assert_eq!(capture.blocking_result().unwrap().ab_loop.a, Some(3.0));

    shared
        .loading
        .load_generation
        .fetch_add(1, Ordering::AcqRel);
    assert!(matches!(
        playback
            .update_ab_loop(generation, AbLoopAction::SetB(6.0))
            .unwrap()
            .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    let snapshot = playback.snapshot().unwrap().blocking_result().unwrap();
    assert!(!snapshot.ab_loop.enabled);
    assert!(snapshot.ab_loop.a.is_none());
    assert_ne!(snapshot.ab_loop.generation, generation);
}

#[test]
fn ab_single_point_clear_disables_atomically_and_preserves_the_other_point() {
    let fixture = Fixture::new();
    for (action, expected_a, expected_b) in [
        (AbLoopAction::ClearA, None, Some(6.0)),
        (AbLoopAction::ClearB, Some(2.0), None),
    ] {
        fixture.enable();
        let generation = fixture.generation();
        let cleared = fixture.update(action).ab_loop;
        assert_eq!(cleared.generation, generation);
        assert_eq!(cleared.a, expected_a);
        assert_eq!(cleared.b, expected_b);
        assert!(!cleared.enabled);
        assert_eq!(cleared.mode, AbLoopMode::Inactive);
        assert!(fixture.state().player.lock().can_preload_next_track());
    }
}

#[test]
fn ab_seek_admission_does_not_write_history_sessions_or_transport_intent() {
    let fixture = Fixture::new();
    fixture.enable();
    let state = fixture.state();
    let shared = std::sync::Arc::clone(&state.player_shared);
    let runtime = state_view::build_runtime_snapshot(&state.player.lock());
    let session = state
        .app_db
        .start_playback_session("ab-fixture.wav", "playing", &runtime)
        .unwrap();
    *state.playback.active_session_id.lock() = Some(session);
    let sessions_before =
        serde_json::to_value(state.app_db.recent_playback_sessions(10).unwrap()).unwrap();
    let intent = state.playback.intent.load(Ordering::Acquire);
    let revision = shared.diagnostics.seek_revision.load(Ordering::Acquire);
    for tick in 0..3 {
        shared
            .playback_clock
            .callback
            .position_frames
            .store(48_000, Ordering::Release);
        assert!(supervise_tick(
            state,
            Instant::now() + Duration::from_millis(tick * 50),
            false
        ));
    }
    assert_eq!(
        shared.diagnostics.seek_revision.load(Ordering::Acquire),
        revision,
        "seek revision belongs to the callback, not the supervisor"
    );
    assert_eq!(
        state
            .playback
            .ab_loop
            .pending
            .lock()
            .as_ref()
            .unwrap()
            .revision,
        revision
    );
    assert_eq!(state.playback.intent.load(Ordering::Acquire), intent);
    assert!(
        state
            .app_db
            .recent_playback_history(100)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        serde_json::to_value(state.app_db.recent_playback_sessions(10).unwrap()).unwrap(),
        sessions_before
    );
    assert_eq!(*state.playback.active_session_id.lock(), Some(session));
}

#[test]
fn ab_pending_seek_has_one_request_and_timeout_disables_with_visible_error() {
    let fixture = Fixture::new();
    fixture.enable();
    let state = fixture.state();
    let shared = std::sync::Arc::clone(&state.player_shared);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(48_000, Ordering::Release);
    let snapshot = state.player.lock().ab_loop_snapshot();
    let revision = shared.diagnostics.seek_revision.load(Ordering::Acquire);
    let now = Instant::now();
    *state.playback.ab_loop.pending.lock() = Some(PendingSeek {
        generation: snapshot.generation,
        entry_id: snapshot.entry_id,
        revision,
        started: now,
    });
    let intent = state.playback.intent.load(Ordering::Acquire);
    for tick in 1..10 {
        supervise_tick(state, now + Duration::from_millis(tick * 50), false);
    }
    assert_eq!(
        shared.diagnostics.seek_revision.load(Ordering::Acquire),
        revision
    );
    assert_eq!(state.playback.intent.load(Ordering::Acquire), intent);
    supervise_tick(state, now + SEEK_TIMEOUT, false);
    let snapshot = state.player.lock().ab_loop_snapshot();
    assert!(!snapshot.enabled);
    assert!(snapshot.error.as_deref().unwrap().contains("timed out"));
    assert!(state.playback.ab_loop.pending.lock().is_none());
    assert!(!*state.playback.ab_loop.active.borrow());
}

#[test]
fn ab_pause_at_boundary_does_not_seek_resume_or_finalize_natural_end() {
    let fixture = Fixture::new();
    fixture.enable();
    let state = fixture.state();
    let shared = std::sync::Arc::clone(&state.player_shared);
    shared.state.store(PlayerState::Paused);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(48_000, Ordering::Release);
    let revision = shared.diagnostics.seek_revision.load(Ordering::Acquire);
    let runtime = state_view::build_runtime_snapshot(&state.player.lock());
    let session = state
        .app_db
        .start_playback_session("ab-fixture.wav", "paused", &runtime)
        .unwrap();
    *state.playback.active_session_id.lock() = Some(session);
    supervise_tick(state, Instant::now(), false);
    lifecycle::handle_natural_playback_end(state);
    assert_eq!(shared.state.load(), PlayerState::Paused);
    assert_eq!(
        shared.diagnostics.seek_revision.load(Ordering::Acquire),
        revision
    );
    assert_eq!(*state.playback.active_session_id.lock(), Some(session));
    assert!(
        state
            .app_db
            .recent_playback_history(100)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn ab_enable_withdraws_preload_and_disable_rearms_last_five_seconds() {
    let fixture = Fixture::new();
    let state = fixture.state();
    let shared = std::sync::Arc::clone(&state.player_shared);
    state
        .app_db
        .replace_queue_entries("active", &["ab-fixture.wav".into(), "next.wav".into()])
        .unwrap();
    let entries = state.app_db.list_queue_entries("active").unwrap();
    shared.set_current_queue_entry_id(Some(entries[0].entry_id));
    state
        .app_db
        .mark_queue_entry_status("active", entries[1].entry_id, QueueEntryStatus::Preloading)
        .unwrap();
    stage_ready_gapless_preload(&shared, "next.wav", entries[1].entry_id);
    shared.total_frames.store(44_100 * 60, Ordering::Release);
    fixture.enable();
    assert!(!state.player.lock().can_preload_next_track());
    assert_eq!(
        crate::player::current_preload_readiness(&shared),
        crate::player::PendingPromotionReadiness::Unavailable
    );
    assert_eq!(
        state.app_db.list_queue_entries("active").unwrap()[1].status,
        QueueEntryStatus::Queued
    );
    shared
        .playback_clock
        .callback
        .position_frames
        .store(44_100 * 58, Ordering::Release);
    shared.preload.needs_preload.store(false, Ordering::Release);
    fixture.update(AbLoopAction::SetEnabled(false));
    assert!(state.player.lock().can_preload_next_track());
    assert!(shared.preload.needs_preload.load(Ordering::Acquire));
}

#[test]
fn ab_invalid_input_preserves_state_and_stop_clears_markers() {
    let fixture = Fixture::new();
    fixture.enable();
    let playback = fixture.services().playback();
    let before = playback
        .snapshot()
        .unwrap()
        .blocking_result()
        .unwrap()
        .ab_loop;
    for action in [
        AbLoopAction::SetA(f64::NAN),
        AbLoopAction::SetB(f64::INFINITY),
        AbLoopAction::SetA(-1.0),
    ] {
        assert!(matches!(
            playback
                .update_ab_loop(fixture.generation(), action)
                .unwrap()
                .blocking_result(),
            Err(AppError::InvalidInput(_))
        ));
        assert_eq!(
            playback
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .ab_loop,
            before
        );
    }
    let stopped = playback.stop().unwrap().blocking_result().unwrap();
    assert!(!stopped.ab_loop.enabled);
    assert!(stopped.ab_loop.a.is_none() && stopped.ab_loop.b.is_none());
    assert!(!*fixture.state().playback.ab_loop.active.borrow());
}

#[tokio::test]
async fn ab_supervisor_disabled_state_is_idle_and_shutdown_is_joined() {
    let fixture = Fixture::new();
    let state = fixture.state();
    let supervisor = spawn_supervisor(state);
    let shared = std::sync::Arc::clone(&state.player_shared);
    let revision = shared.diagnostics.seek_revision.load(Ordering::Acquire);
    state.closing.cancel();
    tokio::time::timeout(Duration::from_secs(1), supervisor)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        shared.diagnostics.seek_revision.load(Ordering::Acquire),
        revision
    );
    assert!(!*state.playback.ab_loop.active.borrow());
}

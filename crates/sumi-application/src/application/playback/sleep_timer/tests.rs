use super::*;
use crate::app_database::QueueEntryStatus;
use crate::application::playback::lifecycle;
use crate::application::test_support::{
    render_across_track_end, stage_ready_gapless_preload, test_app_state_for_analysis,
};
use crate::player::{AbLoopAction, RepeatMode};
use std::{path::PathBuf, sync::atomic::Ordering};

struct Fixture {
    state: Option<Arc<AppState>>,
    directory: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("sumi-timer-{}", rand::random::<u64>()));
        let state = test_app_state_for_analysis(&directory, 30, 1);
        let shared = std::sync::Arc::clone(&state.player_shared);
        shared.sample_rate.store(8000, Ordering::Release);
        shared.channels.store(1, Ordering::Release);
        shared.total_frames.store(8000 * 60, Ordering::Release);
        crate::player::bench_support::install_pcm_window_for_bench(
            &shared,
            &vec![0.; 8000 * 60],
            1,
            8_000,
        );
        shared.test_track_identity().file_path = Some("current.wav".into());
        shared.test_track_identity().current_path = Some("current.wav".into());
        shared.state.store(PlayerState::Playing);
        Self {
            state: Some(state),
            directory,
        }
    }
    fn app(&self) -> &Arc<AppState> {
        self.state.as_ref().unwrap()
    }
    fn service(&self) -> PlaybackService {
        AppServices::from_state(self.app()).playback()
    }
    fn arm(&self, wait: bool) -> (u64, Instant) {
        let snapshot = self
            .service()
            .set_sleep_timer(
                self.app().playback.sleep_timer.snapshot().revision,
                Some(Duration::from_secs(60)),
                wait,
            )
            .unwrap()
            .blocking_result()
            .unwrap()
            .sleep_timer;
        (snapshot.revision, snapshot.deadline.unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let app = self.state.take().unwrap();
        app.closing.cancel();
        app.control.drain().unwrap();
        drop(app);
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

#[test]
fn timer_rejects_invalid_and_stale_edits_and_ignores_replaced_deadlines() {
    let fixture = Fixture::new();
    for seconds in [0, 59, 10801] {
        assert!(matches!(
            fixture
                .service()
                .set_sleep_timer(0, Some(Duration::from_secs(seconds)), false),
            Err(AppError::InvalidInput(_))
        ));
    }
    let (old, deadline) = fixture.arm(false);
    let (new, _) = fixture.arm(false);
    assert!(matches!(
        fixture
            .service()
            .set_sleep_timer(old, None, false)
            .unwrap()
            .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    expire(fixture.app(), old, deadline + Duration::from_secs(1)).unwrap();
    assert_eq!(fixture.app().playback.sleep_timer.snapshot().revision, new);
    assert_eq!(
        fixture.app().player.lock().get_state(),
        PlayerState::Playing
    );
    fixture
        .service()
        .set_sleep_timer(new, None, false)
        .unwrap()
        .blocking_result()
        .unwrap();
    expire(fixture.app(), new, deadline + Duration::from_secs(2)).unwrap();
    assert!(!fixture.app().playback.sleep_timer.snapshot().enabled);
    assert_eq!(
        fixture.app().player.lock().get_state(),
        PlayerState::Playing
    );
}

#[test]
fn timer_pauses_once_and_paused_expiry_has_no_extra_transport_intent() {
    let fixture = Fixture::new();
    for initial in [
        PlayerState::Playing,
        PlayerState::Paused,
        PlayerState::Stopped,
    ] {
        fixture.app().player_shared.state.store(initial);
        let (revision, deadline) = fixture.arm(false);
        let intent = fixture.app().playback.intent.load(Ordering::Acquire);
        expire(fixture.app(), revision, deadline).unwrap();
        expire(fixture.app(), revision, deadline).unwrap();
        assert_eq!(
            fixture.app().playback.intent.load(Ordering::Acquire),
            intent + u64::from(initial == PlayerState::Playing)
        );
        assert!(!fixture.app().playback.sleep_timer.snapshot().enabled);
        assert_eq!(
            fixture.app().player.lock().get_state(),
            if initial == PlayerState::Playing {
                PlayerState::Paused
            } else {
                initial
            }
        );
    }
}

#[test]
fn pending_timer_cancels_preload_and_wins_over_all_repeat_modes_at_real_callback_eof() {
    for mode in [RepeatMode::Off, RepeatMode::One, RepeatMode::All] {
        let fixture = Fixture::new();
        let app = fixture.app();
        app.app_db
            .replace_queue_entries("active", &["current.wav".into(), "next.wav".into()])
            .unwrap();
        let entries = app.app_db.list_queue_entries("active").unwrap();
        let shared = std::sync::Arc::clone(&app.player_shared);
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        app.app_db
            .mark_queue_entry_status("active", entries[1].entry_id, QueueEntryStatus::Preloading)
            .unwrap();
        stage_ready_gapless_preload(&shared, "next.wav", entries[1].entry_id);
        app.player.lock().set_repeat_mode(mode);
        let (revision, deadline) = fixture.arm(true);
        expire(app, revision, deadline).unwrap();
        assert!(app.playback.sleep_timer.snapshot().pending_end);
        assert!(!app.player.lock().can_preload_next_track());
        assert_eq!(
            app.app_db.list_queue_entries("active").unwrap()[1].status,
            QueueEntryStatus::Queued
        );
        let generation = shared.loading.load_generation.load(Ordering::Acquire);
        render_across_track_end(&shared);
        assert_eq!(shared.state.load(), PlayerState::Stopped);
        lifecycle::handle_natural_playback_end(app);
        assert_eq!(shared.state.load(), PlayerState::Stopped);
        assert_eq!(
            shared.loading.load_generation.load(Ordering::Acquire),
            generation
        );
        assert_eq!(shared.current_queue_entry_id(), Some(entries[0].entry_id));
        assert!(!app.playback.sleep_timer.snapshot().enabled);
        assert!(app.player.lock().can_preload_next_track());
    }
}

#[test]
fn claimed_gapless_swap_is_paused_without_discarding_its_identity() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let shared = std::sync::Arc::clone(&app.player_shared);
    stage_ready_gapless_preload(&shared, "next.wav", 42);
    render_across_track_end(&shared);
    assert!(shared.preload_swap_claimed());
    let (revision, deadline) = fixture.arm(true);
    expire(app, revision, deadline).unwrap();
    assert_eq!(shared.state.load(), PlayerState::Paused);
    assert_eq!(shared.pending_queue_entry_id(), Some(42));
    assert!(shared.gapless_swap_pending());
    assert_eq!(
        shared.preload.pending_file_path.read().as_deref(),
        Some("next.wav")
    );
    assert!(!app.playback.sleep_timer.snapshot().enabled);
}

#[test]
fn pending_timer_survives_manual_track_identity_change_and_cancel_rearms_preload() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let (revision, deadline) = fixture.arm(true);
    expire(app, revision, deadline).unwrap();
    let shared = std::sync::Arc::clone(&app.player_shared);
    shared
        .loading
        .load_generation
        .fetch_add(1, Ordering::AcqRel);
    shared.set_current_queue_entry_id(Some(123));
    shared.test_track_identity().file_path = Some("manual-next.wav".into());
    assert!(app.playback.sleep_timer.snapshot().pending_end);
    shared
        .playback_clock
        .callback
        .position_frames
        .store(8000 * 58, Ordering::Release);
    let revision = app.playback.sleep_timer.snapshot().revision;
    fixture
        .service()
        .set_sleep_timer(revision, None, false)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(app.player.lock().can_preload_next_track());
    assert!(shared.preload.needs_preload.load(Ordering::Acquire));
    assert!(!take_pending_end(app));
}

#[test]
fn wait_for_end_and_ab_are_mutually_exclusive_in_both_directions() {
    let fixture = Fixture::new();
    let service = fixture.service();
    let generation = fixture.app().player.lock().ab_loop_snapshot().generation;
    for action in [AbLoopAction::SetA(2.), AbLoopAction::SetB(6.)] {
        service
            .update_ab_loop(generation, action)
            .unwrap()
            .blocking_result()
            .unwrap();
    }
    fixture.arm(true);
    assert!(matches!(
        service
            .update_ab_loop(generation, AbLoopAction::SetEnabled(true))
            .unwrap()
            .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    let revision = fixture.app().playback.sleep_timer.snapshot().revision;
    service
        .set_sleep_timer(revision, None, false)
        .unwrap()
        .blocking_result()
        .unwrap();
    service
        .update_ab_loop(generation, AbLoopAction::SetEnabled(true))
        .unwrap()
        .blocking_result()
        .unwrap();
    let revision = fixture.app().playback.sleep_timer.snapshot().revision;
    assert!(matches!(
        service
            .set_sleep_timer(revision, Some(Duration::from_secs(60)), true)
            .unwrap()
            .blocking_result(),
        Err(AppError::Conflict(_))
    ));
    fixture.arm(false); // ordinary timed pause remains available while looping
}

#[tokio::test]
async fn supervisor_runs_without_ui_and_joins_with_no_deadline() {
    let fixture = Fixture::new();
    let app = fixture.app();
    let supervisor = spawn_supervisor(app);
    // A past deadline exercises the real watch wakeup/control lane without a
    // minute-long unit-test sleep or a production test-only timing API.
    configure(
        app,
        0,
        Some(Duration::from_secs(60)),
        false,
        Instant::now() - Duration::from_secs(61),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while app.playback.sleep_timer.snapshot().enabled {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(app.player.lock().get_state(), PlayerState::Paused);
    assert!(app.playback.sleep_timer.deadline.borrow().is_none());
    app.closing.cancel();
    tokio::time::timeout(Duration::from_secs(1), supervisor)
        .await
        .unwrap()
        .unwrap();
}

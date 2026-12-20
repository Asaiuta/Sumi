//! Typed playback commands. Admission is bounded and mutations share the
//! settings control lane. Decoder opening remains in the owned player workers.

use super::{AppError, AppServices, jobs::Ticket, state::AppState, state_view};
use crate::player::{RepeatMode, ShuffleMode};
pub(crate) mod ab_loop;
pub(crate) mod lastfm_dispatch;
pub(crate) mod lastfm_scrobble;
pub(crate) mod lifecycle;
pub(crate) mod listening;
pub(crate) mod load;
pub mod monitor;
pub(crate) mod ncm_scrobble;
pub(crate) mod queue_order;
pub(crate) mod queue_preload;
pub(crate) mod queue_source;
pub(crate) mod radio;
pub(crate) mod sleep_timer;
pub(crate) mod source_access;
pub(crate) mod tag_edit;

use crate::player::SharedState;
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use super::state_view::PlaybackSnapshot;
pub use crate::player::OutputInfo;
pub use crate::player::PlaybackSpeed;
pub use ab_loop::{AbLoopAction, AbLoopMode, AbLoopSnapshot};
pub use sleep_timer::SleepTimerSnapshot;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct SpeedSnapshot {
    pub desired: PlaybackSpeed,
    pub effective: PlaybackSpeed,
    pub effective_rate: f64,
    pub failed: bool,
}
impl Default for SpeedSnapshot {
    fn default() -> Self {
        Self {
            desired: PlaybackSpeed::default(),
            effective: PlaybackSpeed::default(),
            effective_rate: 1.0,
            failed: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct LoadTrack {
    pub path: String,
    pub source_key: Option<String>,
    pub autoplay: bool,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct QueueStatus {
    pub current_track_path: Option<String>,
    pub pending_track_path: Option<String>,
    pub needs_preload: bool,
    pub pending_ready: bool,
    pub is_preload_canceling: bool,
}

#[derive(Clone)]
pub struct PlaybackService(AppServices);

#[derive(Clone, Copy)]
pub(super) enum Transport {
    Play,
    Pause,
    Stop,
    Seek(f64),
}

impl PlaybackService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn devices(&self) -> Result<Ticket<Vec<crate::player::AudioDeviceInfo>>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.spawn_blocking(|cancel| {
            cancel.check()?;
            Ok(crate::player::AudioPlayer::list_devices())
        })
    }

    /// Register before the initial snapshot. A lagged consumer must refresh.
    pub fn events(
        &self,
    ) -> Result<tokio::sync::broadcast::Receiver<super::messages::Event>, AppError> {
        Ok(self.0.state()?.changes.subscribe_events())
    }

    pub fn snapshot(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(|state| {
            let snapshot = {
                let mut player = state.player.lock();
                state.audio_settings.reconcile_runtime(&player);
                state.audio_settings.expire_previews(&mut player);
                state_view::capture_player_state(&player)
            };
            Ok(state_view::enrich_player_state(state, snapshot))
        })
    }

    pub fn load(&self, request: LoadTrack) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| {
            load::load_validated_path_for_playback(
                state,
                &request.path,
                request.source_key.as_deref(),
                request.autoplay,
                if request.autoplay { "autoplay" } else { "load" },
            )
            .map(|(snapshot, _)| snapshot)
        })
    }

    pub fn play(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.transport(Transport::Play)
    }

    pub fn restore_at_startup(
        &self,
        autoplay: bool,
        remember_progress: bool,
    ) -> Result<Ticket<()>, AppError> {
        self.submit(move |state| {
            super::restoration::restore_playback(state, autoplay, remember_progress)
        })
    }

    pub fn pause(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.transport(Transport::Pause)
    }

    /// Resolve relative input on the ordered control lane, never from a UI snapshot.
    pub fn toggle_play(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(|state| {
            let playing = state.player_shared.state.load() == crate::player::PlayerState::Playing;
            apply_transport(
                state,
                if playing {
                    Transport::Pause
                } else {
                    Transport::Play
                },
            )
        })
    }

    pub fn stop(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.transport(Transport::Stop)
    }

    pub fn seek(&self, position: f64) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        if !position.is_finite() || position < 0.0 {
            return Err(AppError::InvalidInput(
                "Seek position must be finite and nonnegative".into(),
            ));
        }
        self.transport(Transport::Seek(position))
    }

    pub fn repeat(&self, mode: RepeatMode) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| apply_repeat(state, mode))
    }

    pub fn speed(&self, controls: PlaybackSpeed) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        controls
            .validate()
            .map_err(|error| AppError::InvalidInput(error.to_string()))?;
        self.submit(move |state| {
            let snapshot = {
                let player = state.player.lock();
                player
                    .set_playback_speed(controls)
                    .map_err(AppError::InvalidInput)?;
                state_view::capture_player_state(&player)
            };
            state.changes.publish(&[super::changes::Domain::Transport]);
            Ok(state_view::enrich_player_state(state, snapshot))
        })
    }

    pub fn cycle_repeat(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(|state| {
            let mode = match state.player_shared.repeat_mode() {
                RepeatMode::Off => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::Off,
            };
            apply_repeat(state, mode)
        })
    }

    pub fn shuffle(&self, mode: ShuffleMode) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| apply_shuffle(state, mode))
    }

    pub fn toggle_shuffle(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(|state| {
            let mode = match state.player_shared.shuffle_mode() {
                ShuffleMode::Off => ShuffleMode::On,
                ShuffleMode::On => ShuffleMode::Off,
            };
            apply_shuffle(state, mode)
        })
    }

    pub fn queue_status(&self) -> Result<Ticket<QueueStatus>, AppError> {
        self.submit(|state| {
            let shared = &state.player_shared;
            let status = QueueStatus {
                current_track_path: shared.track_identity().current_path.clone(),
                pending_track_path: shared.preload.pending_file_path.read().clone(),
                needs_preload: shared.preload.needs_preload.load(Ordering::Acquire),
                pending_ready: crate::player::current_preload_readiness(shared)
                    == crate::player::PendingPromotionReadiness::Ready,
                is_preload_canceling: shared.preload_cancelled(shared.preload_generation()),
            };
            Ok(status)
        })
    }

    fn transport(&self, command: Transport) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| apply_transport(state, command))
    }

    fn submit<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || operation(&owned))
    }
}

fn apply_repeat(state: &Arc<AppState>, mode: RepeatMode) -> Result<PlaybackSnapshot, AppError> {
    if state.playback.radio.active() {
        let snapshot = {
            let player = state.player.lock();
            state_view::capture_player_state(&player)
        };
        return Ok(state_view::enrich_player_state(state, snapshot));
    }
    let changed = state.player_shared.repeat_mode() != mode;
    state.player_shared.set_repeat_mode(mode);
    if changed {
        state.changes.publish(&[super::changes::Domain::Transport]);
    }
    let snapshot = {
        let player = state.player.lock();
        state_view::capture_player_state(&player)
    };
    Ok(state_view::enrich_player_state(state, snapshot))
}

fn apply_shuffle(state: &Arc<AppState>, mode: ShuffleMode) -> Result<PlaybackSnapshot, AppError> {
    if state.playback.heartbeat_user.load(Ordering::Acquire) != 0 || state.playback.radio.active() {
        let snapshot = {
            let player = state.player.lock();
            state_view::capture_player_state(&player)
        };
        return Ok(state_view::enrich_player_state(state, snapshot));
    }
    match mode {
        ShuffleMode::Off => state.app_db.unshuffle_entries("active"),
        ShuffleMode::On => state.app_db.shuffle_entries_with_current(
            "active",
            queue_order::current_queue_cursor_entry_id(state),
        ),
    }
    .map_err(AppError::from)?;
    queue_order::queue_order_changed(state);
    state.player_shared.set_shuffle_mode(mode);
    let snapshot = {
        let player = state.player.lock();
        state_view::capture_player_state(&player)
    };
    state.changes.publish(&[
        super::changes::Domain::Transport,
        super::changes::Domain::Queue,
    ]);
    Ok(state_view::enrich_player_state(state, snapshot))
}

pub(super) fn apply_transport(
    state: &Arc<AppState>,
    command: Transport,
) -> Result<PlaybackSnapshot, AppError> {
    let shared = Arc::clone(&state.player_shared);
    shared.release_armed_manual_promote();
    state.playback.advance_intent();
    if matches!(command, Transport::Play)
        && shared.current_session_requires_reload()
        && let Some(snapshot) = recover_current_track_for_play(state, &shared)?
    {
        ab_loop::reconcile(state);
        return Ok(snapshot);
    }
    let (runtime, path, snapshot) = {
        let mut player = state.player.lock();
        let before_stop = state_view::build_runtime_snapshot(&player);
        match command {
            Transport::Play => player.play(),
            Transport::Pause => player.pause(),
            Transport::Stop => {
                player.stop();
                Ok(())
            }
            Transport::Seek(position) => player.seek(position),
        }
        .map_err(AppError::Failed)?;
        let path = shared.track_identity().file_path.clone();
        let runtime = if matches!(command, Transport::Stop) {
            before_stop
        } else {
            state_view::build_runtime_snapshot(&player)
        };
        (runtime, path, state_view::capture_player_state(&player))
    };
    let snapshot = state_view::enrich_player_state(state, snapshot);
    let session = if matches!(command, Transport::Stop) {
        state.playback.active_session_id.lock().take()
    } else {
        *state.playback.active_session_id.lock()
    };
    if let Some(session_id) = session {
        let (status, kind, position, payload) = match command {
            Transport::Play | Transport::Pause => {
                ncm_scrobble::sync_ncm_scrobble_segment_from_shared(state, &shared);
                lastfm_dispatch::sync_from_shared(state, &shared);
                listening::sync_from_shared(state, &shared);
                let (status, kind) = if matches!(command, Transport::Play) {
                    ("playing", "play")
                } else {
                    ("paused", "pause")
                };
                (status, kind, runtime.position_secs, None)
            }
            Transport::Stop => {
                listening::finish(state).map_err(AppError::from)?;
                ncm_scrobble::finish_ncm_scrobble_session(state, session_id, "stopped");
                lastfm_dispatch::finish(state, session_id);
                ("stopped", "stop", runtime.position_secs, None)
            }
            Transport::Seek(position) => (
                "seeking",
                "seek",
                Some(position),
                Some(serde_json::json!({"target_position": position})),
            ),
        };
        let persisted = if matches!(command, Transport::Stop) {
            state
                .app_db
                .finish_playback_session(session_id, status, &runtime)
        } else {
            state
                .app_db
                .update_playback_session(session_id, status, &runtime)
        };
        if let Err(error) = persisted {
            log::warn!("Failed to update playback session {session_id}: {error}");
        }
        if let Some(path) = path
            && let Err(error) = lifecycle::append_playback_history_and_emit(
                state,
                &shared,
                Some(session_id),
                &path,
                kind,
                position,
                payload.as_ref(),
            )
        {
            log::warn!(
                "Failed to append {kind} playback history for session {session_id} at '{path}': {error}"
            );
        }
    }
    if matches!(command, Transport::Stop) {
        queue_order::sync_queue_snapshot_from_shared(state, &shared);
    }
    ab_loop::reconcile(state);
    Ok(snapshot)
}

pub(super) fn stop_after_queue_removal(state: &Arc<AppState>) -> Result<(), AppError> {
    apply_transport(state, Transport::Stop).map(|_| ())
}

pub(super) fn resume_position_for_recovery(shared: &SharedState) -> f64 {
    if let Some((_, position)) = shared.failed_source() {
        return position;
    }
    let duration = shared.duration_secs();
    let position = shared.current_time_secs();
    if !position.is_finite()
        || position <= 0.0
        || (duration.is_finite() && duration > 0.5 && position >= duration - 0.25)
    {
        0.0
    } else {
        position
    }
}

fn recover_current_track_for_play(
    state: &Arc<AppState>,
    shared: &Arc<SharedState>,
) -> Result<Option<PlaybackSnapshot>, AppError> {
    let resume_position = resume_position_for_recovery(shared);
    state.playback.queue_source_refresh_attempt.lock().take();

    if let Some(entry_id) = shared.current_queue_entry_id()
        && let Some(entry) = state.app_db.queue_entry_by_id("active", entry_id)?
    {
        if matches!(
            &entry.source,
            crate::app_database::QueueEntrySource::MediaServer { .. }
        ) {
            load::schedule_media_server_queue_load(
                state,
                entry,
                None,
                crate::player::PlayerState::Playing,
                resume_position,
                false,
            )?;
            let snapshot = state_view::capture_player_state(&state.player.lock());
            return Ok(Some(state_view::enrich_player_state(state, snapshot)));
        }
        if entry.source.online().is_some() {
            queue_source::schedule_online_entry(
                state,
                entry,
                Some((crate::player::PlayerState::Playing, resume_position)),
            )?;
            let snapshot = state_view::capture_player_state(&state.player.lock());
            return Ok(Some(state_view::enrich_player_state(state, snapshot)));
        }
        let (snapshot, _) = load::load_queue_entry_at(
            state,
            entry,
            crate::player::PlayerState::Playing,
            resume_position,
        )?;
        return Ok(Some(snapshot));
    }

    if state.playback.radio.active() && radio::reload_current_at(state, resume_position)? {
        let snapshot = state_view::capture_player_state(&state.player.lock());
        return Ok(Some(state_view::enrich_player_state(state, snapshot)));
    }

    let path = {
        let identity = shared.track_identity();
        identity
            .current_path
            .clone()
            .or_else(|| identity.file_path.clone())
    };
    let Some(path) = path else {
        return Ok(None);
    };
    let (snapshot, _) = load::load_validated_path_for_playback_at(
        state,
        &path,
        None,
        true,
        "autoplay",
        resume_position,
    )?;
    Ok(Some(snapshot))
}

pub(crate) fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn emit_playback_event_from_shared(shared: &Arc<SharedState>, event: u32) {
    shared.events.event_flags.fetch_or(event, Ordering::Release);
}

const SUPERVISOR_ACTIVE_POLL_INTERVAL: Duration = Duration::from_millis(100);
const SUPERVISOR_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(1);

fn supervisor_poll_interval(active: bool) -> Duration {
    if active {
        SUPERVISOR_ACTIVE_POLL_INTERVAL
    } else {
        SUPERVISOR_IDLE_POLL_INTERVAL
    }
}

pub(crate) fn spawn_playback_supervisor(state: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    let weak_state = Arc::downgrade(state);
    let cancel = state.closing.clone();
    let shared_state = Arc::clone(&state.player_shared);
    let mut changes = state.changes.subscribe();
    let mut last_transport = changes.initial.transport;
    let mut last_queue = changes.initial.queue;
    tokio::spawn(async move {
        let mut last_end_count: Option<u64> = None;
        let mut listening_sample = (None, false);
        let mut listening_checkpoint = std::time::Instant::now();

        loop {
            let active = shared_state.state.load() == crate::player::PlayerState::Playing
                || shared_state.loading.is_loading.load(Ordering::Acquire)
                || shared_state.preload.needs_preload.load(Ordering::Acquire);
            let delay = supervisor_poll_interval(active);
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                result = async {
                    loop {
                        let revisions = changes.changed().await?;
                        if revisions.transport != last_transport || revisions.queue != last_queue {
                            last_transport = revisions.transport;
                            last_queue = revisions.queue;
                            return Ok::<(), AppError>(());
                        }
                    }
                } => {
                    if result.is_err() {
                        break;
                    }
                }
                _ = tokio::time::sleep(delay) => {}
            }
            let Some(state) = weak_state.upgrade() else {
                break;
            };
            let data = state;
            let can_preload = shared_state.preload.needs_preload.load(Ordering::Acquire)
                && data.player.lock().can_preload_next_track();
            let last_count = last_end_count.get_or_insert_with(|| {
                shared_state
                    .events
                    .playback_end_count
                    .load(Ordering::Acquire)
            });

            let needs_preload = shared_state.preload.needs_preload.load(Ordering::Acquire);
            let preload_installed = shared_state.pending_preload_is_installed();
            let preload = can_preload
                && needs_preload
                && !preload_installed
                && !shared_state.preload_failed_for_load(
                    shared_state.loading.load_generation.load(Ordering::Acquire),
                );
            let sample = (
                *data.playback.active_session_id.lock(),
                shared_state.state.load() == crate::player::PlayerState::Playing
                    && !shared_state.loading.is_loading.load(Ordering::Acquire),
            );
            let checkpoint = sample != listening_sample
                || (sample.1 && listening_checkpoint.elapsed() >= Duration::from_secs(5));
            let end_count = shared_state
                .events
                .playback_end_count
                .load(Ordering::Acquire);
            if !preload && !checkpoint && *last_count >= end_count {
                continue;
            }
            let owned = data.clone();
            let previous_end = *last_count;
            let work = data
                .control
                .submit_wait(move || {
                    let (shared, can_preload) = {
                        let player = owned.player.lock();
                        (player.shared_state(), player.can_preload_next_track())
                    };
                    if preload
                        && can_preload
                        && shared.preload.needs_preload.load(Ordering::Acquire)
                        && !shared.pending_preload_is_installed()
                        && !shared.preload_failed_for_load(
                            shared.loading.load_generation.load(Ordering::Acquire),
                        )
                        && let Err(error) = queue_preload::queue_next_from_persistent_queue(&owned)
                    {
                        log::warn!("Supervisor failed to preload next queue entry: {error}");
                    }
                    ncm_scrobble::sync_ncm_scrobble_segment_from_shared(&owned, &shared);
                    lastfm_dispatch::sync_from_shared(&owned, &shared);
                    if checkpoint {
                        listening::sync_from_shared(&owned, &shared);
                    }
                    for _ in previous_end..end_count {
                        lifecycle::handle_natural_playback_end(&owned);
                    }
                    Ok(())
                })
                .await;
            let result = match work {
                Ok(ticket) => ticket.result().await,
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => {
                    *last_count = end_count;
                    listening_sample = sample;
                    if checkpoint {
                        listening_checkpoint = std::time::Instant::now();
                    }
                }
                Err(AppError::Closing) => break,
                Err(error) => log::error!("Playback supervision failed: {error}"),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn supervisor_poll_interval_backs_off_when_idle() {
        assert_eq!(
            supervisor_poll_interval(true),
            SUPERVISOR_ACTIVE_POLL_INTERVAL
        );
        assert_eq!(
            supervisor_poll_interval(false),
            SUPERVISOR_IDLE_POLL_INTERVAL
        );
        assert!(SUPERVISOR_IDLE_POLL_INTERVAL > SUPERVISOR_ACTIVE_POLL_INTERVAL);
    }

    #[test]
    fn seek_identity_is_durable_and_invalid_seeks_do_not_mutate_it() {
        let dir =
            std::env::temp_dir().join(format!("sumi-seek-identity-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
        let playback = services.playback();
        let before = playback
            .snapshot()
            .unwrap()
            .blocking_result()
            .unwrap()
            .seek_revision;
        playback.seek(0.0).unwrap().blocking_result().unwrap();
        playback.seek(0.01).unwrap().blocking_result().unwrap();
        for invalid in [f64::NAN, f64::INFINITY, -1.0] {
            assert!(matches!(
                playback.seek(invalid),
                Err(AppError::InvalidInput(_))
            ));
        }
        playback.stop().unwrap().blocking_result().unwrap();
        assert_eq!(
            playback
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .seek_revision,
            before + 2
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ordered_controls_and_settings_are_visible_to_the_following_snapshot() {
        let directory =
            std::env::temp_dir().join(format!("sumi-playback-api-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let playback = services.playback();
        let settings = services
            .settings()
            .commit(
                crate::config::EngineSettingsUpdate {
                    volume: Some(0.4),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        let repeat = playback.repeat(RepeatMode::All).unwrap();
        let shuffle = playback.shuffle(ShuffleMode::On).unwrap();
        let pause = playback.pause().unwrap();
        let snapshot = playback.snapshot().unwrap().blocking_result().unwrap();
        settings.blocking_result().unwrap().unwrap();
        assert_eq!(
            repeat.blocking_result().unwrap().repeat_mode,
            RepeatMode::All
        );
        assert_eq!(
            shuffle.blocking_result().unwrap().shuffle_mode,
            ShuffleMode::On
        );
        assert!(pause.blocking_result().unwrap().is_paused);
        assert_eq!(snapshot.volume, 0.4);
        assert!(snapshot.is_paused);
        assert_eq!(snapshot.repeat_mode, RepeatMode::All);
        assert_eq!(snapshot.shuffle_mode, ShuffleMode::On);
        playback.stop().unwrap().blocking_result().unwrap();
        owner.shutdown().unwrap();
        assert!(matches!(playback.snapshot(), Err(AppError::Closing)));
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    use crate::application::test_support::test_app_state_for_analysis;

    #[test]
    fn relative_controls_resolve_after_prior_queued_mutations() {
        let dir =
            std::env::temp_dir().join(format!("sumi-relative-controls-{}", rand::random::<u64>()));
        let state = test_app_state_for_analysis(&dir, 30, 1);
        // The synthetic playing session needs a matching warm stream. Resuming it
        // must not race physical device enumeration on a headless CI worker.
        state
            .player_shared
            .mark_active_output_stream(44_100, 44_100, 2, 2);
        state
            .player_shared
            .state
            .store(crate::player::PlayerState::Playing);
        let services = AppServices::from_state(&state);
        let playback = services.playback();
        let stale = playback.snapshot().unwrap().blocking_result().unwrap();
        assert!(stale.is_playing);
        assert_eq!(stale.repeat_mode, RepeatMode::Off);
        assert_eq!(stale.shuffle_mode, ShuffleMode::Off);

        // Every activation is admitted while execution is held. The mode setters
        // represent another consumer; relative commands must observe those too.
        let (release, wait) = std::sync::mpsc::channel();
        let held = state
            .control
            .submit(move || {
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        let repeat = playback.repeat(RepeatMode::All).unwrap();
        let repeat_one = playback.cycle_repeat().unwrap();
        let repeat_off = playback.cycle_repeat().unwrap();
        let repeat_all = playback.cycle_repeat().unwrap();
        let shuffled = playback.shuffle(ShuffleMode::On).unwrap();
        let shuffle_off = playback.toggle_shuffle().unwrap();
        let shuffle_on = playback.toggle_shuffle().unwrap();
        let pause = playback.toggle_play().unwrap();
        let play = playback.toggle_play().unwrap();
        release.send(()).unwrap();
        held.blocking_result().unwrap();
        assert_eq!(
            repeat.blocking_result().unwrap().repeat_mode,
            RepeatMode::All
        );
        assert_eq!(
            repeat_one.blocking_result().unwrap().repeat_mode,
            RepeatMode::One
        );
        assert_eq!(
            repeat_off.blocking_result().unwrap().repeat_mode,
            RepeatMode::Off
        );
        assert_eq!(
            repeat_all.blocking_result().unwrap().repeat_mode,
            RepeatMode::All
        );
        assert_eq!(
            shuffled.blocking_result().unwrap().shuffle_mode,
            ShuffleMode::On
        );
        assert_eq!(
            shuffle_off.blocking_result().unwrap().shuffle_mode,
            ShuffleMode::Off
        );
        assert_eq!(
            shuffle_on.blocking_result().unwrap().shuffle_mode,
            ShuffleMode::On
        );
        assert!(pause.blocking_result().unwrap().is_paused);
        assert!(play.blocking_result().unwrap().is_playing);
        state.player.lock().wait_for_commands();
        assert_eq!(
            state
                .player_shared
                .diagnostics
                .output_prepare_started_ms
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        let final_state = playback.snapshot().unwrap().blocking_result().unwrap();
        assert!(final_state.is_playing);
        assert_eq!(final_state.repeat_mode, RepeatMode::All);
        assert_eq!(final_state.shuffle_mode, ShuffleMode::On);
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mode_changes_publish_without_engine_events_and_repeat_noop_is_quiet() {
        let dir =
            std::env::temp_dir().join(format!("sumi-mode-revisions-{}", rand::random::<u64>()));
        let state = test_app_state_for_analysis(&dir, 30, 1);
        let services = AppServices::from_state(&state);
        let before = services.subscribe().unwrap().initial;
        services
            .playback()
            .repeat(RepeatMode::One)
            .unwrap()
            .blocking_result()
            .unwrap();
        let repeated = services.subscribe().unwrap().initial;
        assert!(repeated.transport > before.transport);
        services
            .playback()
            .repeat(RepeatMode::One)
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(
            services.subscribe().unwrap().initial.transport,
            repeated.transport
        );
        services
            .playback()
            .shuffle(ShuffleMode::On)
            .unwrap()
            .blocking_result()
            .unwrap();
        let shuffled = services.subscribe().unwrap().initial;
        assert!(shuffled.transport > repeated.transport && shuffled.queue > repeated.queue);
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_session_reloads_on_transport_play_and_same_track_play_now() {
        let (state, dir) =
            crate::application::test_support::playback_test_state("failed-session-recovery");
        let track_path = dir.join("recoverable.wav");
        let data_bytes = 44_100_u32 * 2 * 2;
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
        std::fs::write(&track_path, wave).unwrap();
        let canonical = track_path
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();

        let services = AppServices::from_state(&state);
        let source = crate::application::queue::QueueSource {
            path: canonical.clone(),
            source_key: None,
        };
        services
            .queue()
            .play_source_now(source.clone())
            .unwrap()
            .blocking_result()
            .unwrap();
        let entry_id = state.player_shared.current_queue_entry_id().unwrap();

        // Simulate mid-playback stream failure: dead/retired session + load_error + Stopped.
        state
            .player_shared
            .loading
            .is_loading
            .store(false, Ordering::Release);
        state
            .player_shared
            .state
            .store(crate::player::PlayerState::Stopped);
        *state.player_shared.loading.load_error.write() =
            Some("Audio decoding failed; see the application log".into());
        assert!(state.player_shared.current_session_requires_reload());
        let gen_before_play = state
            .player_shared
            .loading
            .load_generation
            .load(Ordering::Acquire);

        let recovered = apply_transport(&state, Transport::Play).unwrap();
        assert!(recovered.is_playing);
        assert!(state.player_shared.loading.load_error.read().is_none());
        assert!(
            state
                .player_shared
                .loading
                .load_generation
                .load(Ordering::Acquire)
                > gen_before_play,
            "Play after a failed session must start a fresh load generation"
        );
        assert_eq!(state.player_shared.current_queue_entry_id(), Some(entry_id));

        // Simulate failure again and verify manually clicking the same track (`PlayNow`)
        // does not short-circuit into a bare Play command.
        state
            .player_shared
            .loading
            .is_loading
            .store(false, Ordering::Release);
        state
            .player_shared
            .state
            .store(crate::player::PlayerState::Stopped);
        *state.player_shared.loading.load_error.write() =
            Some("Audio decoding failed; see the application log".into());
        let gen_before_click = state
            .player_shared
            .loading
            .load_generation
            .load(Ordering::Acquire);

        let replayed = services
            .queue()
            .play_source_now(source)
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(replayed.is_playing);
        assert!(state.player_shared.loading.load_error.read().is_none());
        assert!(
            state
                .player_shared
                .loading
                .load_generation
                .load(Ordering::Acquire)
                > gen_before_click,
            "Clicking the same track after failure must reload instead of short-circuiting to Play"
        );

        drop(state);
        let _ = std::fs::remove_dir_all(dir);
    }
}

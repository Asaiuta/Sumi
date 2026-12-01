//! Application-owned AB supervision. Audio seeks still have one command-thread
//! admission path; a lap never becomes a user transport intent or a history row.

use super::{queue_preload, PlaybackService, PlaybackSnapshot};
use crate::application::{changes::Domain, state::AppState, state_view, AppError, AppServices};
use crate::player::{AbLoopError, AudioPlayer, PlayerState};
use parking_lot::Mutex;
use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};
use tokio::sync::watch;

pub use crate::player::{AbLoopAction, AbLoopMode, AbLoopSnapshot};

const TICK_INTERVAL: Duration = Duration::from_millis(50);
const SEEK_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests;

pub(crate) struct AbLoopSupervisor {
    active: watch::Sender<bool>,
    pending: Mutex<Option<PendingSeek>>,
    published: Mutex<Option<AbLoopSnapshot>>,
}

struct PendingSeek {
    generation: u64,
    entry_id: Option<i64>,
    revision: u64,
    started: Instant,
}

impl Default for AbLoopSupervisor {
    fn default() -> Self {
        Self {
            active: watch::channel(false).0,
            pending: Mutex::new(None),
            published: Mutex::new(None),
        }
    }
}

impl PlaybackService {
    /// Edits resolve on the control lane against the dialog's track identity.
    pub fn update_ab_loop(
        &self,
        expected_generation: u64,
        action: AbLoopAction,
    ) -> Result<crate::application::jobs::Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| apply_update(state, expected_generation, action))
    }
}

fn apply_update(
    state: &Arc<AppState>,
    expected_generation: u64,
    action: AbLoopAction,
) -> Result<PlaybackSnapshot, AppError> {
    let timer = state.playback.sleep_timer.snapshot();
    if matches!(action, AbLoopAction::SetEnabled(true)) && timer.enabled && timer.wait_track_end {
        return Err(AppError::Conflict(
            "Cancel stop-after-current before enabling AB looping".into(),
        ));
    }
    let (snapshot, resume_preload, cancelled_preload) = {
        let mut player = state.player.lock();
        let shared = player.shared_state();
        let staged = shared.pending_queue_entry_id();
        let before = player.ab_loop_snapshot();
        player
            .apply_ab_loop(expected_generation, action)
            .map_err(|error| match error {
                AbLoopError::InvalidInput(message) => AppError::InvalidInput(message),
                AbLoopError::Conflict(message) => AppError::Conflict(message),
                AbLoopError::Failed(message) => AppError::Failed(message),
            })?;
        let after = player.ab_loop_snapshot();
        // An edited interval supersedes the old lap, but the audio command
        // thread remains responsible for ordering already-admitted seeks.
        if before.a != after.a || before.b != after.b || before.enabled != after.enabled {
            state.playback.ab_loop.pending.lock().take();
        }
        publish_state(state, &after);
        let cancelled = staged
            .filter(|entry| after.enabled && queue_preload::preload_was_cancelled(&shared, *entry));
        (
            state_view::capture_player_state(&player),
            before.enabled && !after.enabled,
            cancelled,
        )
    };
    if let Some(entry) = cancelled_preload {
        queue_preload::requeue_cancelled_preload(state, entry)?;
    }
    if resume_preload {
        queue_preload::resume_preload(state);
    }
    Ok(state_view::enrich_player_state(state, snapshot))
}

fn publish_state(state: &AppState, snapshot: &AbLoopSnapshot) {
    state.playback.ab_loop.active.send_if_modified(|enabled| {
        if *enabled == snapshot.enabled {
            false
        } else {
            *enabled = snapshot.enabled;
            true
        }
    });
    let mut previous = state.playback.ab_loop.published.lock();
    if previous.as_ref() != Some(snapshot) {
        *previous = Some(snapshot.clone());
        state.changes.publish(&[Domain::Transport]);
    }
}

/// Reconcile after a load/track notification or a transport mutation. The player
/// resolves the current identity, so a delayed event cannot clear a newer loop.
pub(crate) fn reconcile(state: &Arc<AppState>) {
    let player = state.player.lock();
    let snapshot = player.ab_loop_snapshot();
    if !snapshot.enabled {
        state.playback.ab_loop.pending.lock().take();
    }
    publish_state(state, &snapshot);
}

pub(crate) fn spawn_supervisor(state: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    let services = AppServices::from_state(state);
    let cancel = state.closing.clone();
    let mut active = state.playback.ab_loop.active.subscribe();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(TICK_INTERVAL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let enabled = *active.borrow_and_update();
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                changed = active.changed() => {
                    if changed.is_err() { break; }
                    timer.reset_immediately();
                    continue;
                }
                _ = timer.tick(), if enabled => {}
            }
            // At most one tick is admitted/in flight. Busy retries the latest
            // position on the next tick, rather than building a seek backlog.
            match services.playback().submit(|state| {
                supervise_tick(state, Instant::now(), false);
                Ok(())
            }) {
                Ok(ticket) => {
                    if let Err(error) = ticket.result().await {
                        log::warn!("AB supervision failed: {error}");
                    }
                }
                Err(AppError::Closing) => break,
                Err(AppError::Busy) => {}
                Err(error) => log::warn!("AB supervision unavailable: {error}"),
            }
        }
    })
}

/// Claim natural EOF before repeat/queue/session finalization. A control-side
/// timer can observe the final audio block after EOF; it must still loop A-B.
pub(crate) fn handle_natural_end(state: &Arc<AppState>) -> bool {
    supervise_tick(state, Instant::now(), true)
}

fn fail_loop(state: &Arc<AppState>, player: &mut AudioPlayer, message: String) {
    log::warn!("AB loop disabled: {message}");
    player.fail_ab_loop(message);
    state.playback.ab_loop.pending.lock().take();
}

fn supervise_tick(state: &Arc<AppState>, now: Instant, natural_end: bool) -> bool {
    let (handled, resume_preload) = {
        let mut player = state.player.lock();
        let snapshot = player.ab_loop_snapshot();
        publish_state(state, &snapshot);
        if !snapshot.enabled {
            state.playback.ab_loop.pending.lock().take();
            return false;
        }
        if let Some(error) = snapshot.error {
            fail_loop(state, &mut player, error);
            publish_state(state, &player.ab_loop_snapshot());
            drop(player);
            queue_preload::resume_preload(state);
            return true;
        }
        let shared = player.shared_state();
        let status = shared.state.load();
        let at_end = natural_end && status == PlayerState::Stopped;
        // Pausing at B must not start playback. Source/window preparation is
        // owned by the engine; only an enabled Playing loop schedules a lap.
        if status != PlayerState::Playing && !at_end {
            if let Some(request) = state.playback.ab_loop.pending.lock().as_mut() {
                request.started = now;
            }
            return true;
        }
        if shared.loading.is_loading.load(Ordering::Acquire) {
            return true;
        }
        let revision = shared.diagnostics.seek_revision.load(Ordering::Acquire);
        let mut pending = state.playback.ab_loop.pending.lock();
        if let Some(request) = pending.as_ref() {
            if request.generation != snapshot.generation
                || request.entry_id != snapshot.entry_id
                || request.revision != revision
            {
                pending.take();
            } else if now.saturating_duration_since(request.started) >= SEEK_TIMEOUT {
                drop(pending);
                fail_loop(state, &mut player, "AB return seek timed out".into());
                publish_state(state, &player.ab_loop_snapshot());
                drop(player);
                queue_preload::resume_preload(state);
                return true;
            } else {
                drop(pending);
                if at_end {
                    if let Err(error) = player.play() {
                        fail_loop(state, &mut player, error);
                    }
                }
                let after = player.ab_loop_snapshot();
                publish_state(state, &after);
                let disabled = !after.enabled;
                drop(player);
                if disabled {
                    queue_preload::resume_preload(state);
                }
                return true;
            }
        }
        let (Some(a), Some(b)) = (snapshot.a, snapshot.b) else {
            return true;
        };
        if shared.current_time_secs() < b {
            return true;
        }
        // Holding the control lane orders this against manual transport, and
        // AudioPlayer routes V2 seeks through the existing audio command queue.
        // Do not increment intent or publish seek completion at admission.
        let result = player
            .seek(a)
            .and_then(|()| if at_end { player.play() } else { Ok(()) });
        match result {
            Ok(()) => {
                *pending = Some(PendingSeek {
                    generation: snapshot.generation,
                    entry_id: snapshot.entry_id,
                    revision,
                    started: now,
                });
            }
            Err(error) => {
                drop(pending);
                fail_loop(state, &mut player, error);
            }
        }
        let after = player.ab_loop_snapshot();
        publish_state(state, &after);
        (true, !after.enabled)
    };
    if resume_preload {
        queue_preload::resume_preload(state);
    }
    handled
}

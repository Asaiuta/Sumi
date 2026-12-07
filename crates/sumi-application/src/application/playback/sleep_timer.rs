//! One application-owned deadline; no per-second work or persistent timer state.
use super::{PlaybackService, PlaybackSnapshot, Transport, apply_transport, queue_preload};
use crate::application::{AppError, AppServices, changes::Domain, jobs::Ticket, state::AppState};
use crate::player::PlayerState;
use parking_lot::Mutex;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct SleepTimerSnapshot {
    pub revision: u64,
    pub enabled: bool,
    pub wait_track_end: bool,
    pub pending_end: bool,
    pub remaining_seconds: f64,
    /// Typed desktop callers share the process's monotonic clock. JSON clients
    /// receive the bounded remaining duration instead of a wall-clock estimate.
    #[serde(skip)]
    pub deadline: Option<Instant>,
    pub error: Option<String>,
}

#[derive(Default)]
struct TimerState {
    revision: u64,
    deadline: Option<Instant>,
    wait_track_end: bool,
    pending_end: bool,
    error: Option<String>,
}

pub(crate) struct SleepTimer {
    state: Mutex<TimerState>,
    deadline: watch::Sender<Option<(u64, Instant)>>,
}

impl Default for SleepTimer {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            deadline: watch::channel(None).0,
        }
    }
}

impl SleepTimer {
    pub(crate) fn snapshot(&self) -> SleepTimerSnapshot {
        let state = self.state.lock();
        SleepTimerSnapshot {
            revision: state.revision,
            enabled: state.deadline.is_some() || state.pending_end,
            wait_track_end: state.wait_track_end,
            pending_end: state.pending_end,
            remaining_seconds: state.deadline.map_or(0., |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
            }),
            deadline: state.deadline,
            error: state.error.clone(),
        }
    }

    fn publish(&self, app: &AppState) {
        let state = self.state.lock();
        self.deadline
            .send_replace(state.deadline.map(|deadline| (state.revision, deadline)));
        app.changes.publish(&[Domain::Transport]);
    }
}

impl PlaybackService {
    /// Replace/cancel a timer only against the revision the caller reviewed.
    /// A duration is 1..=180 minutes; cancelling does not resume playback.
    pub fn set_sleep_timer(
        &self,
        expected_revision: u64,
        duration: Option<Duration>,
        wait_track_end: bool,
    ) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        if duration.is_some_and(|duration| {
            !(Duration::from_secs(60)..=Duration::from_secs(180 * 60)).contains(&duration)
        }) {
            return Err(AppError::InvalidInput(
                "Timer duration must be 1..=180 minutes".into(),
            ));
        }
        self.submit(move |state| {
            configure(
                state,
                expected_revision,
                duration,
                wait_track_end,
                Instant::now(),
            )?;
            let snapshot =
                crate::application::state_view::capture_player_state(&state.player.lock());
            Ok(crate::application::state_view::enrich_player_state(
                state, snapshot,
            ))
        })
    }
}

fn configure(
    app: &Arc<AppState>,
    revision: u64,
    duration: Option<Duration>,
    wait_track_end: bool,
    now: Instant,
) -> Result<(), AppError> {
    let mut timer = app.playback.sleep_timer.state.lock();
    if timer.revision != revision {
        return Err(AppError::Conflict(
            "Sleep timer changed; refresh before editing".into(),
        ));
    }
    if duration.is_some() && wait_track_end && app.player.lock().ab_loop_snapshot().enabled {
        return Err(AppError::Conflict(
            "Disable AB looping before waiting for track end".into(),
        ));
    }
    let was_pending = timer.pending_end;
    *timer = TimerState {
        revision: timer.revision.wrapping_add(1),
        deadline: duration.map(|duration| now + duration),
        wait_track_end,
        ..Default::default()
    };
    drop(timer);
    app.player.lock().stop_after_current = false;
    app.playback.sleep_timer.publish(app);
    if was_pending {
        queue_preload::resume_preload(app);
    }
    Ok(())
}

/// Runs only on the ordered control lane. Stale deadlines are harmless.
fn expire(app: &Arc<AppState>, revision: u64, now: Instant) -> Result<(), AppError> {
    let wait_track_end = {
        let timer = app.playback.sleep_timer.state.lock();
        if timer.revision != revision || timer.deadline.is_none_or(|deadline| deadline > now) {
            return Ok(());
        }
        timer.wait_track_end
    };
    let (wait, cancelled) = {
        let mut player = app.player.lock();
        let shared = player.shared_state();
        // Already stopped/paused is a completed timer, with no duplicate pause
        // history. Waiting at a paused track would otherwise wait indefinitely.
        let wait = wait_track_end && shared.state.load() == PlayerState::Playing;
        let staged = shared.pending_queue_entry_id();
        player.stop_after_current = wait;
        if wait {
            player.cancel_preload();
        }
        // Cancellation and callback promotion have one existing CAS winner.
        // If promotion already won, pause the actual stream without discarding
        // its pending metadata; the ordinary event bridge still publishes it.
        let wait = wait && !shared.preload_swap_claimed();
        player.stop_after_current = wait;
        (
            wait,
            staged.filter(|entry| queue_preload::preload_was_cancelled(&shared, *entry)),
        )
    };
    let result = if wait {
        Ok(())
    } else if app.player_shared.state.load() == PlayerState::Playing {
        apply_transport(app, Transport::Pause).map(|_| ())
    } else {
        Ok(())
    };
    let result = result.and_then(|()| match cancelled {
        Some(entry) => queue_preload::requeue_cancelled_preload(app, entry),
        None => Ok(()),
    });
    {
        let mut timer = app.playback.sleep_timer.state.lock();
        timer.revision = timer.revision.wrapping_add(1);
        timer.deadline = None;
        timer.pending_end = wait;
        timer.error = result.as_ref().err().map(ToString::to_string);
    }
    app.playback.sleep_timer.publish(app);
    result
}

/// Called before AB/repeat/queue advance. Manual transport never consumes this.
pub(crate) fn take_pending_end(app: &Arc<AppState>) -> bool {
    let mut timer = app.playback.sleep_timer.state.lock();
    if !timer.pending_end {
        return false;
    }
    timer.pending_end = false;
    timer.revision = timer.revision.wrapping_add(1);
    drop(timer);
    app.player.lock().stop_after_current = false;
    app.playback.sleep_timer.publish(app);
    true
}

pub(crate) fn spawn_supervisor(app: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    let services = AppServices::from_state(app);
    let cancel = app.closing.clone();
    let mut deadlines = app.playback.sleep_timer.deadline.subscribe();
    tokio::spawn(async move {
        loop {
            let deadline = *deadlines.borrow_and_update();
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                changed = deadlines.changed() => { if changed.is_err() { break; } continue; }
                _ = async {
                    match deadline {
                        Some((_, at)) => tokio::time::sleep_until(at.into()).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
            let Some((revision, _)) = deadline else {
                continue;
            };
            match services
                .playback()
                .submit(move |app| expire(app, revision, Instant::now()))
            {
                Ok(ticket) => {
                    if let Err(error) = ticket.result().await {
                        log::warn!("Sleep timer failed: {error}");
                    }
                }
                Err(AppError::Closing) => break,
                Err(error) => {
                    if !matches!(error, AppError::Busy) {
                        log::warn!("Sleep timer unavailable: {error}");
                    }
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = deadlines.changed() => {},
                        _ = tokio::time::sleep(Duration::from_millis(50)) => {},
                    }
                }
            }
        }
    })
}

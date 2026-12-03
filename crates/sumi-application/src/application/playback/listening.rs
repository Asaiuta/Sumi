//! Local listening ledger. This is independent of provider scrobble submission.
use std::time::{Duration, Instant};

use crate::app_database::{AppDatabase, ListeningError};

#[derive(Default)]
pub(crate) struct ListeningState {
    active: Option<Session>,
}

struct Session {
    playback_id: i64,
    row_id: i64,
    clock: ListeningClock,
    checkpoint: Instant,
}

#[derive(Default)]
struct ListeningClock {
    accumulated: Duration,
    running: Option<Instant>,
}

impl ListeningClock {
    fn sync(&mut self, playing: bool, now: Instant) {
        if !playing {
            if let Some(started) = self.running.take() {
                self.accumulated += now.saturating_duration_since(started);
            }
        } else if self.running.is_none() {
            self.running = Some(now);
        }
    }

    fn elapsed_ms(&self, now: Instant) -> u64 {
        let elapsed = self.accumulated
            + self
                .running
                .map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
        elapsed.as_millis().min(u64::MAX as u128) as u64
    }
}

impl ListeningState {
    pub(crate) fn sync(
        &mut self,
        db: &AppDatabase,
        playback_id: Option<i64>,
        playing: bool,
        now: Instant,
        wall: u64,
    ) -> Result<bool, ListeningError> {
        let mut changed = false;
        if self
            .active
            .as_ref()
            .is_some_and(|session| Some(session.playback_id) != playback_id)
        {
            changed |= self.finish(db, now)?;
        }
        if self.active.is_none() && playing {
            if let Some(playback_id) = playback_id {
                self.active = Some(Session {
                    playback_id,
                    row_id: db.begin_listening_session(playback_id, wall)?,
                    clock: ListeningClock::default(),
                    checkpoint: now,
                });
                changed = true;
            }
        }
        if let Some(session) = self.active.as_mut() {
            let stopped = session.clock.running.is_some() && !playing;
            session.clock.sync(playing, now);
            if stopped
                || (playing
                    && now.saturating_duration_since(session.checkpoint) >= Duration::from_secs(5))
            {
                db.checkpoint_listening(session.row_id, session.clock.elapsed_ms(now), false)?;
                session.checkpoint = now;
                changed = true;
            }
        }
        Ok(changed)
    }

    pub(crate) fn finish(
        &mut self,
        db: &AppDatabase,
        now: Instant,
    ) -> Result<bool, ListeningError> {
        let changed = self.active.is_some();
        if let Some(session) = self.active.as_mut() {
            session.clock.sync(false, now);
            db.checkpoint_listening(session.row_id, session.clock.elapsed_ms(now), true)?;
        }
        self.active = None;
        Ok(changed)
    }
}

pub(crate) fn sync_from_shared(
    data: &crate::application::state::AppState,
    shared: &crate::player::SharedState,
) {
    use std::sync::atomic::Ordering;
    let active = data.playback.active_session_id.lock();
    let playing = shared.state.load() == crate::player::PlayerState::Playing
        && !shared.loading.is_loading.load(Ordering::Acquire);
    let result = data.playback.listening.lock().sync(
        &data.app_db,
        *active,
        playing,
        Instant::now(),
        super::now_epoch_secs(),
    );
    match result {
        Ok(false) => {}
        Ok(true) => data
            .changes
            .publish(&[crate::application::changes::Domain::Listening]),
        Err(error) => {
            // A previous session may have finalized before a later write failed.
            data.changes
                .publish(&[crate::application::changes::Domain::Listening]);
            log::warn!("Listening checkpoint failed: {error}");
        }
    }
}

pub(crate) fn finish(data: &crate::application::state::AppState) -> Result<(), ListeningError> {
    let changed = data
        .playback
        .listening
        .lock()
        .finish(&data.app_db, Instant::now())?;
    if changed {
        data.changes
            .publish(&[crate::application::changes::Domain::Listening]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, ListeningClock, ListeningState};

    #[test]
    fn paused_and_loading_time_do_not_count_and_repeated_sync_is_idempotent() {
        let t = Instant::now();
        let mut clock = ListeningClock::default();
        clock.sync(false, t);
        clock.sync(true, t + Duration::from_secs(10));
        clock.sync(true, t + Duration::from_secs(12));
        clock.sync(false, t + Duration::from_secs(14));
        clock.sync(false, t + Duration::from_secs(18));
        assert_eq!(clock.elapsed_ms(t + Duration::from_secs(100)), 4000);
        clock.sync(true, t + Duration::from_secs(100));
        assert_eq!(clock.elapsed_ms(t + Duration::from_secs(103)), 7000);
    }

    #[test]
    fn pause_resume_is_one_play_and_repeat_cycle_creates_another_record() {
        let db = crate::app_database::AppDatabase::in_memory().unwrap();
        let snapshot = crate::app_database::PlaybackRuntimeSnapshot {
            position_secs: Some(100.),
            duration_secs: Some(1000.),
            volume: Some(0.),
            device_id: None,
            exclusive_mode: false,
        };
        let id = db
            .start_playback_session("D:/music/test.flac", "playing", &snapshot)
            .unwrap();
        let t = Instant::now();
        let mut state = ListeningState::default();
        state.sync(&db, Some(id), true, t, 100).unwrap();
        state
            .sync(&db, Some(id), false, t + Duration::from_secs(3), 103)
            .unwrap();
        state
            .sync(&db, Some(id), true, t + Duration::from_secs(20), 120)
            .unwrap();
        state.finish(&db, t + Duration::from_secs(24)).unwrap();
        state.finish(&db, t + Duration::from_secs(25)).unwrap();
        let tracks = db.top_listened_tracks(6).unwrap();
        assert_eq!(tracks[0].play_count, 1);
        assert_eq!(tracks[0].listened_ms, 7000);
        state
            .sync(&db, Some(id), true, t + Duration::from_secs(30), 130)
            .unwrap();
        state
            .sync(&db, None, false, t + Duration::from_secs(36), 136)
            .unwrap();
        let tracks = db.top_listened_tracks(6).unwrap();
        assert_eq!(tracks[0].play_count, 2);
        assert_eq!(tracks[0].listened_ms, 13000);
    }
}

#[cfg(test)]
mod publication_tests {
    use super::*;
    use crate::application::{test_support::test_app_state_for_analysis, AppServices};
    use crate::player::PlayerState;

    #[test]
    fn listening_publication_follows_durable_changes_and_suppresses_unchanged_sync() {
        let dir = std::env::temp_dir().join(format!(
            "sumi-listening-revisions-{}",
            rand::random::<u64>()
        ));
        let state = test_app_state_for_analysis(&dir, 30, 1);
        let shared = std::sync::Arc::clone(&state.player_shared);
        let id = state
            .app_db
            .start_playback_session(
                "fixture.wav",
                "playing",
                &crate::app_database::PlaybackRuntimeSnapshot {
                    position_secs: None,
                    duration_secs: None,
                    volume: None,
                    device_id: None,
                    exclusive_mode: false,
                },
            )
            .unwrap();
        *state.playback.active_session_id.lock() = Some(id);
        shared.state.store(PlayerState::Playing);
        let services = AppServices::from_state(&state);
        let revision = || services.subscribe().unwrap().initial.listening;
        let before = revision();
        sync_from_shared(&state, &shared);
        let started = revision();
        assert!(started > before);
        sync_from_shared(&state, &shared);
        assert_eq!(revision(), started);
        shared.state.store(PlayerState::Paused);
        sync_from_shared(&state, &shared);
        let paused = revision();
        assert!(paused > started);
        sync_from_shared(&state, &shared);
        assert_eq!(revision(), paused);
        finish(&state).unwrap();
        let finished = revision();
        assert!(finished > paused);
        finish(&state).unwrap();
        assert_eq!(revision(), finished);
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

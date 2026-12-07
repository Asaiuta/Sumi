//! Restores persisted application ownership and playback session state.

use super::{AppError, playback::load, settings_file::SettingsFile, state::AppState};
use crate::{TrackId, app_database::QueueEntryRecord, player::PlayerState};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, atomic::Ordering};

pub(super) const PLAYBACK_CHECKPOINT_FILE: &str = "playback-resume.json";

pub(crate) fn restore_domain_state(state: &Arc<AppState>) {
    let restored = (|| -> Result<Option<u64>, AppError> {
        let user = state
            .app_db
            .active_ncm_account()?
            .map(|account| account.user_id as u64);
        state.app_db.reconcile_online_queue_account(user)?;
        Ok(state.app_db.heartbeat_user()?)
    })();
    match restored {
        Ok(user) => state
            .playback
            .heartbeat_user
            .store(user.unwrap_or(0), Ordering::Release),
        Err(error) => log::error!("Cannot restore online queue ownership: {error}"),
    }
    match state.app_db.latest_open_playback_session() {
        Ok(Some(session)) => {
            *state.playback.active_session_id.lock() = Some(session.session_id);
            log::info!(
                "Recovered active playback session {} for '{}'",
                session.session_id,
                session.source_path
            );
        }
        Ok(None) => {}
        Err(error) => log::warn!("Failed to restore active playback session: {error}"),
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct PlaybackCheckpoint {
    entry_id: i64,
    track: Option<TrackId>,
    path: Option<String>,
    position: f64,
}

impl PlaybackCheckpoint {
    fn store(state: &AppState) -> SettingsFile<Self> {
        SettingsFile::load(
            state
                .runtime_paths
                .app_data_dir
                .join(PLAYBACK_CHECKPOINT_FILE),
        )
    }

    fn matches(&self, entry: &QueueEntryRecord) -> bool {
        self.entry_id == entry.entry_id
            && match self.track {
                Some(track) => entry.track_id() == Some(track),
                None => entry.track_id().is_none() && self.path.as_deref() == entry.source.path(),
            }
    }
}

pub(super) fn save_playback_checkpoint(state: &AppState) -> Result<(), AppError> {
    let shared = &state.player_shared;
    let Some(id) = shared.current_queue_entry_id() else {
        return Ok(());
    };
    if shared.loading.is_loading.load(Ordering::Acquire) || shared.duration_secs() <= 0.0 {
        return Ok(());
    }
    let active_path = shared.track_identity().current_path.clone();
    let Some(entry) = state.app_db.queue_entry_by_id("active", id)? else {
        return Ok(());
    };
    if active_path.is_none() || active_path.as_deref() != entry.source.path() {
        return Ok(());
    }
    let position = shared.current_time_secs();
    let position = if position.is_finite() && position > 0.0 && position < shared.duration_secs() {
        position
    } else {
        0.0
    };
    let track = entry.track_id();
    PlaybackCheckpoint::store(state)
        .change(
            |value| {
                *value = PlaybackCheckpoint {
                    entry_id: id,
                    track,
                    path: if track.is_none() { active_path } else { None },
                    position,
                };
                Ok(())
            },
            |_| {},
        )
        .map_err(AppError::Failed)?;
    Ok(())
}

pub(super) fn restore_playback(
    state: &Arc<AppState>,
    autoplay: bool,
    remember_progress: bool,
) -> Result<(), AppError> {
    state.closing.check()?;
    if !(autoplay || remember_progress) || state.playback.intent.load(Ordering::Acquire) != 0 {
        return Ok(());
    }
    let Some(id) = state.player_shared.current_queue_entry_id() else {
        return Ok(());
    };
    let Some(entry) = state.app_db.queue_entry_by_id("active", id)? else {
        return Ok(());
    };
    let checkpoint = PlaybackCheckpoint::store(state).get();
    let position =
        if remember_progress && checkpoint.matches(&entry) && checkpoint.position.is_finite() {
            checkpoint.position.max(0.0)
        } else {
            0.0
        };
    let transport = if autoplay {
        PlayerState::Playing
    } else {
        PlayerState::Paused
    };
    load::restore_queue_entry(state, entry, transport, position)
}

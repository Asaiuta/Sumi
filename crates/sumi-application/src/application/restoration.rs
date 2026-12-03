//! Restores persisted application ownership and playback session state.

use super::{state::AppState, AppError};
use std::sync::{atomic::Ordering, Arc};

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

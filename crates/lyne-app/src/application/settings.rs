//! Typed settings operations shared by native and HTTP clients. The existing
//! coordinator remains the only writer of desired/effective settings.

use super::{jobs::Ticket, AppError, AppServices};
use crate::{
    audio_settings::{AudioSettingsCommitError, AudioSettingsSnapshot},
    settings::PersistentSettingsUpdate,
};
use std::collections::HashMap;
use tokio::sync::watch;

pub(crate) fn spawn_preview_supervisor(
    state: &std::sync::Arc<super::state::AppState>,
) -> tokio::task::JoinHandle<()> {
    let services = AppServices::from_state(state);
    let cancel = state.closing.clone();
    let mut updates = state.audio_settings.subscribe();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(1));
        let mut fir_timer = tokio::time::interval(std::time::Duration::from_millis(100));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        fir_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let (needs_reconciliation, pending) = {
                let snapshot = updates.borrow_and_update();
                let pending = snapshot.apply_status.values().any(|status| {
                    status.state == crate::audio_settings::AudioSettingsApplyState::Pending
                });
                let needed = snapshot.active_preview.is_some()
                    || pending
                    || snapshot.apply_status.values().any(|status| {
                        matches!(
                            status.state,
                            crate::audio_settings::AudioSettingsApplyState::NextTrack
                                | crate::audio_settings::AudioSettingsApplyState::RestartOutput
                        )
                    });
                (needed, pending)
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                changed = updates.changed() => {
                    if changed.is_err() { break; }
                    continue;
                }
                _ = fir_timer.tick(), if pending => {}
                _ = timer.tick(), if needs_reconciliation && !pending => {}
            }
            match services.settings().snapshot() {
                Ok(ticket) => {
                    if let Err(error) = ticket.result().await {
                        log::warn!("Settings reconciliation failed: {error}");
                    }
                }
                Err(AppError::Closing) => break,
                Err(AppError::Busy) => {} // A later tick reconciles the latest receipts.
                Err(error) => log::warn!("Settings reconciliation unavailable: {error}"),
            }
        }
    })
}

#[derive(Clone)]
pub struct SettingsService(AppServices);

pub enum PreviewPatch {
    Volume(f32),
    EqBands(HashMap<String, f64>),
    Equalizer { bands: [f64; 10], preamp_db: f64 },
}

pub struct PreviewResult {
    pub accepted: bool,
    pub snapshot: AudioSettingsSnapshot,
}

impl SettingsService {
    pub fn backup_settings(
        &self,
    ) -> Result<Ticket<(crate::config::EngineSettings, super::online::OnlineSettings)>, AppError>
    {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            Ok((
                owned.audio_settings.persisted(),
                owned.online.online_settings.get(),
            ))
        })
    }

    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn subscribe(&self) -> Result<watch::Receiver<AudioSettingsSnapshot>, AppError> {
        Ok(self.0.state()?.audio_settings.subscribe())
    }

    pub fn snapshot(&self) -> Result<Ticket<AudioSettingsSnapshot>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut player = owned.player.lock();
            owned.audio_settings.reconcile_runtime(&player);
            owned.audio_settings.expire_previews(&mut player);
            Ok(owned.audio_settings.snapshot())
        })
    }

    /// Domain conflicts preserve their fields and authoritative snapshot.
    pub fn commit(
        &self,
        settings: PersistentSettingsUpdate,
        base_revision: Option<u64>,
        preview_session_id: Option<String>,
    ) -> Result<Ticket<Result<AudioSettingsSnapshot, AudioSettingsCommitError>>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut player = owned.player.lock();
            Ok(owned.audio_settings.commit(
                &mut player,
                settings,
                base_revision,
                preview_session_id.as_deref(),
            ))
        })
    }

    pub fn preview(
        &self,
        session_id: String,
        seq: u64,
        patch: PreviewPatch,
    ) -> Result<Ticket<PreviewResult>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut player = owned.player.lock();
            let (accepted, snapshot) = match patch {
                PreviewPatch::Volume(volume) => {
                    owned
                        .audio_settings
                        .preview_volume(&mut player, &session_id, seq, volume)
                }
                PreviewPatch::Equalizer { bands, preamp_db } => owned
                    .audio_settings
                    .preview_equalizer(&mut player, &session_id, seq, bands, preamp_db),
                PreviewPatch::EqBands(bands) => {
                    owned
                        .audio_settings
                        .preview_eq_bands(&mut player, &session_id, seq, bands)
                }
            }
            .map_err(AppError::InvalidInput)?;
            Ok(PreviewResult { accepted, snapshot })
        })
    }

    pub fn cancel_preview(
        &self,
        session_id: String,
    ) -> Result<Ticket<AudioSettingsSnapshot>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let mut player = owned.player.lock();
            owned
                .audio_settings
                .cancel_preview(&mut player, &session_id)
                .map_err(AppError::InvalidInput)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn preview_order_and_latest_subscription_survive_without_http() {
        let directory =
            std::env::temp_dir().join(format!("lyne-settings-api-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let settings = services.settings();
        let receiver = settings.subscribe().unwrap();
        let first = settings
            .preview("native".into(), 2, PreviewPatch::Volume(0.2))
            .unwrap();
        let stale = settings
            .preview("native".into(), 1, PreviewPatch::Volume(0.9))
            .unwrap();
        let first = first.blocking_result().unwrap();
        let stale = stale.blocking_result().unwrap();
        assert!(first.accepted);
        assert!(!stale.accepted);
        assert_eq!(stale.snapshot.state_revision, first.snapshot.state_revision);
        assert_eq!(
            receiver.borrow().state_revision,
            first.snapshot.state_revision
        );
        let cancelled = settings
            .cancel_preview("native".into())
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(cancelled.active_preview.is_none());
        assert!(cancelled.state_revision > first.snapshot.state_revision);
        owner.shutdown().unwrap();
        assert!(matches!(settings.snapshot(), Err(AppError::Closing)));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn queued_commits_keep_conflicts_and_persist_after_caller_drops_ticket() {
        let directory =
            std::env::temp_dir().join(format!("lyne-settings-commit-{}", rand::random::<u64>()));
        let options = AppOptions::in_directory(&directory);
        let (owner, services) = AppRuntime::start(options.clone()).unwrap();
        let settings = services.settings();
        let initial = settings.snapshot().unwrap().blocking_result().unwrap();
        let update = |volume| PersistentSettingsUpdate {
            volume: Some(volume),
            ..Default::default()
        };
        let committed = settings
            .commit(update(0.3), Some(initial.revision), None)
            .unwrap();
        let conflicting = settings
            .commit(update(0.9), Some(initial.revision), None)
            .unwrap();
        let committed = committed.blocking_result().unwrap().unwrap();
        match conflicting.blocking_result().unwrap() {
            Err(AudioSettingsCommitError::Conflict { fields, snapshot }) => {
                assert!(fields.iter().any(|field| field == "volume"));
                assert_eq!(snapshot.revision, committed.revision);
            }
            other => panic!("expected typed conflict, got {other:?}"),
        }
        drop(
            settings
                .commit(update(0.6), Some(committed.revision), None)
                .unwrap(),
        );
        owner.shutdown().unwrap();
        let (owner, services) = AppRuntime::start(options).unwrap();
        assert_eq!(
            services
                .settings()
                .snapshot()
                .unwrap()
                .blocking_result()
                .unwrap()
                .desired
                .volume,
            0.6
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

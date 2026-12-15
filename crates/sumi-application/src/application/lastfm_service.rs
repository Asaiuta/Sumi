use super::{AppError, AppServices, jobs::Ticket};
use crate::application::{
    lastfm_api::LastFmCredentials,
    lastfm_integration::{AuthorizationRequest, LastFmIntegrationError, LastFmStatus},
    lastfm_settings::LastFmSettings,
};
use std::{sync::Arc, time::Duration};
use tokio::task::JoinHandle;

#[derive(Clone)]
pub struct LastFmService(AppServices);

impl LastFmService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn settings(&self) -> Result<Ticket<LastFmSettings>, AppError> {
        let state = self.0.state()?;
        let owner = state.clone();
        state
            .control
            .submit(move || Ok(owner.lastfm_settings.get()))
    }

    pub fn save_settings(
        &self,
        settings: LastFmSettings,
    ) -> Result<Ticket<LastFmSettings>, AppError> {
        let owner = self.0.state()?;
        let state = owner.clone();
        owner.control.submit(move || {
            let saved = state
                .lastfm_settings
                .change(
                    |value| {
                        *value = settings;
                        Ok(())
                    },
                    |_| {},
                )
                .map_err(AppError::Failed)?;
            state
                .lastfm
                .set_scrobbling_enabled(saved.enabled && saved.scrobble_enabled);
            state
                .lastfm
                .set_love_sync_enabled(saved.enabled && saved.love_sync_enabled);
            state.changes.publish(&[super::changes::Domain::Providers]);
            Ok(saved)
        })
    }

    pub fn status(&self) -> Result<LastFmStatus, AppError> {
        Ok(self.0.state()?.lastfm.status())
    }

    pub fn request_authorization(&self) -> Result<Ticket<AuthorizationRequest>, AppError> {
        let state = self.0.state()?;
        let integration = Arc::clone(&state.lastfm);
        state.lastfm_jobs.spawn(async move {
            integration
                .request_authorization()
                .await
                .map_err(map_integration_error)
        })
    }

    pub fn complete_authorization(
        &self,
        generation: u64,
    ) -> Result<Ticket<LastFmStatus>, AppError> {
        let state = self.0.state()?;
        let integration = Arc::clone(&state.lastfm);
        state.lastfm_jobs.spawn(async move {
            integration
                .complete_authorization(generation)
                .await
                .map_err(map_integration_error)
        })
    }

    pub fn cancel_authorization(&self, generation: u64) -> Result<(), AppError> {
        self.0
            .state()?
            .lastfm
            .cancel_authorization(generation)
            .map_err(map_integration_error)
    }

    pub fn disconnect(&self) -> Result<(), AppError> {
        self.0
            .state()?
            .lastfm
            .disconnect()
            .map_err(map_integration_error)
    }
}

fn map_integration_error(error: LastFmIntegrationError) -> AppError {
    match error {
        LastFmIntegrationError::Cancelled => AppError::Cancelled,
        LastFmIntegrationError::MissingCredentials => {
            AppError::Unauthorized("Last.fm credentials are not configured".into())
        }
        LastFmIntegrationError::TimedOut => {
            AppError::Timeout("Last.fm authorization timed out".into())
        }
        LastFmIntegrationError::StaleGeneration | LastFmIntegrationError::AuthorizationNotReady => {
            AppError::Conflict(error.to_string())
        }
        LastFmIntegrationError::Storage
        | LastFmIntegrationError::InvalidStoredData
        | LastFmIntegrationError::StoredDataTooLarge => AppError::Failed(error.to_string()),
        LastFmIntegrationError::Api(_) => AppError::Upstream("Last.fm request failed".into()),
        LastFmIntegrationError::GenerationExhausted => AppError::Failed(error.to_string()),
        LastFmIntegrationError::OutboxFull => AppError::Busy,
    }
}

pub(crate) fn credentials_from_build() -> Option<Arc<LastFmCredentials>> {
    let (api_key, shared_secret) = (
        option_env!("SUMI_LASTFM_API_KEY")?,
        option_env!("SUMI_LASTFM_SHARED_SECRET")?,
    );
    LastFmCredentials::new(api_key, shared_secret)
        .ok()
        .map(Arc::new)
}

pub(crate) fn spawn_retry_supervisor(state: Arc<super::state::AppState>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;

        loop {
            tokio::select! {
                _ = state.closing.cancelled() => break,
                _ = interval.tick() => {}
            }
            if !state.lastfm_settings.get().enabled || !state.lastfm.can_flush_pending() {
                continue;
            }

            let integration = Arc::clone(&state.lastfm);
            if let Err(error) = state.lastfm_jobs.spawn(async move {
                if let Err(error) = integration.flush_pending().await {
                    log::debug!("Last.fm outbox retry was not accepted: {error}");
                }
                Ok(())
            }) {
                log::debug!("Last.fm outbox retry was not admitted: {error}");
            }
        }
    })
}

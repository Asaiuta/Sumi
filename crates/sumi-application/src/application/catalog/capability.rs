//! Provider capability and authenticated playback boundary.
//!
//! `PublicCatalogService` remains strictly anonymous for QQ/Kugou search,
//! collections, and lyrics. Authenticated QQ/Kugou stream resolution runs
//! through `AuthorizedCatalogService` using DPAPI-protected provider accounts
//! isolated from NCM's account revision.

use super::{Provider, ResolvedCatalogStream};
use crate::{
    TrackId,
    application::{
        AppError, AppServices,
        jobs::{Cancellation, Ticket},
    },
    stream_quality::QualityPreference,
    track_metadata::ProviderTrackMetadata,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProviderCapabilities {
    pub anonymous_search: bool,
    pub anonymous_lyrics: bool,
    pub anonymous_stream_attempt: bool,
    pub official_authorized_stream: bool,
}

impl Provider {
    pub const fn capabilities(self) -> ProviderCapabilities {
        match self {
            Self::Ncm => ProviderCapabilities {
                anonymous_search: false,
                anonymous_lyrics: false,
                anonymous_stream_attempt: false,
                official_authorized_stream: false,
            },
            Self::Qq | Self::Kugou => ProviderCapabilities {
                anonymous_search: true,
                anonymous_lyrics: true,
                anonymous_stream_attempt: true,
                official_authorized_stream: false,
            },
        }
    }
}

/// Non-secret identity captured by a future provider account session.
///
/// The credential itself belongs to a provider-owned adapter and is never part
/// of this request, queue metadata, diagnostics or serialized track data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderAccountIdentity {
    pub provider: Provider,
    pub account_id: String,
    pub revision: u64,
}

impl ProviderAccountIdentity {
    pub fn new(
        provider: Provider,
        account_id: impl Into<String>,
        revision: u64,
    ) -> Result<Self, AppError> {
        let account_id = account_id.into();
        if account_id.trim().is_empty() || account_id.len() > 256 {
            return Err(AppError::InvalidInput(
                "Provider account identity must be 1..=256 bytes".into(),
            ));
        }
        Ok(Self {
            provider,
            account_id,
            revision,
        })
    }
}

pub struct AuthorizedStreamRequest {
    pub identity: ProviderAccountIdentity,
    pub track_id: TrackId,
    pub metadata: ProviderTrackMetadata,
    pub requested_level: Option<QualityPreference>,
}

#[derive(Clone)]
pub struct AuthorizedCatalogService(AppServices);

impl AuthorizedCatalogService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    /// Resolves a QQ/Kugou stream using the active provider account (with
    /// anonymous fallback when signed out) and optional verified local download reuse.
    pub fn resolve_active_stream(
        &self,
        track_id: TrackId,
        metadata: Option<ProviderTrackMetadata>,
        requested_level: Option<QualityPreference>,
        allow_local_reuse: bool,
        cancel: Cancellation,
    ) -> Result<Ticket<ResolvedCatalogStream>, AppError> {
        if track_id.ncm().is_some() {
            return Err(AppError::InvalidInput(
                "NCM streams must use the NCM playback resolver".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = std::sync::Arc::clone(&state);
        state.online.jobs.spawn_drain(async move {
            crate::application::provider_accounts::resolve_provider_stream(
                &owned,
                track_id,
                metadata,
                requested_level,
                allow_local_reuse,
                &cancel,
            )
            .await
        })
    }

    /// Resolves a QQ/Kugou stream bound to a specific non-secret provider account
    /// identity and revision. Rejects mismatches if the active account changed.
    pub fn resolve_stream(
        &self,
        request: AuthorizedStreamRequest,
        cancel: Cancellation,
    ) -> Result<Ticket<ResolvedCatalogStream>, AppError> {
        cancel.check()?;
        if request.identity.provider != Provider::for_track(request.track_id) {
            return Err(AppError::InvalidInput(
                "Provider account identity does not match the track".into(),
            ));
        }
        let account_provider = match request.identity.provider {
            Provider::Qq => crate::app_database::AccountProvider::Qq,
            Provider::Kugou => crate::app_database::AccountProvider::Kugou,
            Provider::Ncm => {
                return Err(AppError::InvalidInput(
                    "NCM streams must use the NCM playback resolver".into(),
                ));
            }
        };
        let state = self.0.state()?;
        let owned = std::sync::Arc::clone(&state);
        state.online.jobs.spawn_drain(async move {
            let db_state = std::sync::Arc::clone(&owned);
            let (active, revision) = owned
                .db_jobs
                .clone()
                .spawn_blocking(move |c| {
                    c.check()?;
                    db_state
                        .app_db
                        .active_provider_account(account_provider)
                        .map_err(AppError::from)
                })?
                .result()
                .await?;
            let Some(active) = active.filter(|r| r.summary.has_credentials) else {
                return Err(AppError::Unauthorized(format!(
                    "{} account is not signed in",
                    request.identity.provider.label()
                )));
            };
            if active.summary.account_id != request.identity.account_id
                || revision != request.identity.revision
            {
                return Err(AppError::Conflict(format!(
                    "{} account changed while preparing playback",
                    request.identity.provider.label()
                )));
            }
            crate::application::provider_accounts::resolve_provider_stream(
                &owned,
                request.track_id,
                Some(request.metadata),
                request.requested_level,
                true,
                &cancel,
            )
            .await
        })
    }
}

impl Provider {
    fn label(self) -> &'static str {
        match self {
            Self::Ncm => "NCM",
            Self::Qq => "QQ Music",
            Self::Kugou => "Kugou",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_capabilities_do_not_claim_unapproved_authorized_playback() {
        for provider in [Provider::Qq, Provider::Kugou] {
            let capabilities = provider.capabilities();
            assert!(capabilities.anonymous_search);
            assert!(capabilities.anonymous_lyrics);
            assert!(capabilities.anonymous_stream_attempt);
            assert!(!capabilities.official_authorized_stream);
        }
    }

    #[test]
    fn provider_identity_is_bounded_and_non_secret() {
        assert!(ProviderAccountIdentity::new(Provider::Qq, "uin-1", 7).is_ok());
        assert!(ProviderAccountIdentity::new(Provider::Qq, "", 7).is_err());
        assert!(ProviderAccountIdentity::new(Provider::Qq, "x".repeat(257), 7).is_err());
        let identity = ProviderAccountIdentity::new(Provider::Kugou, "account", 2).unwrap();
        let debug = format!("{identity:?}");
        assert!(!debug.contains("cookie"));
        assert!(!debug.contains("token"));
    }
}

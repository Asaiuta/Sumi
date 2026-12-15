//! Provider capability and official-authorization boundary.
//!
//! QQ/Kugou public catalog work is intentionally anonymous. This module is the
//! typed seam for a future provider-issued authorization adapter; it must not
//! grow a cookie, web session, device secret or private-protocol token field.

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

    /// Future provider-issued playback entry point.
    ///
    /// The adapter is deliberately unavailable until a provider documents and
    /// approves the desktop authorization, ticket, transport and usage terms.
    /// Keeping this boundary separate prevents the anonymous public resolver
    /// from acquiring ambient credentials.
    pub fn resolve_stream(
        &self,
        request: AuthorizedStreamRequest,
        cancel: Cancellation,
    ) -> Result<Ticket<ResolvedCatalogStream>, AppError> {
        let _ = &self.0;
        cancel.check()?;
        if request.identity.provider != Provider::for_track(request.track_id) {
            return Err(AppError::InvalidInput(
                "Provider account identity does not match the track".into(),
            ));
        }
        Err(AppError::Unauthorized(format!(
            "{} official playback authorization is not configured",
            request.identity.provider.label()
        )))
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

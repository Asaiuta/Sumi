//! Provider-neutral catalog identities, bounded requests, and response parsing.
//!
//! Search spans all providers; PublicCatalogService owns anonymous QQ/Kugou assets.
//! NetEase account-bound collection and asset work stays with its NCM services.
//! Request cancellation and response normalization stay at this application
//! boundary; callers receive normalized metadata rather than provider payloads.

mod capability;
mod collection_service;
mod collections;
mod kugou_variants;
mod pagination;
mod parsers;
mod public;
mod service;
pub(crate) mod stream;
mod types;

pub use capability::{
    AuthorizedCatalogService, AuthorizedStreamRequest, ProviderAccountIdentity,
    ProviderCapabilities,
};
pub use collections::{
    CatalogCollectionPage, CollectionContinuation, CollectionPageRequest, CollectionQuery,
    CollectionSection,
};
pub(crate) use pagination::ParsedCatalogPage;
pub use pagination::{CatalogPage, CatalogPageRequest, CatalogPosition, Continuation};
pub use public::PublicCatalogService;
pub use service::CatalogService;
pub use stream::ResolvedCatalogStream;
pub use stream::lyrics::{CatalogLyricsRequest, ResolvedCatalogLyrics};
pub use types::{
    CatalogCollection, CatalogEntry, CatalogId, CatalogKind, CatalogQuery, CatalogTrack,
    CollectionId, CollectionKind, CollectionReference, NcmTrackDetails, Provider, TrackDisplay,
};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("Search keywords must not be empty")]
    EmptyKeywords,
    #[error("Page size must be greater than zero")]
    InvalidPageSize,
    #[error("Collection identity is invalid")]
    InvalidCollectionId,
    #[error("The response does not match the requested catalog category")]
    UnexpectedResponseShape,
    #[error("Continuation belongs to a different catalog query")]
    ContinuationMismatch,
    #[error("The provider returned a page that exceeds the local result budget")]
    PageTooLarge,
    #[error("The provider page position overflowed")]
    PositionOverflow,
    #[error("A normalized result does not match the requested provider or category")]
    EntryIdentityMismatch,
    #[error("The provider repeated a page without returning any new catalog identities")]
    RepeatedPage,
}

pub(crate) fn catalog_error(error: CatalogError) -> crate::application::AppError {
    use crate::application::AppError;

    match error {
        CatalogError::ContinuationMismatch => AppError::Conflict(error.to_string()),
        CatalogError::InvalidPageSize | CatalogError::EmptyKeywords => {
            AppError::InvalidInput(error.to_string())
        }
        _ => AppError::Upstream(error.to_string()),
    }
}

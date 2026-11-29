//! Provider-neutral catalog identities, bounded requests, and response parsing.
//!
//! Search, collection pages, and lyrics share validated provider identities.
//! Request cancellation and response normalization stay at this application
//! boundary; callers receive normalized metadata rather than provider payloads.

mod collection_service;
mod collections;
mod pagination;
mod parsers;
mod service;
pub(crate) mod stream;
mod types;

pub use collections::{
    CatalogCollectionPage, CollectionContinuation, CollectionPageRequest, CollectionQuery,
    CollectionSection,
};
pub(crate) use pagination::ParsedCatalogPage;
pub use pagination::{CatalogPage, CatalogPageRequest, CatalogPosition, Continuation};
pub use parsers::{parse_kugou_page, parse_qq_page};
pub use service::CatalogService;
pub use stream::ResolvedCatalogStream;
pub use types::{
    CatalogCollection, CatalogEntry, CatalogId, CatalogKind, CatalogQuery, CatalogTrack,
    CollectionId, CollectionKind, CollectionReference, KugouQuality, KugouQualityHash, Provider,
    ProviderTrackMetadata,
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

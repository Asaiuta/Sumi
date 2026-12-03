//! Native NCM HTTP, cookie, and cryptographic transport.
//!
//! Endpoint payload construction lives in this crate. Application services own
//! account selection, business policy, and conversion into application DTOs.

mod client;
mod crypto;
mod endpoints;
mod error;
mod query;
mod xeapi;

pub use client::{NcmApiClient, NcmApiResponse, NcmCrypto, NcmRequestOptions};
pub use error::NcmApiError;
pub use query::NcmQuery;

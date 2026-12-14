//! Native NCM HTTP, cookie, and cryptographic transport.
//!
//! Endpoint payload construction lives in this crate. Application services own
//! account selection, business policy, and conversion into application DTOs.

mod client;
mod crypto;
mod endpoints;
mod error;
mod ncbl;
mod query;
mod scrobble;
mod xeapi;

pub use client::{NcmApiClient, NcmApiResponse, NcmCrypto, NcmRequestOptions, ncm_redirect_policy};
pub use error::NcmApiError;
pub use query::NcmQuery;
pub use scrobble::{NcmScrobbleReport, NcmScrobbleResourceKind, NcmScrobbleSourceKind};

/// Whether the input contains a signed-in NetEase session cookie.
pub fn has_login_cookie(cookie: &str) -> bool {
    client::parse_cookie(cookie)
        .get("MUSIC_U")
        .is_some_and(|value| !value.is_empty())
}

/// Merge account cookies from Set-Cookie headers into a request cookie string.
/// A response counts as a new credential only if it supplies MUSIC_U.
pub fn merge_login_cookie(existing: &str, set_cookie: &[String]) -> Option<String> {
    let patch: std::collections::BTreeMap<_, _> = set_cookie
        .iter()
        .filter_map(|header| header.split(';').next())
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(key, _)| matches!(*key, "MUSIC_U" | "__csrf" | "NMTID" | "MUSIC_A"))
        .collect();
    if patch.get("MUSIC_U").is_none_or(|value| value.is_empty()) {
        return None;
    }
    let mut cookies: std::collections::BTreeMap<_, _> =
        client::parse_cookie(existing).into_iter().collect();
    for (key, value) in patch {
        if value.is_empty() {
            cookies.remove(key);
        } else {
            cookies.insert(key.to_owned(), value.to_owned());
        }
    }
    Some(
        cookies
            .into_iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

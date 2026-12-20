//! Kugou endpoints using caller-supplied HTTP clients.
//! Account selection, persistence, and playback policy belong to the application.

pub mod auth;
pub mod catalog;
pub mod comments;
pub mod lyrics;
pub mod stream;

pub use sumi_provider_http::ApiError;

use md5::{Digest, Md5};
use serde_json::Value;
use std::collections::BTreeMap;

mod crypto;
mod gateway;

pub use crypto::KugouEdition;

const ANDROID_APP_ID: &str = "1005";
const ANDROID_CLIENT_VERSION: &str = "20489";
const ANDROID_SIGNING_SALT: &str = "OIlwieks28dk2k092lksi2UIkp";

/// Signs parameters in key order followed by the exact request body.
/// Parameters must not yet contain the resulting `signature` field.
fn android_signature(params: &BTreeMap<String, String>, body: &str) -> String {
    let query = params
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<String>();
    md5_hex(&format!(
        "{ANDROID_SIGNING_SALT}{query}{body}{ANDROID_SIGNING_SALT}"
    ))
}

pub(crate) fn sign_params_key(client_time: u64) -> String {
    md5_hex(&format!(
        "{ANDROID_APP_ID}{ANDROID_SIGNING_SALT}{ANDROID_CLIENT_VERSION}{client_time}"
    ))
}

fn md5_hex(value: &str) -> String {
    format!("{:x}", Md5::digest(value.as_bytes()))
}

pub(crate) fn validate_business_status(payload: &Value) -> Result<(), ApiError> {
    let code = ["error_code", "errcode", "err_code"]
        .iter()
        .find_map(|field| payload.get(field).and_then(Value::as_i64))
        .unwrap_or_default();
    if code != 0 && code != 200 {
        return Err(ApiError::Upstream(format!(
            "Kugou request returned error code {code}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::android_signature;
    use std::collections::BTreeMap;

    #[test]
    fn signature_matches_the_kugou_android_protocol_vector() {
        let query = BTreeMap::from([
            ("appid".into(), "1005".into()),
            ("mixsongid".into(), "track".into()),
        ]);
        assert_eq!(
            android_signature(&query, ""),
            "05370f5771a7e8dcf9e0271772b465c5"
        );
    }
}

use crate::ApiError;
use crate::{
    auth::KugouAccountSecret,
    crypto,
    gateway::{self, GatewayRequest},
    validate_business_status,
};
use md5::{Digest, Md5};
use reqwest::{Client, Method};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};
use sumi_provider_http as http;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    K128,
    K320,
    Flac,
    Flac24,
}

impl Quality {
    fn kugou_name(self) -> &'static str {
        match self {
            Self::K128 => "128",
            Self::K320 => "320",
            Self::Flac => "flac",
            Self::Flac24 => "high",
        }
    }
}

/// Keep one device identifier across all quality attempts for a track.
pub struct AuthenticatedRequest<'a> {
    secret: &'a KugouAccountSecret,
    dfid: String,
    endpoint: String,
}

impl<'a> AuthenticatedRequest<'a> {
    pub fn new(secret: &'a KugouAccountSecret) -> Self {
        let dfid = if secret.dfid.trim().is_empty() || secret.dfid.trim() == "-" {
            crypto::random_lower(24)
        } else {
            secret.dfid.clone()
        };
        Self {
            secret,
            dfid,
            endpoint: format!("{}/v5/url", gateway::ENDPOINT),
        }
    }

    pub async fn fetch(
        &self,
        client: &Client,
        candidate_hash: [u8; 16],
        quality: Quality,
        album_id: Option<&str>,
        album_audio_id: Option<&str>,
    ) -> Result<Option<String>, ApiError> {
        let secret = self.secret;
        let edition = secret.edition;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| {
                ApiError::Failed(format!("System clock is before Unix epoch: {error}"))
            })?
            .as_secs();
        let hash_hex = hex::encode(candidate_hash);
        let key = crypto::sign_key(edition, &hash_hex, &secret.mid, &secret.userid);
        let mut params = BTreeMap::from([
            ("album_id".into(), album_id.unwrap_or("0").to_owned()),
            ("area_code".into(), "1".into()),
            ("hash".into(), hash_hex),
            ("ssa_flag".into(), "is_fromtrack".into()),
            ("version".into(), "11430".into()),
            ("page_id".into(), edition.stream_page_id().into()),
            ("quality".into(), quality.kugou_name().into()),
            (
                "album_audio_id".into(),
                album_audio_id.unwrap_or("0").to_owned(),
            ),
            ("behavior".into(), "play".into()),
            ("userid".into(), secret.userid.clone()),
            ("token".into(), secret.token.clone()),
            ("pid".into(), edition.stream_pid().into()),
            ("cmd".into(), "26".into()),
            ("pidversion".into(), "3001".into()),
            ("IsFreePart".into(), "0".into()),
            ("ppage_id".into(), edition.stream_ppage_id().into()),
            ("cdnBackup".into(), "1".into()),
            ("module".into(), String::new()),
            ("appid".into(), edition.appid().into()),
            ("clientver".into(), "11430".into()),
            ("clienttime".into(), now.to_string()),
            ("dfid".into(), self.dfid.clone()),
            ("mid".into(), secret.mid.clone()),
            ("uuid".into(), "-".into()),
            ("key".into(), key),
        ]);
        let signature = crypto::android_signature_for(edition, &params, "");
        params.insert("signature".into(), signature);

        let response = client
            .get(&self.endpoint)
            .query(&params)
            .header(
                "User-Agent",
                "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
            )
            .header("x-router", "trackercdn.kugou.com")
            .header("dfid", &self.dfid)
            .header("mid", &secret.mid)
            .header("clienttime", now.to_string())
            .header("kg-rc", "1")
            .header("kg-thash", "5d816a0")
            .header("kg-rec", "1")
            .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F")
            .send()
            .await
            .map_err(|error| {
                ApiError::Upstream(format!(
                    "Kugou authenticated stream request failed: {error}"
                ))
            })?;
        let text = http::decode_text(response, "Kugou stream").await?;
        let trimmed = text
            .trim()
            .strip_prefix("<!--KG_TAG_RES_START-->")
            .unwrap_or(text.trim())
            .trim()
            .strip_suffix("<!--KG_TAG_RES_END-->")
            .unwrap_or(text.trim())
            .trim();
        let payload: Value = serde_json::from_str(trimmed).map_err(|error| {
            ApiError::Upstream(format!("Invalid Kugou stream response: {error}"))
        })?;
        let err_code = ["error_code", "errcode", "err_code"]
            .iter()
            .find_map(|field| payload.get(field).and_then(Value::as_i64))
            .unwrap_or_default();
        if matches!(err_code, 20017 | 20018) {
            return Err(ApiError::Unauthorized(format!(
                "Kugou session rejected stream request (code {err_code})"
            )));
        }
        validate_business_status(&payload)?;
        Ok(read_kugou_stream_url(&payload))
    }
}

pub async fn fetch_anonymous(
    client: &Client,
    candidate_hash: [u8; 16],
    quality: Quality,
    album_id: Option<&str>,
    album_audio_id: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let mut request = GatewayRequest::new(Method::GET, format!("{}/v5/url", gateway::ENDPOINT))?;
    let key = kugou_url_key(&candidate_hash, request.client_id());
    request.router = Some("trackercdn.kugou.com");
    request.query.extend([
        ("album_id".into(), album_id.unwrap_or("0").to_owned()),
        ("area_code".into(), "1".into()),
        ("hash".into(), hex::encode(candidate_hash)),
        ("ssa_flag".into(), "is_fromtrack".into()),
        ("version".into(), "11430".into()),
        ("page_id".into(), "151369488".into()),
        ("quality".into(), quality.kugou_name().into()),
        (
            "album_audio_id".into(),
            album_audio_id.unwrap_or("0").to_owned(),
        ),
        ("behavior".into(), "play".into()),
        ("userid".into(), "0".into()),
        ("pid".into(), "2".into()),
        ("cmd".into(), "26".into()),
        ("pidversion".into(), "3001".into()),
        ("IsFreePart".into(), "0".into()),
        ("ppage_id".into(), "463467626,350369493,788954147".into()),
        ("cdnBackup".into(), "1".into()),
        ("module".into(), String::new()),
        ("key".into(), key),
    ]);
    let payload = request.send(client).await?;
    Ok(read_kugou_stream_url(&payload))
}

fn kugou_url_key(hash: &[u8; 16], mid: &str) -> String {
    let hash = hex::encode(hash);
    let mut digest = Md5::new();
    digest.update(format!("{hash}57ae12eb6890223e355ccfcb74edf70d1005{mid}0"));
    format!("{:x}", digest.finalize())
}

fn read_kugou_stream_url(payload: &Value) -> Option<String> {
    if let Some(url) = extract_url_fields(payload) {
        return Some(url);
    }
    let data = payload.get("data")?;
    let rows = data
        .as_array()
        .map_or_else(|| std::slice::from_ref(data), |rows| rows.as_slice());
    for row in rows {
        if let Some(url) = extract_url_fields(row) {
            return Some(url);
        }
    }
    None
}

fn extract_url_fields(row: &Value) -> Option<String> {
    if row.get("extName").and_then(Value::as_str) == Some("mp4") {
        return None;
    }
    if row
        .get("priv_status")
        .and_then(Value::as_i64)
        .is_some_and(|status| status == 0)
        && row.get("url").is_none()
        && row.get("backup_url").is_none()
    {
        return None;
    }
    for field in ["url", "backup_url"] {
        let Some(value) = row.get(field) else {
            continue;
        };
        if let Some(url) = value.as_str().filter(|url| !url.is_empty()) {
            return Some(url.to_owned());
        }
        if let Some(url) = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|url| !url.is_empty())
        {
            return Some(url.to_owned());
        }
    }
    None
}

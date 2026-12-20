use crate::ApiError;
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use sumi_provider_http as http;

pub const SEARCH_ENDPOINT: &str = "https://lyrics.kugou.com/search";
pub const DOWNLOAD_ENDPOINT: &str = "https://lyrics.kugou.com/download";

pub struct Candidate {
    id: String,
    access_key: String,
}

fn request(client: &Client, endpoint: &str) -> RequestBuilder {
    client
        .get(endpoint)
        .header("KG-RC", "1")
        .header("KG-THash", "expand_search_manager.cpp:852736169:451")
        .header("User-Agent", "KuGou2012-9020-ExpandSearchManager")
}

pub async fn search(
    client: &Client,
    endpoint: &str,
    hash: &[u8; 16],
    title: &str,
    duration_secs: Option<f64>,
) -> Result<Candidate, ApiError> {
    search_candidates(client, endpoint, hash, title, duration_secs)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::NotFound("Kugou returned no lyric candidate".into()))
}

pub async fn search_candidates(
    client: &Client,
    endpoint: &str,
    hash: &[u8; 16],
    title: &str,
    duration_secs: Option<f64>,
) -> Result<Vec<Candidate>, ApiError> {
    let hash = hex::encode(hash);
    let duration_ms = duration_secs
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| (value * 1000.0).round() as u64)
        .unwrap_or_default()
        .to_string();
    let response = request(client, endpoint)
        .query(&[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("lrctxt", "1"),
            ("keyword", title),
            ("hash", hash.as_str()),
            ("timelength", duration_ms.as_str()),
        ])
        .send()
        .await
        .map_err(|error| ApiError::Upstream(format!("Kugou lyric search failed: {error}")))?;
    let search: Value = http::decode_json(response, "Kugou lyric search").await?;
    crate::validate_business_status(&search)?;
    let rows = search
        .get("candidates")
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty())
        .ok_or_else(|| ApiError::NotFound("Kugou returned no lyric candidate".into()))?;
    let mut candidates = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(id) = row.get("id").and_then(value_text) else {
            continue;
        };
        let Some(access_key) = row
            .get("accesskey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        candidates.push(Candidate {
            id,
            access_key: access_key.to_owned(),
        });
    }
    if candidates.is_empty() {
        return Err(ApiError::Upstream(
            "Kugou lyric candidates are missing valid ID or access key".into(),
        ));
    }
    Ok(candidates)
}

pub async fn download(
    client: &Client,
    endpoint: &str,
    candidate: &Candidate,
    format: &str,
) -> Result<Value, ApiError> {
    let response = request(client, endpoint)
        .query(&[
            ("ver", "1"),
            ("client", "pc"),
            ("charset", "utf8"),
            ("id", candidate.id.as_str()),
            ("accesskey", candidate.access_key.as_str()),
            ("fmt", format),
        ])
        .send()
        .await
        .map_err(|error| {
            ApiError::Upstream(format!(
                "Kugou lyric download failed: {}",
                error.without_url()
            ))
        })?;
    let payload: Value = http::decode_json(response, "Kugou lyric").await?;
    crate::validate_business_status(&payload)?;
    Ok(payload)
}

fn value_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|number| number.to_string()))
        .filter(|value| !value.is_empty())
}

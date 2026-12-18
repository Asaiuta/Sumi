use crate::{
    TrackId,
    application::{
        AppError,
        lyrics::{self, LyricLine, OnlineLyricFormat},
        providers::{http, kugou, qq},
    },
    track_metadata::ProviderTrackMetadata,
};
use base64::Engine;
use reqwest::Client;
use serde_json::Value;
use std::time::{Duration, Instant};

const QQ_LYRIC: &str = "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg";
const KUGOU_SEARCH: &str = "https://lyrics.kugou.com/search";
const KUGOU_DOWNLOAD: &str = "https://lyrics.kugou.com/download";

#[cfg(test)]
mod tests;

pub struct CatalogLyricsRequest {
    pub track_id: TrackId,
    pub metadata: Option<ProviderTrackMetadata>,
    pub title: String,
    pub artist: Option<String>,
    pub duration_secs: Option<f64>,
    pub format_order: Vec<OnlineLyricFormat>,
}

#[derive(Debug)]
pub struct ResolvedCatalogLyrics {
    pub lines: Vec<LyricLine>,
    pub format: OnlineLyricFormat,
    pub instrumental: bool,
}

pub(crate) async fn resolve(
    client: &Client,
    request: &CatalogLyricsRequest,
    deadline: Instant,
) -> Result<ResolvedCatalogLyrics, AppError> {
    if request
        .metadata
        .as_ref()
        .is_some_and(|m| !m.matches_track(request.track_id))
    {
        return Err(AppError::InvalidInput(
            "Lyric metadata belongs to another provider".into(),
        ));
    }
    match request.track_id {
        TrackId::Ncm(_) => Err(AppError::InvalidInput(
            "NCM lyrics must use the NCM lyrics service".into(),
        )),
        TrackId::Qq(mid) => {
            let mid = std::str::from_utf8(&mid).expect("QQ track IDs are validated ASCII");
            fetch_qq_lyric(client, mid, deadline, QQ_LYRIC, qq::NATIVE_ENDPOINT).await
        }
        TrackId::Kugou(hash) => {
            fetch_kugou_lyric(client, &hash, request, KUGOU_SEARCH, KUGOU_DOWNLOAD).await
        }
    }
}

async fn fetch_qq_lyric(
    client: &Client,
    mid: &str,
    deadline: Instant,
    endpoint: &str,
    translation_endpoint: &str,
) -> Result<ResolvedCatalogLyrics, AppError> {
    let response = client
        .get(endpoint)
        .query(&[
            ("songmid", mid),
            ("format", "json"),
            ("nobase64", "1"),
            ("g_tk", "5381"),
            ("loginUin", "0"),
            ("hostUin", "0"),
            ("inCharset", "utf8"),
            ("outCharset", "utf-8"),
            ("notice", "0"),
            ("platform", "yqq.json"),
            ("needNewCode", "0"),
        ])
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ lyric request failed: {error}")))?;
    let text = http::decode_text(response, "QQ lyric").await?;
    let payload = parse_qq_json(&text)?;
    if ["code", "retcode"].iter().any(|key| {
        payload
            .get(*key)
            .is_some_and(|code| code.as_i64() != Some(0))
    }) {
        return Err(AppError::Upstream(
            "QQ lyric provider returned an error".into(),
        ));
    }
    let main = payload
        .get("lyric")
        .and_then(Value::as_str)
        .filter(|lyric| !lyric.trim().is_empty())
        .ok_or_else(|| AppError::NotFound("QQ returned no lyrics for this track".into()))?;
    let inline = payload
        .get("trans")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let remaining = deadline.saturating_duration_since(Instant::now());
    let budget = remaining
        .saturating_sub(Duration::from_millis(250))
        .min(Duration::from_secs(2));
    let translation = match inline {
        Some(text) if text.contains('[') => Some(text.to_owned()),
        Some(encoded) => qq::decode_translation(encoded),
        None if payload["code"].as_i64() == Some(0) && !budget.is_zero() => {
            match tokio::time::timeout(
                budget,
                qq::lyric_translation(client, translation_endpoint, mid),
            )
            .await
            {
                Ok(Ok(text)) => text,
                Ok(Err(_)) | Err(_) => None,
            }
        }
        None => None,
    };
    let lines =
        lyrics::read_translated_lrc(main, translation.as_deref()).map_err(AppError::Failed)?;
    if lyrics::is_instrumental_placeholder(&lines) {
        return Ok(ResolvedCatalogLyrics {
            lines: Vec::new(),
            format: OnlineLyricFormat::Lrc,
            instrumental: true,
        });
    }
    Ok(ResolvedCatalogLyrics {
        lines,
        format: OnlineLyricFormat::Lrc,
        instrumental: false,
    })
}

async fn fetch_kugou_lyric(
    client: &Client,
    hash: &[u8; 16],
    request: &CatalogLyricsRequest,
    search_endpoint: &str,
    download_endpoint: &str,
) -> Result<ResolvedCatalogLyrics, AppError> {
    let hash = hex::encode(hash);
    let duration = request
        .duration_secs
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.floor() as u64)
        .unwrap_or_default()
        .to_string();
    let title = if request.title.trim().is_empty() {
        request.artist.as_deref().unwrap_or_default()
    } else {
        &request.title
    };
    let response = client
        .get(search_endpoint)
        .query(&[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("lrctxt", "1"),
            ("keyword", title),
            ("hash", hash.as_str()),
            ("timelength", duration.as_str()),
        ])
        .header("KG-RC", "1")
        .header("KG-THash", "expand_search_manager.cpp:852736169:451")
        .header("User-Agent", "KuGou2012-9020-ExpandSearchManager")
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou lyric search failed: {error}")))?;
    let search: Value = http::decode_json(response, "Kugou lyric search").await?;
    kugou::validate_business_status(&search)?;
    let candidate = search
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .ok_or_else(|| AppError::NotFound("Kugou returned no lyric candidate".into()))?;
    let id = candidate
        .get("id")
        .and_then(value_text)
        .ok_or_else(|| AppError::Upstream("Kugou lyric candidate is missing its ID".into()))?;
    let access_key = candidate
        .get("accesskey")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::Upstream("Kugou lyric candidate is missing its access key".into())
        })?;
    let order = &request.format_order;
    if OnlineLyricFormat::Krc.priority_in(order) < OnlineLyricFormat::Lrc.priority_in(order) {
        let payload = download_kugou(client, download_endpoint, &id, access_key, "krc").await?;
        if let Some(lyrics) = parse_kugou_lyric(&payload)? {
            return Ok(lyrics);
        }
    }
    let payload = download_kugou(client, download_endpoint, &id, access_key, "lrc").await?;
    parse_kugou_lyric(&payload)?
        .ok_or_else(|| AppError::NotFound("Kugou returned no timed lyrics".into()))
}

async fn download_kugou(
    client: &Client,
    endpoint: &str,
    id: &str,
    access_key: &str,
    format: &str,
) -> Result<Value, AppError> {
    let response = client
        .get(endpoint)
        .query(&[
            ("ver", "1"),
            ("client", "pc"),
            ("charset", "utf8"),
            ("id", id),
            ("accesskey", access_key),
            ("fmt", format),
        ])
        .header("KG-RC", "1")
        .header("KG-THash", "expand_search_manager.cpp:852736169:451")
        .header("User-Agent", "KuGou2012-9020-ExpandSearchManager")
        .send()
        .await
        .map_err(|error| {
            AppError::Upstream(format!(
                "Kugou lyric download failed: {}",
                error.without_url()
            ))
        })?;
    let payload: Value = http::decode_json(response, "Kugou lyric").await?;
    kugou::validate_business_status(&payload)?;
    Ok(payload)
}

fn parse_kugou_lyric(payload: &Value) -> Result<Option<ResolvedCatalogLyrics>, AppError> {
    let Some(encoded) = payload["content"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return Ok(None);
    };
    let (format, text) = match payload["fmt"].as_str() {
        Some("krc") if bytes.starts_with(b"krc1") => {
            (OnlineLyricFormat::Krc, lyrics::krc::decode(&bytes).ok())
        }
        Some("krc") => (OnlineLyricFormat::Krc, String::from_utf8(bytes).ok()),
        Some("lrc") => (OnlineLyricFormat::Lrc, String::from_utf8(bytes).ok()),
        _ => return Ok(None),
    };
    let Some(text) = text else { return Ok(None) };
    let source = if format == OnlineLyricFormat::Krc {
        "krc"
    } else {
        "lrc"
    };
    let lines = lyrics::read_lyric_lines_from_source(&text, source).map_err(AppError::Failed)?;
    if lines.is_empty() {
        return Ok(None);
    }
    if lyrics::is_instrumental_placeholder(&lines) {
        return Ok(Some(ResolvedCatalogLyrics {
            lines: Vec::new(),
            format,
            instrumental: true,
        }));
    }
    Ok(Some(ResolvedCatalogLyrics {
        lines,
        format,
        instrumental: false,
    }))
}

fn value_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|number| number.to_string()))
        .filter(|value| !value.is_empty())
}

fn parse_qq_json(text: &str) -> Result<Value, AppError> {
    let text = text.trim().trim_end_matches(';');
    let text = text
        .strip_prefix("MusicJsonCallback(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(text);
    serde_json::from_str(text)
        .map_err(|error| AppError::Upstream(format!("Invalid QQ lyric response: {error}")))
}

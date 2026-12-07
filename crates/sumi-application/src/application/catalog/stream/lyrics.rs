use crate::{TrackId, application::AppError, track_metadata::ProviderTrackMetadata};
use base64::Engine;
use reqwest::Client;
use serde_json::Value;

pub(crate) async fn resolve(
    client: &Client,
    track_id: TrackId,
    _metadata: Option<ProviderTrackMetadata>,
    title: &str,
    _artist: Option<&str>,
    duration_secs: Option<f64>,
) -> Result<Vec<crate::application::lyrics::LyricLine>, AppError> {
    let source = match track_id {
        TrackId::Ncm(_) => {
            return Err(AppError::InvalidInput(
                "NCM lyrics must use the NCM lyrics service".into(),
            ));
        }
        TrackId::Qq(mid) => fetch_qq_lyric(client, mid).await?,
        TrackId::Kugou(hash) => fetch_kugou_lyric(client, &hash, title, duration_secs).await?,
    };
    crate::application::lyrics::read_lyric_lines_from_source(&source, "lrc")
        .map_err(AppError::Failed)
}

async fn fetch_qq_lyric(client: &Client, mid: [u8; 14]) -> Result<String, AppError> {
    let mid = std::str::from_utf8(&mid).expect("QQ track IDs are validated ASCII");
    let response = client
        .get("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg")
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
    let text = crate::application::providers::http::decode_text(response, "QQ lyric").await?;
    let payload = parse_qq_json(&text)?;
    if payload
        .get("retcode")
        .and_then(Value::as_i64)
        .unwrap_or_default()
        != 0
    {
        return Err(AppError::Upstream(
            "QQ lyric provider returned an error".into(),
        ));
    }
    payload
        .get("lyric")
        .and_then(Value::as_str)
        .filter(|lyric| !lyric.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| AppError::NotFound("QQ returned no lyrics for this track".into()))
}

async fn fetch_kugou_lyric(
    client: &Client,
    hash: &[u8; 16],
    title: &str,
    duration_secs: Option<f64>,
) -> Result<String, AppError> {
    let hash = hex::encode(hash);
    let duration = duration_secs
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.floor() as u64)
        .unwrap_or_default()
        .to_string();
    let response = client
        .get("https://lyrics.kugou.com/search")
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
    let search: Value =
        crate::application::providers::http::decode_json(response, "Kugou lyric search").await?;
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
    let response = client
        .get("https://lyrics.kugou.com/download")
        .query(&[
            ("ver", "1"),
            ("client", "pc"),
            ("charset", "utf8"),
            ("id", id.as_str()),
            ("accesskey", access_key),
            ("fmt", "lrc"),
        ])
        .header("KG-RC", "1")
        .header("KG-THash", "expand_search_manager.cpp:852736169:451")
        .header("User-Agent", "KuGou2012-9020-ExpandSearchManager")
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou lyric download failed: {error}")))?;
    let payload: Value =
        crate::application::providers::http::decode_json(response, "Kugou lyric").await?;
    if payload.get("fmt").and_then(Value::as_str) != Some("lrc") {
        return Err(AppError::Upstream(
            "Kugou returned an unsupported lyric format".into(),
        ));
    }
    let encoded = payload
        .get("content")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::NotFound("Kugou returned empty lyrics".into()))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| AppError::Upstream(format!("Invalid Kugou lyric encoding: {error}")))?;
    String::from_utf8(bytes)
        .map_err(|error| AppError::Upstream(format!("Invalid Kugou lyric text: {error}")))
}

fn value_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|number| number.to_string()))
        .filter(|value| !value.is_empty())
}

fn parse_qq_json(text: &str) -> Result<Value, AppError> {
    let text = text.trim();
    let text = text
        .strip_prefix("MusicJsonCallback(")
        .unwrap_or(text)
        .strip_suffix(")")
        .unwrap_or(text)
        .trim();
    serde_json::from_str(text)
        .map_err(|error| AppError::Upstream(format!("Invalid QQ lyric response: {error}")))
}

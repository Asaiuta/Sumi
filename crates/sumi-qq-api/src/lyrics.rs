use crate::ApiError;
use reqwest::Client;
use serde_json::Value;
use sumi_provider_http as http;

pub const ENDPOINT: &str = "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg";

pub struct Lyrics {
    pub main: String,
    pub translation: Option<String>,
    pub can_supplement: bool,
}

pub async fn fetch(client: &Client, endpoint: &str, mid: &str) -> Result<Lyrics, ApiError> {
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
        .map_err(|error| ApiError::Upstream(format!("QQ lyric request failed: {error}")))?;
    let text = http::decode_text(response, "QQ lyric").await?;
    let text = text.trim().trim_end_matches(';');
    let text = text
        .strip_prefix("MusicJsonCallback(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(text);
    let mut payload: Value = serde_json::from_str(text)
        .map_err(|error| ApiError::Upstream(format!("Invalid QQ lyric response: {error}")))?;
    if ["code", "retcode"].iter().any(|key| {
        payload
            .get(*key)
            .is_some_and(|code| code.as_i64() != Some(0))
    }) {
        return Err(ApiError::Upstream(
            "QQ lyric provider returned an error".into(),
        ));
    }
    let main = match payload.get_mut("lyric").map(Value::take) {
        Some(Value::String(text)) if !text.trim().is_empty() => text,
        _ => {
            return Err(ApiError::NotFound(
                "QQ returned no lyrics for this track".into(),
            ));
        }
    };
    let inline = payload
        .get("trans")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // An invalid inline translation still counts as supplied by the primary endpoint.
    let can_supplement = inline.is_none() && payload["code"].as_i64() == Some(0);
    let translation = match inline {
        Some(text) if text.contains('[') => Some(text.to_owned()),
        Some(encoded) => crate::decode_translation(encoded),
        None => None,
    };
    Ok(Lyrics {
        main,
        translation,
        can_supplement,
    })
}

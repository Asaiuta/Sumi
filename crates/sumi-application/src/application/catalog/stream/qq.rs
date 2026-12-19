use super::{
    ResolvedCatalogStream,
    url_policy::{self, StreamProvider},
};
use crate::stream_quality::{QqQuality, QualityPreference, StreamQuality};
use crate::{
    TrackId,
    application::{
        AppError,
        providers::{
            qq,
            qq_auth::{self, QqAccountSecret},
        },
    },
    track_metadata::ProviderTrackMetadata,
};
use reqwest::Client;
use serde_json::{Value, json};

pub(crate) async fn resolve(
    client: &Client,
    track_id: TrackId,
    metadata: Option<ProviderTrackMetadata>,
    requested_level: Option<QualityPreference>,
) -> Result<ResolvedCatalogStream, AppError> {
    let media_mid = match metadata {
        Some(ProviderTrackMetadata::Qq { media_mid, .. }) => media_mid,
        Some(_) => {
            return Err(AppError::InvalidInput(
                "QQ stream metadata does not match the track identity".into(),
            ));
        }
        None => None,
    };
    let (url, quality) = resolve_qq(client, track_id, media_mid, requested_level).await?;
    Ok(ResolvedCatalogStream {
        track_id,
        host: super::url_host(&url),
        url,
        quality,
    })
}

pub(crate) async fn resolve_authenticated(
    client: &Client,
    track_id: TrackId,
    metadata: Option<ProviderTrackMetadata>,
    requested_level: Option<QualityPreference>,
    secret: &QqAccountSecret,
) -> Result<ResolvedCatalogStream, AppError> {
    let media_mid = match metadata {
        Some(ProviderTrackMetadata::Qq { media_mid, .. }) => media_mid,
        Some(_) => {
            return Err(AppError::InvalidInput(
                "QQ stream metadata does not match the track identity".into(),
            ));
        }
        None => None,
    };
    let (url, quality) =
        resolve_qq_authenticated(client, track_id, media_mid, requested_level, secret).await?;
    Ok(ResolvedCatalogStream {
        track_id,
        host: super::url_host(&url),
        url,
        quality,
    })
}

async fn resolve_qq_authenticated(
    client: &Client,
    track_id: TrackId,
    media_mid: Option<String>,
    requested_level: Option<QualityPreference>,
    secret: &QqAccountSecret,
) -> Result<(String, StreamQuality), AppError> {
    let TrackId::Qq(mid_bytes) = track_id else {
        unreachable!("QQ resolver receives QQ identities")
    };
    let mid = std::str::from_utf8(&mid_bytes).expect("QQ track IDs are validated ASCII");
    let candidates = qq_quality_candidates(requested_level)?;
    let media_mid = match media_mid.filter(|value| !value.is_empty()) {
        Some(value) => Some(value),
        None => fetch_qq_media_mid(client, mid, Some(secret)).await?,
    };
    let filenames = candidates
        .iter()
        .map(|candidate| candidate.full_filename(mid, media_mid.as_deref()))
        .collect::<Vec<_>>();
    let song_mids = vec![mid; filenames.len()];
    let song_types = vec![0; filenames.len()];
    let guid = format!(
        "{:010}",
        rand::random::<u32>() % 1_000_000_000 + 1_000_000_000
    );
    let cookie = secret.cookie_header();
    let g_tk = qq_auth::hash33(&secret.musickey, 5381);

    // Try web-player session first (verified across m4a/128/320/flac for signed-in accounts).
    let web_body = json!({
        "comm": {
            "ct": 24,
            "cv": 4747474,
            "platform": "yqq.json",
            "format": "json",
            "inCharset": "utf-8",
            "outCharset": "utf-8",
            "notice": 0,
            "needNewCode": 1,
            "uin": secret.musicid,
            "g_tk": g_tk,
            "g_tk_new_20200303": g_tk
        },
        "req_0": {
            "module": "music.vkey.GetVkey",
            "method": "UrlGetVkey",
            "param": {
                "guid": guid,
                "songmid": song_mids,
                "filename": filenames,
                "songtype": song_types,
                "uin": secret.musicid,
                "loginflag": 1,
                "platform": "20"
            }
        }
    });
    let web_response = client
        .post(qq::NATIVE_ENDPOINT)
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("Origin", "https://y.qq.com")
        .header("Cookie", &cookie)
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36")
        .json(&web_body)
        .send()
        .await;
    if let Ok(response) = web_response
        && let Ok(payload) =
            crate::application::providers::http::decode_json::<Value>(response, "QQ web stream")
                .await
        && let Ok(resolved) = parse_qq_stream(&payload, &candidates, mid, media_mid.as_deref())
    {
        return Ok(resolved);
    }

    // Fallback to Android authenticated vkey identity.
    let android_body = json!({
        "comm": {
            "ct": 11,
            "cv": 14090008,
            "v": 14090008,
            "chid": "10003505",
            "tmeAppID": "qqmusic",
            "tmeLoginType": secret.login_type,
            "uin": secret.musicid,
            "authst": secret.musickey,
            "format": "json",
            "inCharset": "utf-8",
            "outCharset": "utf-8"
        },
        "req_0": {
            "module": "music.vkey.GetVkey",
            "method": "UrlGetVkey",
            "param": {
                "guid": guid,
                "songmid": song_mids,
                "filename": filenames,
                "songtype": song_types,
                "uin": secret.musicid,
                "ctx": 0
            }
        }
    });
    let response = client
        .post(qq::NATIVE_ENDPOINT)
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("Cookie", &cookie)
        .header("User-Agent", "QQMusic 14090008(android 15)")
        .json(&android_body)
        .send()
        .await
        .map_err(|error| {
            AppError::Upstream(format!("QQ authenticated stream request failed: {error}"))
        })?;
    let payload = crate::application::providers::http::decode_json(response, "QQ stream").await?;
    parse_qq_stream(&payload, &candidates, mid, media_mid.as_deref()).map_err(|_| {
        AppError::Upstream(
            "QQ returned no playable quality for this track with the current account".into(),
        )
    })
}

async fn fetch_qq_media_mid(
    client: &Client,
    mid: &str,
    secret: Option<&QqAccountSecret>,
) -> Result<Option<String>, AppError> {
    let body = json!({
        "comm": {
            "ct": 24,
            "cv": 4747474,
            "uin": secret.map(|s| s.musicid.as_str()).unwrap_or(""),
            "format": "json",
            "inCharset": "utf-8",
            "outCharset": "utf-8",
            "needNewCode": 1
        },
        "req_0": {
            "module": "music.pf_song_detail_svr",
            "method": "Get_song_detail_yqq",
            "param": {"song_mid": mid}
        }
    });
    let bytes = serde_json::to_vec(&body)
        .map_err(|error| AppError::Failed(format!("Encode QQ track detail request: {error}")))?;
    let signature = qq::sign(&bytes);
    let mut request = client
        .post(qq::NATIVE_ENDPOINT)
        .query(&[("sign", signature)])
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "QQMusic 14090008(android 15)");
    if let Some(secret) = secret {
        request = request.header("Cookie", secret.cookie_header());
    }
    let response =
        request.body(bytes).send().await.map_err(|error| {
            AppError::Upstream(format!("QQ track detail request failed: {error}"))
        })?;
    let payload: Value =
        crate::application::providers::http::decode_json(response, "QQ track detail").await?;
    let data = qq::req_0_data(&payload, "track detail")?;
    Ok(data
        .pointer("/track_info/file/media_mid")
        .or_else(|| data.pointer("/songinfo/data/track_info/file/media_mid"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QqQualityCandidate {
    prefix: &'static str,
    extension: &'static str,
    quality: QqQuality,
}

impl QqQualityCandidate {
    fn full_filename(self, mid: &str, media_mid: Option<&str>) -> String {
        let media_mid = media_mid.unwrap_or(mid);
        format!("{}{mid}{media_mid}{}", self.prefix, self.extension)
    }
}

const QQ_QUALITY_CANDIDATES: [QqQualityCandidate; 5] = [
    QqQualityCandidate {
        prefix: "AI00",
        extension: ".flac",
        quality: QqQuality::HiRes,
    },
    QqQualityCandidate {
        prefix: "F000",
        extension: ".flac",
        quality: QqQuality::Flac,
    },
    QqQualityCandidate {
        prefix: "M800",
        extension: ".mp3",
        quality: QqQuality::Mp3_320,
    },
    QqQualityCandidate {
        prefix: "M500",
        extension: ".mp3",
        quality: QqQuality::Mp3_128,
    },
    QqQualityCandidate {
        prefix: "C400",
        extension: ".m4a",
        quality: QqQuality::Aac,
    },
];

pub(super) fn qq_quality_candidates(
    requested_level: Option<QualityPreference>,
) -> Result<Vec<QqQualityCandidate>, AppError> {
    let quality = requested_level
        .unwrap_or(QualityPreference::Exhigh)
        .qq()
        .ok_or_else(|| {
            AppError::InvalidInput("NetEase-specific quality cannot select a QQ stream".into())
        })?;
    Ok(QQ_QUALITY_CANDIDATES[quality.rank()..].to_vec())
}

pub(super) fn parse_qq_stream(
    payload: &Value,
    candidates: &[QqQualityCandidate],
    mid: &str,
    media_mid: Option<&str>,
) -> Result<(String, StreamQuality), AppError> {
    let data = qq::req_0_data(payload, "stream")?;
    let sip = data
        .get("sip")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|value| value.starts_with("http"))
        .unwrap_or("https://isure.stream.qqmusic.qq.com/");
    let items = data
        .get("midurlinfo")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("QQ stream response is missing midurlinfo".into()))?;
    for candidate in candidates {
        let expected = candidate.full_filename(mid, media_mid);
        let Some(path) = items.iter().find_map(|item| {
            if item.get("filename").and_then(Value::as_str) != Some(expected.as_str())
                || item
                    .get("songmid")
                    .is_some_and(|id| id.as_str() != Some(mid))
                || item
                    .get("result")
                    .is_some_and(|code| code.as_i64() != Some(0))
                || item
                    .get("preview")
                    .is_some_and(|flag| flag.as_bool() != Some(false) && flag.as_u64() != Some(0))
            {
                return None;
            }
            // The echoed filename alone cannot rule out a preview or a different recording.
            let path = item.get("purl")?.as_str()?;
            let delivered = path.split(['?', '#']).next()?.rsplit('/').next()?;
            (delivered == expected).then_some(path)
        }) else {
            continue;
        };
        let url = if crate::source_policy::looks_like_http_url(path) {
            path.to_owned()
        } else {
            format!(
                "{}/{}",
                sip.trim_end_matches('/'),
                path.trim_start_matches('/')
            )
        };
        return Ok((
            url_policy::secure_provider_url(&url, StreamProvider::Qq)?,
            StreamQuality::Qq(candidate.quality),
        ));
    }
    Err(AppError::Upstream(
        "QQ returned no anonymous playable quality for this track".into(),
    ))
}

async fn resolve_qq(
    client: &Client,
    track_id: TrackId,
    media_mid: Option<String>,
    requested_level: Option<QualityPreference>,
) -> Result<(String, StreamQuality), AppError> {
    let TrackId::Qq(mid_bytes) = track_id else {
        unreachable!("QQ resolver receives QQ identities")
    };
    let mid = std::str::from_utf8(&mid_bytes).expect("QQ track IDs are validated ASCII");
    let candidates = qq_quality_candidates(requested_level)?;
    let media_mid = match media_mid.filter(|value| !value.is_empty()) {
        Some(value) => Some(value),
        None => fetch_qq_media_mid(client, mid, None).await?,
    };
    let filenames = candidates
        .iter()
        .map(|candidate| candidate.full_filename(mid, media_mid.as_deref()))
        .collect::<Vec<_>>();
    let song_mids = vec![mid; filenames.len()];
    let song_types = vec![0; filenames.len()];
    let body = json!({
        "comm": {
            "uin": "",
            "format": "json",
            "ct": 24,
            "cv": 4747474,
            "platform": "yqq.json",
            "g_tk": 0,
            "g_tk_new_20200303": 0,
            "inCharset": "utf-8",
            "outCharset": "utf-8",
            "notice": 0,
            "needNewCode": 1
        },
        "req_0": {
            "module": "music.vkey.GetVkey",
            "method": "UrlGetVkey",
            "param": {
                "guid": format!("{:032x}", rand::random::<u128>()),
                "songmid": song_mids,
                "filename": filenames,
                "songtype": song_types,
                "uin": "",
                "ctx": 0
            }
        }
    });
    let response = client
        .post(qq::NATIVE_ENDPOINT)
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("Origin", "https://y.qq.com")
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/124.0.0.0 Safari/537.36")
        .json(&body)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ stream request failed: {error}")))?;
    let payload = crate::application::providers::http::decode_json(response, "QQ stream").await?;
    parse_qq_stream(&payload, &candidates, mid, media_mid.as_deref())
}

#[cfg(test)]
mod tests {
    use super::{parse_qq_stream, qq_quality_candidates};
    use crate::application::AppError;
    use crate::stream_quality::QualityPreference;
    use serde_json::json;

    #[test]
    fn full_file_uses_song_and_media_ids_or_repeats_the_song_id() {
        let candidates = qq_quality_candidates(Some(QualityPreference::Exhigh)).unwrap();
        assert_eq!(
            candidates[0].full_filename("001qvvgF38HVc4", Some("003AbCdE567FG8")),
            "M800001qvvgF38HVc4003AbCdE567FG8.mp3"
        );
        assert_eq!(
            candidates[0].full_filename("001qvvgF38HVc4", None),
            "M800001qvvgF38HVc4001qvvgF38HVc4.mp3"
        );
    }

    #[test]
    fn missing_qq_stream_status_codes_are_upstream_errors() {
        let filename = "M800001qvvgF38HVc4001qvvgF38HVc4.mp3";
        let valid = json!({
            "code": 0,
            "req_0": {"code": 0, "data": {
                "midurlinfo": [{"filename": filename, "purl": filename}]
            }}
        });
        let candidates = qq_quality_candidates(Some(QualityPreference::Exhigh)).unwrap();
        assert!(parse_qq_stream(&valid, &candidates, "001qvvgF38HVc4", None).is_ok());
        for pointer in ["", "/req_0"] {
            let mut payload = valid.clone();
            let envelope = payload
                .pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap();
            envelope.remove("code");
            assert!(matches!(
                parse_qq_stream(&payload, &candidates, "001qvvgF38HVc4", None),
                Err(AppError::Upstream(_))
            ));
        }
    }
}

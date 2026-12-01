use super::{
    url_policy::{self, StreamProvider},
    ResolvedCatalogStream,
};
use crate::stream_quality::{QqQuality, QualityPreference, StreamQuality};
use crate::{
    application::{providers::qq, AppError},
    track_metadata::ProviderTrackMetadata,
    TrackId,
};
use reqwest::Client;
use serde_json::{json, Value};

pub(crate) async fn resolve(
    client: &Client,
    track_id: TrackId,
    metadata: Option<ProviderTrackMetadata>,
    requested_level: Option<QualityPreference>,
) -> Result<ResolvedCatalogStream, AppError> {
    let metadata = match metadata {
        Some(ProviderTrackMetadata::Qq {
            numeric_song_id,
            media_mid,
        }) => ProviderTrackMetadata::Qq {
            numeric_song_id,
            media_mid,
        },
        Some(_) => {
            return Err(AppError::InvalidInput(
                "QQ stream metadata does not match the track identity".into(),
            ));
        }
        None => ProviderTrackMetadata::Qq {
            numeric_song_id: None,
            media_mid: None,
        },
    };
    let (url, quality) = resolve_qq(client, track_id, &metadata, requested_level).await?;
    Ok(ResolvedCatalogStream {
        track_id,
        host: super::url_host(&url),
        url,
        quality,
    })
}
const QQ_STREAM_ENDPOINT: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";

async fn fetch_qq_media_mid(client: &Client, mid: &str) -> Result<String, AppError> {
    let body = json!({
        "comm": {
            "ct": 24,
            "cv": 4747474,
            "uin": "",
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
    let response = client
        .post(QQ_STREAM_ENDPOINT)
        .query(&[("sign", signature)])
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "QQMusic 14090008(android 15)")
        .body(bytes)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ track detail request failed: {error}")))?;
    let payload: Value =
        crate::application::providers::http::decode_json(response, "QQ track detail").await?;
    payload
        .pointer("/req_0/data/track_info/file/media_mid")
        .or_else(|| payload.pointer("/req_0/data/songinfo/data/track_info/file/media_mid"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| AppError::NotFound("QQ track detail has no media_mid".into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QqQualityCandidate {
    prefix: &'static str,
    extension: &'static str,
    quality: QqQuality,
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
    file_base: &str,
) -> Result<(String, StreamQuality), AppError> {
    let outer_code = payload
        .get("code")
        .and_then(Value::as_i64)
        .ok_or_else(|| AppError::Upstream("QQ stream response is missing its outer code".into()))?;
    let request = payload
        .get("req_0")
        .ok_or_else(|| AppError::Upstream("QQ stream response is missing req_0".into()))?;
    let request_code = request.get("code").and_then(Value::as_i64).ok_or_else(|| {
        AppError::Upstream("QQ stream response is missing its request code".into())
    })?;
    if outer_code != 0 || request_code != 0 {
        return Err(AppError::Upstream(format!(
            "QQ stream provider returned codes {outer_code}/{request_code}"
        )));
    }
    let data = request.get("data").unwrap_or(&Value::Null);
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
        let expected = format!("{}{}{}", candidate.prefix, file_base, candidate.extension);
        let Some(path) = items.iter().find_map(|item| {
            (item.get("filename").and_then(Value::as_str) == Some(expected.as_str()))
                .then(|| item.get("purl").and_then(Value::as_str))
                .flatten()
                .filter(|path| !path.is_empty())
        }) else {
            continue;
        };
        let url = if path.starts_with("http://") || path.starts_with("https://") {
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
    metadata: &ProviderTrackMetadata,
    requested_level: Option<QualityPreference>,
) -> Result<(String, StreamQuality), AppError> {
    let TrackId::Qq(mid_bytes) = track_id else {
        unreachable!("QQ resolver receives QQ identities")
    };
    let mid = std::str::from_utf8(&mid_bytes).expect("QQ track IDs are validated ASCII");
    let known_media_mid = match metadata {
        ProviderTrackMetadata::Qq { media_mid, .. } => media_mid
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        _ => unreachable!("metadata provider was validated"),
    };
    let media_mid = match known_media_mid {
        Some(media_mid) => media_mid,
        None => fetch_qq_media_mid(client, mid).await.unwrap_or_default(),
    };
    let file_base = if media_mid.is_empty() {
        format!("{mid}{mid}")
    } else {
        media_mid.to_owned()
    };
    let candidates = qq_quality_candidates(requested_level)?;
    let filenames = candidates
        .iter()
        .map(|candidate| format!("{}{}{}", candidate.prefix, file_base, candidate.extension))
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
        .post(QQ_STREAM_ENDPOINT)
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("Origin", "https://y.qq.com")
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/124.0.0.0 Safari/537.36")
        .json(&body)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ stream request failed: {error}")))?;
    let payload = crate::application::providers::http::decode_json(response, "QQ stream").await?;
    parse_qq_stream(&payload, &candidates, &file_base)
}

#[cfg(test)]
mod tests {
    use super::{parse_qq_stream, qq_quality_candidates};
    use crate::application::AppError;
    use crate::stream_quality::QualityPreference;
    use serde_json::json;

    #[test]
    fn missing_qq_stream_status_codes_are_upstream_errors() {
        let mut missing_outer = json!({
            "req_0": {"code": 0, "data": {
                "sip": ["https://isure.stream.qqmusic.qq.com/"],
                "midurlinfo": [{"filename": "M800media.mp3", "purl": "song.mp3"}]
            }}
        });
        let mut missing_request = json!({
            "code": 0,
            "req_0": {"data": {
                "sip": ["https://isure.stream.qqmusic.qq.com/"],
                "midurlinfo": [{"filename": "M800media.mp3", "purl": "song.mp3"}]
            }}
        });
        let candidates = qq_quality_candidates(Some(QualityPreference::Exhigh)).unwrap();

        for payload in [&mut missing_outer, &mut missing_request] {
            assert!(matches!(
                parse_qq_stream(payload, &candidates, "media"),
                Err(AppError::Upstream(_))
            ));
        }
    }
}

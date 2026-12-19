use super::{
    ResolvedCatalogStream,
    url_policy::{self, StreamProvider},
};
use crate::stream_quality::{QualityPreference, StreamQuality};
use crate::{
    TrackId,
    application::{
        AppError,
        providers::kugou::{
            auth::KugouAccountSecret,
            crypto::{self, KugouEdition},
            gateway::{self, GatewayRequest},
            validate_business_status,
        },
    },
    track_metadata::{KugouQuality, KugouQualityHash, ProviderTrackMetadata},
};
use md5::{Digest, Md5};
use reqwest::{Client, Method};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

impl KugouQuality {
    fn kugou_name(self) -> &'static str {
        match self {
            Self::K128 => "128",
            Self::K320 => "320",
            Self::Flac => "flac",
            Self::Flac24 => "high",
        }
    }
}

pub(crate) async fn resolve(
    client: &Client,
    track_id: TrackId,
    metadata: Option<ProviderTrackMetadata>,
    requested_level: Option<QualityPreference>,
) -> Result<ResolvedCatalogStream, AppError> {
    let metadata = match metadata {
        Some(ProviderTrackMetadata::Kugou {
            album_audio_id,
            album_id,
            quality_hashes,
        }) => ProviderTrackMetadata::Kugou {
            album_audio_id,
            album_id,
            quality_hashes,
        },
        Some(_) => {
            return Err(AppError::InvalidInput(
                "Kugou stream metadata does not match the track identity".into(),
            ));
        }
        None => ProviderTrackMetadata::Kugou {
            album_audio_id: None,
            album_id: None,
            quality_hashes: Vec::new(),
        },
    };
    let (url, quality) = resolve_kugou(client, track_id, &metadata, requested_level).await?;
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
    secret: &KugouAccountSecret,
) -> Result<ResolvedCatalogStream, AppError> {
    let metadata = match metadata {
        Some(ProviderTrackMetadata::Kugou {
            album_audio_id,
            album_id,
            quality_hashes,
        }) => ProviderTrackMetadata::Kugou {
            album_audio_id,
            album_id,
            quality_hashes,
        },
        Some(_) => {
            return Err(AppError::InvalidInput(
                "Kugou stream metadata does not match the track identity".into(),
            ));
        }
        None => ProviderTrackMetadata::Kugou {
            album_audio_id: None,
            album_id: None,
            quality_hashes: Vec::new(),
        },
    };
    let (url, quality) = resolve_kugou_authenticated(
        client,
        track_id,
        &metadata,
        requested_level,
        secret,
        &format!("{}/v5/url", gateway::ENDPOINT),
    )
    .await?;
    Ok(ResolvedCatalogStream {
        track_id,
        host: super::url_host(&url),
        url,
        quality,
    })
}

async fn resolve_kugou_authenticated(
    client: &Client,
    track_id: TrackId,
    metadata: &ProviderTrackMetadata,
    requested_level: Option<QualityPreference>,
    secret: &KugouAccountSecret,
    endpoint: &str,
) -> Result<(String, StreamQuality), AppError> {
    let TrackId::Kugou(hash) = track_id else {
        unreachable!("Kugou resolver receives Kugou identities")
    };
    let ProviderTrackMetadata::Kugou {
        album_audio_id,
        album_id,
        quality_hashes,
    } = metadata
    else {
        unreachable!("metadata provider was validated")
    };
    let edition = secret.edition;
    let dfid = if secret.dfid.trim().is_empty() || secret.dfid.trim() == "-" {
        crypto::random_lower(24)
    } else {
        secret.dfid.clone()
    };
    let mut candidates = kugou_quality_candidates(requested_level, quality_hashes, &hash)?;
    for (quality, candidate_hash) in candidates.drain(..) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| {
                AppError::Failed(format!("System clock is before Unix epoch: {error}"))
            })?
            .as_secs();
        let hash_hex = hex::encode(candidate_hash);
        let key = crypto::sign_key(edition, &hash_hex, &secret.mid, &secret.userid);
        let mut params = BTreeMap::from([
            (
                "album_id".into(),
                album_id.clone().unwrap_or_else(|| "0".into()),
            ),
            ("area_code".into(), "1".into()),
            ("hash".into(), hash_hex),
            ("ssa_flag".into(), "is_fromtrack".into()),
            ("version".into(), "11430".into()),
            ("page_id".into(), edition.stream_page_id().into()),
            ("quality".into(), quality.kugou_name().into()),
            (
                "album_audio_id".into(),
                album_audio_id.clone().unwrap_or_else(|| "0".into()),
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
            ("dfid".into(), dfid.clone()),
            ("mid".into(), secret.mid.clone()),
            ("uuid".into(), "-".into()),
            ("key".into(), key),
        ]);
        let signature = crypto::android_signature_for(edition, &params, "");
        params.insert("signature".into(), signature);

        let response = client
            .get(endpoint)
            .query(&params)
            .header(
                "User-Agent",
                "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
            )
            .header("x-router", "trackercdn.kugou.com")
            .header("dfid", &dfid)
            .header("mid", &secret.mid)
            .header("clienttime", now.to_string())
            .header("kg-rc", "1")
            .header("kg-thash", "5d816a0")
            .header("kg-rec", "1")
            .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F")
            .send()
            .await
            .map_err(|error| {
                AppError::Upstream(format!(
                    "Kugou authenticated stream request failed: {error}"
                ))
            })?;
        let text =
            crate::application::providers::http::decode_text(response, "Kugou stream").await?;
        let trimmed = text
            .trim()
            .strip_prefix("<!--KG_TAG_RES_START-->")
            .unwrap_or(text.trim())
            .trim()
            .strip_suffix("<!--KG_TAG_RES_END-->")
            .unwrap_or(text.trim())
            .trim();
        let payload: Value = serde_json::from_str(trimmed).map_err(|error| {
            AppError::Upstream(format!("Invalid Kugou stream response: {error}"))
        })?;
        let err_code = ["error_code", "errcode", "err_code"]
            .iter()
            .find_map(|field| payload.get(field).and_then(Value::as_i64))
            .unwrap_or_default();
        if matches!(err_code, 20017 | 20018) {
            return Err(AppError::Unauthorized(format!(
                "Kugou session rejected stream request (code {err_code})"
            )));
        }
        validate_business_status(&payload)?;
        if let Some(url) = read_kugou_stream_url(&payload) {
            return Ok((
                url_policy::secure_provider_url(&url, StreamProvider::Kugou)?,
                StreamQuality::Kugou(quality),
            ));
        }
    }
    Err(AppError::Upstream(
        match edition {
            KugouEdition::Lite => {
                "Kugou Lite returned no playable quality for this track with the current account"
            }
            KugouEdition::Standard => {
                "Kugou returned no playable quality for this track with the current account"
            }
        }
        .into(),
    ))
}

async fn resolve_kugou(
    client: &Client,
    track_id: TrackId,
    metadata: &ProviderTrackMetadata,
    requested_level: Option<QualityPreference>,
) -> Result<(String, StreamQuality), AppError> {
    let TrackId::Kugou(hash) = track_id else {
        unreachable!("Kugou resolver receives Kugou identities")
    };
    let ProviderTrackMetadata::Kugou {
        album_audio_id,
        album_id,
        quality_hashes,
    } = metadata
    else {
        unreachable!("metadata provider was validated")
    };
    let mut candidates = kugou_quality_candidates(requested_level, quality_hashes, &hash)?;
    for (quality, candidate_hash) in candidates.drain(..) {
        let mut request =
            GatewayRequest::new(Method::GET, format!("{}/v5/url", gateway::ENDPOINT))?;
        let key = kugou_url_key(&candidate_hash, request.client_id());
        request.router = Some("trackercdn.kugou.com");
        request.query.extend([
            (
                "album_id".into(),
                album_id.clone().unwrap_or_else(|| "0".into()),
            ),
            ("area_code".into(), "1".into()),
            ("hash".into(), hex::encode(candidate_hash)),
            ("ssa_flag".into(), "is_fromtrack".into()),
            ("version".into(), "11430".into()),
            ("page_id".into(), "151369488".into()),
            ("quality".into(), quality.kugou_name().into()),
            (
                "album_audio_id".into(),
                album_audio_id.clone().unwrap_or_else(|| "0".into()),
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
        if let Some(url) = read_kugou_stream_url(&payload) {
            return Ok((
                url_policy::secure_provider_url(&url, StreamProvider::Kugou)?,
                StreamQuality::Kugou(quality),
            ));
        }
    }
    Err(AppError::Upstream(
        "Kugou returned no anonymous playable quality for this track".into(),
    ))
}

pub(super) fn kugou_quality_candidates(
    requested_level: Option<QualityPreference>,
    quality_hashes: &[KugouQualityHash],
    fallback_hash: &[u8; 16],
) -> Result<Vec<(KugouQuality, [u8; 16])>, AppError> {
    let ceiling = requested_level
        .unwrap_or(QualityPreference::Exhigh)
        .kugou()
        .ok_or_else(|| {
            AppError::InvalidInput("NetEase-specific quality cannot select a Kugou stream".into())
        })?;
    let mut candidates = quality_hashes
        .iter()
        .filter(|candidate| candidate.quality.rank() <= ceiling.rank())
        .map(|candidate| (candidate.quality, candidate.hash))
        .collect::<Vec<_>>();
    if !candidates
        .iter()
        .any(|(quality, _)| *quality == KugouQuality::K128)
        && ceiling.rank() >= KugouQuality::K128.rank()
    {
        candidates.push((KugouQuality::K128, *fallback_hash));
    }
    candidates.sort_by_key(|(quality, _)| std::cmp::Reverse(quality.rank()));
    candidates.dedup_by_key(|(quality, _)| *quality);
    Ok(candidates)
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

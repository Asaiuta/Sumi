use super::{
    url_policy::{self, StreamProvider},
    ResolvedCatalogStream,
};
use crate::{
    application::{
        catalog::{KugouQuality, KugouQualityHash, ProviderTrackMetadata},
        ncm::comments::providers,
        AppError,
    },
    TrackId,
};
use md5::{Digest, Md5};
use reqwest::Client;
use serde_json::Value;

impl KugouQuality {
    fn rank(self) -> u8 {
        match self {
            Self::K128 => 0,
            Self::K320 => 1,
            Self::Flac => 2,
            Self::Flac24 => 3,
        }
    }

    fn kugou_name(self) -> &'static str {
        match self {
            Self::K128 => "128",
            Self::K320 => "320",
            Self::Flac => "flac",
            Self::Flac24 => "high",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::K128 => "standard",
            Self::K320 => "higher",
            Self::Flac => "lossless",
            Self::Flac24 => "hires",
        }
    }
}

pub(crate) async fn resolve(
    client: &Client,
    track_id: TrackId,
    metadata: Option<ProviderTrackMetadata>,
    requested_level: Option<&str>,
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

async fn resolve_kugou(
    client: &Client,
    track_id: TrackId,
    metadata: &ProviderTrackMetadata,
    requested_level: Option<&str>,
) -> Result<(String, String), AppError> {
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
    let mut candidates = kugou_quality_candidates(requested_level, quality_hashes, &hash);
    for (quality, candidate_hash) in candidates.drain(..) {
        let mut params = super::super::service::gateway_defaults();
        let mid = params.get("mid").cloned().unwrap_or_default();
        params.extend([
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
            ("key".into(), kugou_url_key(&candidate_hash, &mid)),
        ]);
        let signature = providers::kugou_android_signature(&params, "");
        params.insert("signature".into(), signature);
        let response = client
            .get("https://gateway.kugou.com/v5/url")
            .query(&params)
            .header("x-router", "trackercdn.kugou.com")
            .header(
                "User-Agent",
                "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
            )
            .header("kg-rc", "1")
            .header("kg-thash", "5d816a0")
            .header("kg-rec", "1")
            .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F")
            .send()
            .await
            .map_err(|error| AppError::Upstream(format!("Kugou stream request failed: {error}")))?;
        let text = crate::application::ncm::http::decode_text(response, "Kugou stream").await?;
        let payload = super::super::service::parse_kugou_json(&text)?;
        super::super::service::validate_kugou_business_status(&payload)?;
        if let Some(url) = read_kugou_stream_url(&payload) {
            return Ok((
                url_policy::secure_provider_url(&url, StreamProvider::Kugou)?,
                quality.label().into(),
            ));
        }
    }
    Err(AppError::Upstream(
        "Kugou returned no anonymous playable quality for this track".into(),
    ))
}

pub(super) fn kugou_quality_candidates(
    requested_level: Option<&str>,
    quality_hashes: &[KugouQualityHash],
    fallback_hash: &[u8; 16],
) -> Vec<(KugouQuality, [u8; 16])> {
    let ceiling = match requested_level
        .unwrap_or("hq")
        .to_ascii_lowercase()
        .as_str()
    {
        "hires" | "hi-res" | "highres" => KugouQuality::Flac24,
        "lossless" | "flac" => KugouQuality::Flac,
        "standard" | "sq" | "lq" | "128" => KugouQuality::K128,
        _ => KugouQuality::K320,
    };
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
    candidates
}

fn kugou_url_key(hash: &[u8; 16], mid: &str) -> String {
    let hash = hex::encode(hash);
    let mut digest = Md5::new();
    digest.update(format!("{hash}57ae12eb6890223e355ccfcb74edf70d1005{mid}0"));
    format!("{:x}", digest.finalize())
}

fn read_kugou_stream_url(payload: &Value) -> Option<String> {
    let data = payload.get("data")?;
    let rows = data
        .as_array()
        .map_or_else(|| std::slice::from_ref(data), |rows| rows.as_slice());
    for row in rows {
        if row.get("extName").and_then(Value::as_str) == Some("mp4") {
            continue;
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
    }
    None
}

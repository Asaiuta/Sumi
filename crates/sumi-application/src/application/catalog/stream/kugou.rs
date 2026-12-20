use super::{
    ResolvedCatalogStream,
    url_policy::{self, StreamProvider},
};
use crate::stream_quality::{QualityPreference, StreamQuality};
use crate::{
    TrackId,
    application::AppError,
    track_metadata::{KugouQuality, KugouQualityHash, ProviderTrackMetadata},
};
use reqwest::Client;
use sumi_kugou_api::{KugouEdition, auth::KugouAccountSecret, stream};

impl From<KugouQuality> for stream::Quality {
    fn from(quality: KugouQuality) -> Self {
        match quality {
            KugouQuality::K128 => Self::K128,
            KugouQuality::K320 => Self::K320,
            KugouQuality::Flac => Self::Flac,
            KugouQuality::Flac24 => Self::Flac24,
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
    let (url, quality) =
        resolve_kugou_authenticated(client, track_id, &metadata, requested_level, secret).await?;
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
    let request = stream::AuthenticatedRequest::new(secret);
    let mut candidates = kugou_quality_candidates(requested_level, quality_hashes, &hash)?;
    for (quality, candidate_hash) in candidates.drain(..) {
        if let Some(url) = request
            .fetch(
                client,
                candidate_hash,
                quality.into(),
                album_id.as_deref(),
                album_audio_id.as_deref(),
            )
            .await?
        {
            return Ok((
                url_policy::secure_provider_url(&url, StreamProvider::Kugou)?,
                StreamQuality::Kugou(quality),
            ));
        }
    }
    Err(AppError::Upstream(
        match secret.edition {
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
        if let Some(url) = stream::fetch_anonymous(
            client,
            candidate_hash,
            quality.into(),
            album_id.as_deref(),
            album_audio_id.as_deref(),
        )
        .await?
        {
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

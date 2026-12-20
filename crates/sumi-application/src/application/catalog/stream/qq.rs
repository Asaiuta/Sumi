use super::{
    ResolvedCatalogStream,
    url_policy::{self, StreamProvider},
};
use crate::stream_quality::{QqQuality, QualityPreference, StreamQuality};
use crate::{TrackId, application::AppError, track_metadata::ProviderTrackMetadata};
use reqwest::Client;
use serde_json::Value;
use sumi_qq_api::{auth::QqAccountSecret, stream};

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
        None => stream::fetch_media_mid(client, mid, Some(secret)).await?,
    };
    let filenames = candidates
        .iter()
        .map(|candidate| candidate.full_filename(mid, media_mid.as_deref()))
        .collect::<Vec<_>>();
    let request = stream::AuthenticatedRequest::new(secret, mid, filenames);

    // Try web-player session first (verified across m4a/128/320/flac for signed-in accounts).
    if let Ok(payload) = request.web(client).await
        && let Ok(resolved) = parse_qq_stream(&payload, &candidates, mid, media_mid.as_deref())
    {
        return Ok(resolved);
    }

    // Fallback to Android authenticated vkey identity.
    let payload = request.android(client).await?;
    parse_qq_stream(&payload, &candidates, mid, media_mid.as_deref()).map_err(|_| {
        AppError::Upstream(
            "QQ returned no playable quality for this track with the current account".into(),
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QqQualityCandidate {
    format: stream::FileFormat,
    quality: QqQuality,
}

impl QqQualityCandidate {
    fn full_filename(self, mid: &str, media_mid: Option<&str>) -> String {
        self.format.full_filename(mid, media_mid)
    }
}

const QQ_QUALITY_CANDIDATES: [QqQualityCandidate; 5] = [
    QqQualityCandidate {
        format: stream::FileFormat::HiRes,
        quality: QqQuality::HiRes,
    },
    QqQualityCandidate {
        format: stream::FileFormat::Flac,
        quality: QqQuality::Flac,
    },
    QqQualityCandidate {
        format: stream::FileFormat::Mp3_320,
        quality: QqQuality::Mp3_320,
    },
    QqQualityCandidate {
        format: stream::FileFormat::Mp3_128,
        quality: QqQuality::Mp3_128,
    },
    QqQualityCandidate {
        format: stream::FileFormat::Aac,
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
    let data = stream::StreamData::parse(payload)?;
    for candidate in candidates {
        let expected = candidate.full_filename(mid, media_mid);
        let Some(path) = data.path_for(mid, &expected) else {
            continue;
        };
        let url = if crate::source_policy::looks_like_http_url(path) {
            path.to_owned()
        } else {
            format!(
                "{}/{}",
                data.sip.trim_end_matches('/'),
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
        None => stream::fetch_media_mid(client, mid, None).await?,
    };
    let filenames = candidates
        .iter()
        .map(|candidate| candidate.full_filename(mid, media_mid.as_deref()))
        .collect::<Vec<_>>();
    let payload = stream::fetch_anonymous(client, mid, &filenames).await?;
    parse_qq_stream(&payload, &candidates, mid, media_mid.as_deref())
}

#[cfg(test)]
mod tests {
    use super::{parse_qq_stream, qq_quality_candidates};
    use crate::application::AppError;
    use crate::stream_quality::QualityPreference;
    use serde_json::json;

    #[test]
    fn full_file_uses_media_mid_or_falls_back_to_song_mid() {
        let candidates = qq_quality_candidates(Some(QualityPreference::Exhigh)).unwrap();
        assert_eq!(
            candidates[0].full_filename("001qvvgF38HVc4", Some("003AbCdE567FG8")),
            "M800003AbCdE567FG8.mp3"
        );
        assert_eq!(
            candidates[0].full_filename("001qvvgF38HVc4", None),
            "M800001qvvgF38HVc4.mp3"
        );
        assert_eq!(
            candidates[0].full_filename("001qvvgF38HVc4", Some("")),
            "M800001qvvgF38HVc4.mp3"
        );
    }

    #[test]
    fn missing_qq_stream_status_codes_are_upstream_errors() {
        let filename = "M800001qvvgF38HVc4.mp3";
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

//! Resolution uses the cookie captured when the serial worker claims a job.
//! It deliberately has no playback intent, cache write or active-account commit.
use super::{DownloadJob, MAX_FILE_BYTES, network};
use crate::application::{
    AppError, jobs::Cancellation, ncm::parsers::read_song_url_rich,
    online::quality::select_quality_batch,
};
use crate::stream_quality::{NcmQuality, StreamQuality};
use futures_util::{StreamExt, stream};
use std::{future::Future, time::Duration};
use sumi_ncm_api::{NcmApiClient, NcmQuery};

pub(super) struct Source {
    pub url: String,
    pub quality: StreamQuality,
}

const PROVIDER_URL_RESOLUTION_TIMEOUT: Duration = Duration::from_secs(12);

pub(super) async fn resolve(
    client: std::sync::Arc<NcmApiClient>,
    job: &DownloadJob,
    cookie: Option<&str>,
    cancel: &Cancellation,
) -> Result<Source, AppError> {
    if job.track.track_id.ncm().is_none() {
        // Start the timer once, outside the provider's quality fallback chain.
        let deadline = tokio::time::sleep(PROVIDER_URL_RESOLUTION_TIMEOUT);
        return await_resolution_with_deadline(cancel, deadline, async {
            let source = match job.track.track_id {
                crate::TrackId::Qq(_) => {
                    super::super::catalog::stream::qq::resolve(
                        crate::application::providers::http::http_client(),
                        job.track.track_id,
                        Some(job.track.provider_metadata.clone()),
                        Some(job.quality),
                    )
                    .await?
                }
                crate::TrackId::Kugou(_) => {
                    super::super::catalog::stream::kugou::resolve(
                        crate::application::providers::http::http_client(),
                        job.track.track_id,
                        Some(job.track.provider_metadata.clone()),
                        Some(job.quality),
                    )
                    .await?
                }
                crate::TrackId::Ncm(_) => unreachable!("NCM downloads use the NCM resolver"),
            };
            let parsed = reqwest::Url::parse(&source.url)
                .map_err(|_| AppError::Upstream("Invalid download URL".into()))?;
            network::validate_url(&parsed).map_err(AppError::Upstream)?;
            Ok(Source {
                url: source.url,
                quality: source.quality,
            })
        })
        .await;
    }
    let track_id = job.track.track_id.local();
    let use_playback_url = job.settings.use_playback_url;
    let cookie = cookie.map(str::to_owned);
    let levels: Vec<_> = job
        .quality
        .ncm()
        .fallback()
        .iter()
        .copied()
        .filter(|level| {
            job.track
                .download_max_level
                .is_none_or(|ceiling| level.rank() >= ceiling.rank())
        })
        .collect();
    let resolution = async {
        for batch in levels.chunks(2) {
            let requests = batch
                .iter()
                .copied()
                .enumerate()
                .map(|(index, level): (usize, NcmQuality)| {
                    let client = client.clone();
                    let track_id = track_id.clone();
                    let cookie = cookie.clone();
                    async move {
                        (
                            index,
                            resolve_level(client, track_id, use_playback_url, cookie, level.code())
                                .await,
                        )
                    }
                })
                .collect::<Vec<_>>();
            let requests = stream::iter(requests).buffer_unordered(2);
            if let Some(source) = select_quality_batch(requests, batch.len()).await? {
                return Ok(source);
            }
        }
        Err(AppError::Upstream(
            "No complete downloadable source is available for this track".into(),
        ))
    };
    await_resolution_with_deadline(
        cancel,
        tokio::time::sleep(PROVIDER_URL_RESOLUTION_TIMEOUT),
        resolution,
    )
    .await
}

async fn resolve_level(
    client: std::sync::Arc<NcmApiClient>,
    track_id: String,
    use_playback_url: bool,
    cookie: Option<String>,
    level: &'static str,
) -> Result<Option<Source>, AppError> {
    let mut query = NcmQuery::new().param("id", &track_id).param("level", level);
    query.cookie = cookie;
    let response = if use_playback_url {
        client.song_url_v1(&query).await
    } else {
        client.song_download_url_v1(&query).await
    }
    .map_err(|_| AppError::Upstream("Could not get the download URL".into()))?;
    parse(response.body, level)
}

async fn await_resolution_with_deadline(
    cancel: &Cancellation,
    deadline: impl Future<Output = ()>,
    resolution: impl Future<Output = Result<Source, AppError>>,
) -> Result<Source, AppError> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(AppError::Cancelled),
        _ = deadline => Err(AppError::Timeout("Getting the download URL timed out".into())),
        result = resolution => result,
    }
}

fn parse(mut body: serde_json::Value, requested: &str) -> Result<Option<Source>, AppError> {
    // Dedicated download responses use an object; playback responses use an array.
    if body.get("data").is_some_and(serde_json::Value::is_object) {
        let item = body["data"].take();
        body["data"] = serde_json::json!([item]);
    }
    let Some(info) = read_song_url_rich(&body) else {
        return Ok(None);
    };
    if info.is_trial {
        return Ok(None);
    }
    if info
        .size
        .is_some_and(|size| size < 0 || size as u64 > MAX_FILE_BYTES)
    {
        return Err(AppError::Upstream(
            "The download exceeds the size limit".into(),
        ));
    }
    let Some(url) = info.url else { return Ok(None) };
    let parsed =
        reqwest::Url::parse(&url).map_err(|_| AppError::Upstream("Invalid download URL".into()))?;
    network::validate_url(&parsed).map_err(AppError::Upstream)?;
    Ok(Some(Source {
        url,
        quality: StreamQuality::Ncm(
            NcmQuality::parse(info.level.as_deref().unwrap_or(requested))
                .ok_or_else(|| AppError::Upstream("Unknown NetEase download quality".into()))?,
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedicated_and_playback_contracts_reject_trials_and_foreign_destinations() {
        for data in [
            serde_json::json!({"url":"https://m1.music.126.net/a.flac","level":"lossless"}),
            serde_json::json!([{"url":"https://m1.music.126.net/a.flac","level":"lossless"}]),
        ] {
            assert_eq!(
                parse(serde_json::json!({"data":data}), "hires")
                    .unwrap()
                    .unwrap()
                    .quality,
                StreamQuality::Ncm(NcmQuality::Lossless)
            );
        }
        assert!(
            parse(
                serde_json::json!({"data":{"url":"https://m1.music.126.net/a","freeTrialInfo":{}}}),
                "standard"
            )
            .unwrap()
            .is_none()
        );
        assert!(
            parse(
                serde_json::json!({"data":{"url":"https://example.com/a"}}),
                "standard"
            )
            .is_err()
        );
        assert!(
            parse(serde_json::json!({"data":{"url":null}}), "standard")
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn provider_resolution_returns_immediately_when_cancelled() {
        use std::{cell::Cell, future::pending, task::Poll};

        let cancel = Cancellation::default();
        let started = Cell::new(false);
        let (reply, wait_for_reply) = tokio::sync::oneshot::channel();
        let resolution = async {
            started.set(true);
            wait_for_reply.await.expect("mock provider reply")
        };
        let operation = await_resolution_with_deadline(&cancel, pending(), resolution);
        tokio::pin!(operation);

        assert!(futures_util::poll!(&mut operation).is_pending());
        assert!(started.get());
        cancel.cancel();
        assert!(matches!(
            futures_util::poll!(&mut operation),
            Poll::Ready(Err(AppError::Cancelled))
        ));
        assert!(reply.is_closed(), "in-flight resolver should be dropped");
    }

    #[tokio::test]
    async fn quality_fallback_attempts_share_one_total_deadline() {
        use std::{cell::Cell, future::poll_fn, task::Poll};

        let cancel = Cancellation::default();
        let elapsed = Cell::new(Duration::ZERO);
        let attempts = Cell::new(0);
        // Drive both the mock timer and candidate requests from the same clock.
        let sleep_until = |target| {
            let elapsed = &elapsed;
            poll_fn(move |_| {
                if elapsed.get() >= target {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
        };
        let candidate_time = Duration::from_secs(7);
        let resolution = async {
            for attempt in 1..=2 {
                attempts.set(attempt);
                sleep_until(elapsed.get() + candidate_time).await;
            }
            Ok(Source {
                url: "https://example.test/audio.flac".into(),
                quality: StreamQuality::Ncm(NcmQuality::Lossless),
            })
        };
        let operation = await_resolution_with_deadline(
            &cancel,
            sleep_until(PROVIDER_URL_RESOLUTION_TIMEOUT),
            resolution,
        );
        tokio::pin!(operation);

        assert!(futures_util::poll!(&mut operation).is_pending());
        assert_eq!(attempts.get(), 1);
        elapsed.set(Duration::from_secs(7));
        assert!(futures_util::poll!(&mut operation).is_pending());
        assert_eq!(attempts.get(), 2);
        elapsed.set(Duration::from_secs(11));
        assert!(futures_util::poll!(&mut operation).is_pending());
        elapsed.set(Duration::from_secs(12));
        assert!(matches!(
            futures_util::poll!(&mut operation),
            Poll::Ready(Err(AppError::Timeout(_)))
        ));
    }
}

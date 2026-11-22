//! Resolution uses the cookie captured when the serial worker claims a job.
//! It deliberately has no playback intent, cache write or active-account commit.
use super::{network, DownloadJob, MAX_FILE_BYTES};
use crate::application::{
    jobs::Cancellation,
    ncm::parsers::read_song_url_rich,
    online::quality::{quality_fallback_ladder, select_quality_batch},
    AppError,
};
use futures_util::{stream, StreamExt};
use ncm_api_rs::{ApiClient, Query};
use std::time::Duration;

pub(super) struct Source {
    pub url: String,
    pub quality: String,
}

pub(super) async fn resolve(
    client: std::sync::Arc<ApiClient>,
    job: &DownloadJob,
    cookie: Option<&str>,
    cancel: &Cancellation,
) -> Result<Source, AppError> {
    let track_id = job.track.track_id.local();
    let use_playback_url = job.settings.use_playback_url;
    let cookie = cookie.map(str::to_owned);
    let levels: Vec<_> = quality_fallback_ladder(&job.quality)
        .into_iter()
        .filter(|level| super::quality_allowed(level, job.track.download_max_level.as_deref()))
        .collect();
    for batch in levels.chunks(2) {
        let requests = batch
            .iter()
            .copied()
            .enumerate()
            .map(|(index, level): (usize, &'static str)| {
                let client = client.clone();
                let track_id = track_id.clone();
                let cookie = cookie.clone();
                let cancel = cancel.clone();
                async move {
                    (
                        index,
                        resolve_level(client, track_id, use_playback_url, cookie, cancel, level)
                            .await,
                    )
                }
            })
            .collect::<Vec<_>>();
        let requests = stream::iter(requests).buffer_unordered(2);
        let selected = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            selected = select_quality_batch(requests, batch.len()) => selected?,
        };
        if let Some(source) = selected {
            return Ok(source);
        }
    }
    Err(AppError::Upstream("该歌曲暂无可下载的完整音源".into()))
}

async fn resolve_level(
    client: std::sync::Arc<ApiClient>,
    track_id: String,
    use_playback_url: bool,
    cookie: Option<String>,
    cancel: Cancellation,
    level: &'static str,
) -> Result<Option<Source>, AppError> {
    cancel.check()?;
    let mut query = Query::new().param("id", &track_id).param("level", level);
    query.cookie = cookie;
    let request = async {
        if use_playback_url {
            client.song_url_v1(&query).await
        } else {
            client.song_download_url_v1(&query).await
        }
    };
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        value = tokio::time::timeout(Duration::from_secs(12), request) => value
            .map_err(|_| AppError::Timeout("获取下载地址超时".into()))?
            .map_err(|_| AppError::Upstream("获取下载地址失败".into()))?,
    };
    parse(response.body, level)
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
        return Err(AppError::Upstream("下载文件大小超过上限".into()));
    }
    let Some(url) = info.url else { return Ok(None) };
    let parsed =
        reqwest::Url::parse(&url).map_err(|_| AppError::Upstream("无效的下载地址".into()))?;
    network::validate_url(&parsed).map_err(AppError::Upstream)?;
    Ok(Some(Source {
        url,
        quality: info.level.unwrap_or_else(|| requested.into()),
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
                "lossless"
            );
        }
        assert!(parse(
            serde_json::json!({"data":{"url":"https://m1.music.126.net/a","freeTrialInfo":{}}}),
            "standard"
        )
        .unwrap()
        .is_none());
        assert!(parse(
            serde_json::json!({"data":{"url":"https://example.com/a"}}),
            "standard"
        )
        .is_err());
        assert!(parse(serde_json::json!({"data":{"url":null}}), "standard")
            .unwrap()
            .is_none());
    }
}

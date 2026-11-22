use super::{export, network, DownloadJob};
use crate::{
    application::{jobs::Cancellation, state::AppState, AppError},
    metadata::editor::{CoverChange, Patch, MAX_COVER_BYTES},
};
use std::{sync::Arc, time::Duration};

pub(super) async fn prepare(
    state: &Arc<AppState>,
    job: &DownloadJob,
    cookie: Option<&str>,
    cancel: &Cancellation,
) -> Result<(Patch, Vec<(String, String)>, Option<String>), AppError> {
    let mut patch = Patch::default();
    if job.settings.embed_meta {
        patch.fields[0] = Some(job.track.title.clone());
        patch.fields[1] = Some(job.track.artist.clone());
        patch.fields[2] = Some(job.track.album.clone());
    }
    let mut warnings = vec![];
    let mut sidecars = vec![];
    let mut cover_url = job.track.cover_url.clone();
    if job.settings.embed_cover && cover_url.is_none() {
        let mut query = ncm_api_rs::Query::new().param("ids", &job.track.track_id.local());
        query.cookie = cookie.map(str::to_owned);
        let response = tokio::select! {
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            value = tokio::time::timeout(Duration::from_secs(12), state.online.ncm_client.song_detail(&query)) => value
        };
        if let Ok(Ok(response)) = response {
            if let crate::TrackId::Ncm(id) = job.track.track_id {
                cover_url = crate::application::ncm::parsers::read_song_detail(&response.body, id)
                    .and_then(|detail| detail.cover_url);
            }
        } else {
            warnings.push("封面信息获取失败，音频已保留".into());
        }
    }
    if job.settings.embed_lyric || job.settings.write_lrc || job.settings.save_ttml {
        let mut query = ncm_api_rs::Query::new().param("id", &job.track.track_id.local());
        query.cookie = cookie.map(str::to_owned);
        let response = tokio::select! { _ = cancel.cancelled() => return Err(AppError::Cancelled), value = tokio::time::timeout(Duration::from_secs(12), state.online.ncm_client.lyric_new(&query)) => value };
        if let Ok(Ok(response)) = response {
            let lines = crate::application::lyrics::read_lyric_lines_from_payload(&response.body);
            if !lines.is_empty() {
                let lrc = export::lrc(&lines, job.settings.lyric_format);
                let ttml = export::ttml(&lines);
                if lrc.len() <= 256 * 1024 && ttml.len() <= 1024 * 1024 {
                    if job.settings.embed_lyric {
                        patch.fields[8] = Some(lrc.clone());
                    }
                    if job.settings.write_lrc {
                        sidecars.push(("lrc".into(), lrc));
                    }
                    if job.settings.save_ttml {
                        sidecars.push(("ttml".into(), ttml));
                    }
                } else {
                    warnings.push("歌词超过大小上限".to_string());
                }
            }
        } else {
            warnings.push("歌词获取失败，音频已保留".into());
        }
    }
    if job.settings.embed_cover {
        if let Some(url) = &cover_url {
            match cover(url, cancel).await {
                Ok(bytes) => patch.cover = CoverChange::Replace(bytes.into()),
                Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                Err(_) => warnings.push("封面获取失败，音频已保留".into()),
            }
        }
    }
    Ok((
        patch,
        sidecars,
        if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("；"))
        },
    ))
}
async fn cover(url: &str, cancel: &Cancellation) -> Result<Vec<u8>, AppError> {
    let url =
        reqwest::Url::parse(url).map_err(|_| AppError::InvalidInput("封面地址无效".into()))?;
    network::validate_url(&url).map_err(AppError::InvalidInput)?;
    let client = network::client().map_err(AppError::Failed)?;
    let request = async {
        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(|_| AppError::Upstream("封面请求失败".into()))?;
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|n| n > MAX_COVER_BYTES as u64)
        {
            return Err(AppError::Upstream("封面响应无效或过大".into()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| AppError::Upstream("封面响应失败".into()))?
        {
            if bytes.len() + chunk.len() > MAX_COVER_BYTES {
                return Err(AppError::Upstream("封面过大".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        crate::metadata::editor::validate_cover(&bytes).map_err(AppError::Upstream)?;
        Ok(bytes)
    };
    tokio::select! { _ = cancel.cancelled() => Err(AppError::Cancelled), value = tokio::time::timeout(Duration::from_secs(12), request) => value.map_err(|_| AppError::Timeout("封面超时".into()))? }
}

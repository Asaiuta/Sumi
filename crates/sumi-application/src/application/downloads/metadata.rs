use super::{DownloadJob, export, network};
use crate::{
    application::{AppError, jobs::Cancellation, state::AppState},
    metadata::editor::{CoverChange, MAX_COVER_BYTES, Patch},
};
use std::{sync::Arc, time::Duration};

pub(super) async fn prepare(
    state: &Arc<AppState>,
    job: &DownloadJob,
    cookie: Option<&str>,
    cancel: &Cancellation,
) -> Result<(Patch, Vec<(String, String)>, Option<String>), AppError> {
    let mut patch = Patch::default();
    let download_client = state.network.clients.load_full().download.clone();
    if job.settings.embed_meta {
        patch.fields[0] = Some(job.track.title.clone());
        patch.fields[1] = Some(job.track.artist.clone());
        patch.fields[2] = Some(job.track.album.clone());
    }
    let mut warnings = vec![];
    let mut sidecars = vec![];
    let mut cover_url = job.track.cover_url.clone();
    if job.settings.embed_cover && cover_url.is_none() && job.track.track_id.ncm().is_some() {
        let mut query = sumi_ncm_api::NcmQuery::new().param("ids", &job.track.track_id.local());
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
            warnings.push("Could not retrieve cover information; the audio was kept".into());
        }
    }
    if job.settings.embed_lyric || job.settings.write_lrc || job.settings.save_ttml {
        let lyric_result = if job.track.track_id.ncm().is_some() {
            let mut query = sumi_ncm_api::NcmQuery::new().param("id", &job.track.track_id.local());
            query.cookie = cookie.map(str::to_owned);
            let response = tokio::select! {
                _ = cancel.cancelled() => return Err(AppError::Cancelled),
                value = tokio::time::timeout(
                    Duration::from_secs(12),
                    state.online.ncm_client.lyric_new(&query),
                ) => value
                    .map_err(|_| AppError::Timeout("Lyrics request timed out".into()))?
                    .map_err(|error| AppError::Upstream(error.to_string()))?,
            };
            crate::application::lyrics::read_lyric_lines_from_payload(&response.body)
                .map_err(AppError::Failed)
        } else {
            let request = crate::application::catalog::CatalogLyricsRequest {
                track_id: job.track.track_id,
                metadata: Some(job.track.provider_metadata.clone()),
                title: job.track.title.clone(),
                artist: Some(job.track.artist.clone()),
                duration_secs: job.track.duration_secs,
                format_order: crate::application::lyrics::OnlineLyricFormat::default_order(),
            };
            let catalog = crate::application::AppServices::from_state(state).public_catalog();
            match catalog.lyrics(request, cancel.clone()) {
                Ok(ticket) => ticket.result().await.map(|lyrics| lyrics.lines),
                Err(error) => Err(error),
            }
        };
        match lyric_result {
            Ok(lines) if !lines.is_empty() => {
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
                    warnings.push("Lyrics exceed the size limit".to_string());
                }
            }
            Ok(_) => {}
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(_) => warnings.push("Could not retrieve lyrics; the audio was kept".into()),
        }
    }
    if job.settings.embed_cover
        && let Some(url) = &cover_url
    {
        match cover(url, cancel, download_client).await {
            Ok(bytes) => patch.cover = CoverChange::Replace(bytes.into()),
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(_) => warnings.push("Could not retrieve the cover; the audio was kept".into()),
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
async fn cover(
    url: &str,
    cancel: &Cancellation,
    client: reqwest::Client,
) -> Result<Vec<u8>, AppError> {
    let parsed =
        reqwest::Url::parse(url).map_err(|_| AppError::InvalidInput("Invalid cover URL".into()))?;
    network::validate_url(&parsed).map_err(AppError::InvalidInput)?;
    let cover =
        super::super::assets::remote::fetch_with_client(url, MAX_COVER_BYTES, cancel, client)
            .await?
            .ok_or_else(|| AppError::Upstream("Cover is unavailable".into()))?;
    crate::metadata::editor::validate_cover(&cover.bytes).map_err(AppError::Upstream)?;
    Ok(cover.bytes.to_vec())
}

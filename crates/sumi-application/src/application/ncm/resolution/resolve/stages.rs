use futures_util::{stream, StreamExt};
use sumi_ncm_api::NcmQuery;

use crate::application::online::quality::{quality_fallback_ladder, select_quality_batch};

use super::{
    accept_ncm_url, fetch_ncm_detail, fetch_ncm_url_info, needs_track_detail,
    persist_resolved_track, read_song_detail, AppError, NcmTrackDetail, RequestContext,
    ResolveNcmTrackRequest, ResolvedNcmTrack,
};

pub(super) async fn resolve_downloaded_file(
    data: &RequestContext,
    request: &ResolveNcmTrackRequest,
    level: &str,
    bypass_cache: bool,
) -> Result<Option<ResolvedNcmTrack>, AppError> {
    if !bypass_cache {
        let state = data.state.clone();
        let id = request.song_id;
        let Some(quality) = crate::stream_quality::NcmQuality::parse(level) else {
            return Ok(None);
        };
        let quality = crate::stream_quality::QualityPreference::from_ncm(quality);
        let downloaded = data
            .state
            .db_jobs
            .spawn_blocking(move |cancel| {
                cancel.check()?;
                crate::application::downloaded_files::find_file(&state.app_db, id, quality)
            })?
            .result()
            .await?;
        if let Some(downloaded) = downloaded {
            if let Ok(local_path) =
                crate::source_policy::validate_path(&downloaded.path.to_string_lossy())
            {
                return Ok(Some(ResolvedNcmTrack {
                    song_id: request.song_id,
                    stream_url: local_path,
                    source_page_url: request.source_page_url.clone(),
                    title: request.title.clone(),
                    artist: request.artist.clone(),
                    album: request.album.clone(),
                    cover_url: request.artwork_url.clone(),
                    duration_secs: request.duration_secs,
                    actual_level: match downloaded.quality {
                        crate::stream_quality::StreamQuality::Ncm(quality) => {
                            Some(quality.code().into())
                        }
                        _ => {
                            return Err(AppError::Failed(
                                "Stored NCM download has a foreign quality".into(),
                            ));
                        }
                    },
                }));
            }
        }
    }

    Ok(None)
}

pub(super) async fn resolve_cached_file(
    data: &RequestContext,
    request: &ResolveNcmTrackRequest,
    ncm: u64,
    level: &str,
    cookie: Option<&str>,
    bypass_cache: bool,
) -> Result<Option<ResolvedNcmTrack>, AppError> {
    let cache = data.state.online.ncm_audio_cache.clone();
    let song_id = request.song_id;
    let requested_level = level.to_string();
    let failed_source = request.failed_source.clone();
    let cached = data
        .state
        .db_jobs
        .spawn_blocking(move |cancel| {
            cancel.check()?;
            if bypass_cache {
                if let Some(source) = failed_source {
                    if let Err(error) =
                        cache.discard_failed_source(song_id, &requested_level, &source)
                    {
                        log::warn!("Failed to discard NCM cache for song {song_id}: {error}");
                    }
                }
                Ok(None)
            } else {
                Ok(cache.lookup(song_id, &requested_level))
            }
        })?
        .result()
        .await?;

    if !bypass_cache {
        if let Some(cached) = cached {
            match crate::source_policy::validate_path(&cached.path.to_string_lossy()) {
                Ok(local_path) => {
                    let detail = if needs_track_detail(request) {
                        fetch_ncm_detail(data, ncm, cookie).await
                    } else {
                        NcmTrackDetail::default()
                    };
                    let track = ResolvedNcmTrack {
                        song_id: request.song_id,
                        stream_url: local_path,
                        source_page_url: request.source_page_url.clone(),
                        title: detail.title.or_else(|| request.title.clone()),
                        artist: detail.artist.or_else(|| request.artist.clone()),
                        album: detail.album.or_else(|| request.album.clone()),
                        cover_url: detail.cover_url.or_else(|| request.artwork_url.clone()),
                        duration_secs: request.duration_secs,
                        actual_level: Some(cached.level),
                    };
                    persist_resolved_track(data, &track, level).await?;
                    log::info!("NCM resolve track {} -> CACHE HIT", track.song_id);
                    return Ok(Some(track));
                }
                Err(err) => {
                    log::warn!(
                        "NCM cached path for song {} rejected ({}); resolving fresh",
                        request.song_id,
                        err
                    );
                }
            }
        }
    }

    Ok(None)
}

pub(super) async fn resolve_upstream(
    data: &RequestContext,
    request: ResolveNcmTrackRequest,
    ncm: u64,
    level: &str,
    cookie: Option<String>,
    fallback_enabled: bool,
    allow_trial: bool,
) -> Result<ResolvedNcmTrack, AppError> {
    let detail_query = {
        let mut detail_query = NcmQuery::new().param("ids", &ncm.to_string());
        if let Some(cookie) = cookie.as_deref() {
            detail_query.cookie = Some(cookie.to_string());
        }
        detail_query
    };

    let start = std::time::Instant::now();

    // First attempt at the requested tier, resolved in parallel with the song
    // detail lookup (which is tier-independent).
    let first_url_future = fetch_ncm_url_info(data, ncm, level, cookie.as_deref());
    let (first_url_result, detail_result) =
        tokio::join!(first_url_future, data.client.song_detail(&detail_query));

    // A transport-level failure on the first call surfaces as an upstream error,
    // matching the prior behaviour (do not mask infrastructure problems).
    let first_info = match first_url_result {
        Ok(info) => info,
        Err(err) => {
            log::warn!(
                "NCM resolve track {} URL -> ERROR: {} ({:.1?})",
                request.song_id,
                err,
                start.elapsed()
            );
            return Err(AppError::from(err));
        }
    };

    let mut chosen = accept_ncm_url(first_info, allow_trial);

    // Walk the rest of the ladder only when the requested tier was unusable.
    if chosen.is_none() && fallback_enabled {
        let tiers: Vec<_> = quality_fallback_ladder(level)
            .into_iter()
            .filter(|tier| !tier.eq_ignore_ascii_case(level))
            .collect();
        for batch in tiers.chunks(2) {
            let requests = batch
                .iter()
                .copied()
                .enumerate()
                .map(|(index, tier): (usize, &'static str)| {
                    let data = data.clone();
                    let cookie = cookie.clone();
                    async move {
                        (
                            index,
                            tier,
                            fetch_ncm_url_info(&data, ncm, tier, cookie.as_deref()).await,
                        )
                    }
                })
                .collect::<Vec<_>>();
            let requests =
                stream::iter(requests)
                    .buffer_unordered(2)
                    .map(|(index, tier, result)| {
                        let result = match result {
                            Ok(info) => Ok(accept_ncm_url(info, allow_trial)),
                            Err(err) => {
                                log::warn!(
                                    "NCM resolve track {} fallback tier {} -> ERROR: {}",
                                    request.song_id,
                                    tier,
                                    err
                                );
                                Ok::<_, AppError>(None)
                            }
                        };
                        (index, result)
                    });
            chosen = select_quality_batch(requests, batch.len()).await?;
            if chosen.is_some() {
                break;
            }
        }
    }

    let chosen = match chosen {
        Some(info) => info,
        None => {
            return Err(AppError::Upstream(
                "NCM song URL unavailable after fallback".to_string(),
            ));
        }
    };

    let raw_url = match chosen.url.as_deref() {
        Some(url) => url,
        None => {
            return Err(AppError::Upstream("NCM song URL unavailable".to_string()));
        }
    };

    let stream_url = match crate::source_policy::validate_path(raw_url) {
        Ok(value) => value,
        Err(err) => {
            return Err(AppError::Upstream(format!(
                "NCM song URL rejected: {}",
                err
            )));
        }
    };
    let actual_level = chosen.level.clone();

    let detail = match detail_result {
        Ok(response) => read_song_detail(&response.body, ncm),
        Err(err) => {
            log::warn!(
                "NCM resolve track {} detail -> ERROR: {} ({:.1?})",
                request.song_id,
                err,
                start.elapsed()
            );
            None
        }
    }
    .unwrap_or_default();

    let track = ResolvedNcmTrack {
        song_id: request.song_id,
        stream_url,
        source_page_url: request.source_page_url,
        title: detail.title.or(request.title),
        artist: detail.artist.or(request.artist),
        album: detail.album.or(request.album),
        cover_url: detail.cover_url.or(request.artwork_url),
        duration_secs: request.duration_secs,
        actual_level,
    };

    persist_resolved_track(data, &track, level).await?;

    log::info!(
        "NCM resolve track {} -> OK ({:.1?})",
        track.song_id,
        start.elapsed()
    );

    Ok(track)
}

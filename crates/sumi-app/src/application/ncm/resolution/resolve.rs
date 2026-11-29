use super::{
    accept_ncm_url, fetch_ncm_detail, fetch_ncm_url_info, ncm_id, needs_track_detail,
    persist_resolved_track, read_song_detail, AppError, NcmTrackDetail, RequestContext,
    ResolveNcmTrackRequest, ResolvedNcmTrack,
};

mod stages;
use stages::{resolve_cached_file, resolve_downloaded_file, resolve_upstream};

pub(in crate::application::ncm) async fn resolve(
    data: &RequestContext,
    request: ResolveNcmTrackRequest,
    bypass_cache: bool,
) -> Result<ResolvedNcmTrack, AppError> {
    let ncm = ncm_id(request.song_id)?;
    let online = data.state.online.online_settings.get();
    let level = request
        .level
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(online.default_level.as_str())
        .to_owned();
    let cookie = data.cookie.clone();

    if !bypass_cache {
        if let Some(track) = resolve_downloaded_file(data, &request, &level, false).await? {
            return Ok(track);
        }
    }

    let fallback_enabled = online.quality_fallback_enabled;
    let allow_trial = online.allow_trial_playback;

    if let Some(track) =
        resolve_cached_file(data, &request, ncm, &level, cookie.as_deref(), bypass_cache).await?
    {
        return Ok(track);
    }

    resolve_upstream(
        data,
        request,
        ncm,
        &level,
        cookie,
        fallback_enabled,
        allow_trial,
    )
    .await
}

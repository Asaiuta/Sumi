use super::{
    invalid,
    native_operations::{checked, require_user},
    ncm_id,
};

use sumi_ncm_api::NcmQuery;

use super::{AppError, RequestContext, types::*};
use super::{
    DailySongDislikeRequest, EntityTracksRequest, HeartbeatTracksRequest, PersonalFmTrashRequest,
    SongDetailTracksRequest, inject_active_ncm_cookie, ncm_error, read_artist_tracks,
    read_daily_dislike_replacement, read_daily_song_tracks, read_heartbeat_tracks,
    read_page_has_more, read_personal_fm_tracks, read_song_detail_tracks,
};
const ARTIST_TRACK_PAGE_SIZE: i64 = 50;
const ARTIST_TRACK_PAGE_SIZE_MAX: i64 = 100;

pub(super) async fn list_ncm_daily_song_tracks(
    data: &RequestContext,
    user: u64,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let body = account_response(data, user, NcmQuery::new(), |query| async move {
        data.client.recommend_songs(&query).await
    })
    .await?;
    Ok(read_daily_song_tracks(&body))
}

pub(super) async fn list_ncm_song_detail_tracks(
    data: &RequestContext,
    body: SongDetailTracksRequest,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let ids = body
        .ids
        .into_iter()
        .map(ncm_id)
        .collect::<Result<Vec<_>, _>>()?;
    if ids.is_empty() {
        return invalid("NCM song ids must include at least one positive id");
    }

    let mut query = NcmQuery::new().param(
        "ids",
        &ids.iter().map(u64::to_string).collect::<Vec<_>>().join(","),
    );
    inject_active_ncm_cookie(data, &mut query);

    match data.client.song_detail(&query).await {
        Ok(response) => Ok(read_song_detail_tracks(&response.body)),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_personal_fm_tracks(
    data: &RequestContext,
    user: u64,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let body = account_response(data, user, NcmQuery::new(), |query| async move {
        data.client.personal_fm(&query).await
    })
    .await?;
    Ok(read_personal_fm_tracks(&body))
}

pub(super) async fn list_ncm_heartbeat_tracks(
    data: &RequestContext,
    body: HeartbeatTracksRequest,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let song_id = ncm_id(body.song_id)?;
    if body.playlist_id <= 0 {
        return invalid("NCM heartbeat playlist id must be positive");
    }

    let start_song_id = body
        .start_song_id
        .map(ncm_id)
        .transpose()?
        .unwrap_or(song_id);
    let count = body.count.unwrap_or(1).clamp(1, 50);

    let query = NcmQuery::new()
        .param("id", &song_id.to_string())
        .param("pid", &body.playlist_id.to_string())
        .param("sid", &start_song_id.to_string())
        .param("count", &count.to_string());
    let response = account_response(data, body.user_id, query, |query| async move {
        data.client.playmode_intelligence_list(&query).await
    })
    .await?;
    Ok(read_heartbeat_tracks(&response))
}

pub(in crate::application) async fn trash_ncm_personal_fm_track(
    data: &RequestContext,
    body: PersonalFmTrashRequest,
) -> Result<(), AppError> {
    let song_id = ncm_id(body.song_id)?;

    let seconds = body.played_secs.unwrap_or(0.0);
    if !seconds.is_finite() || seconds < 0.0 {
        return invalid("FM playback seconds must be finite and non-negative");
    }
    let query = NcmQuery::new()
        .param("id", &song_id.to_string())
        .param("time", &seconds.floor().to_string());
    account_response(data, body.user_id, query, |query| async move {
        data.client.fm_trash(&query).await
    })
    .await?;
    Ok(())
}

pub(super) async fn dislike_ncm_daily_song(
    data: &RequestContext,
    body: DailySongDislikeRequest,
) -> Result<Option<NcmTrackSummary>, AppError> {
    let song_id = ncm_id(body.song_id)?;

    let query = NcmQuery::new().param("id", &song_id.to_string());
    let response = account_response(data, body.user_id, query, |query| async move {
        data.client.recommend_songs_dislike(&query).await
    })
    .await?;
    Ok(read_daily_dislike_replacement(&response))
}

pub(super) async fn list_ncm_album_tracks(
    data: &RequestContext,
    body: EntityTracksRequest,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let id = body.id;
    if id <= 0 {
        return invalid("NCM album id must be positive");
    }

    let mut query = NcmQuery::new().param("id", &id.to_string());
    inject_active_ncm_cookie(data, &mut query);

    match data.client.album(&query).await {
        Ok(response) => Ok(read_song_detail_tracks(&response.body)),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_artist_tracks(
    data: &RequestContext,
    body: EntityTracksRequest,
) -> Result<ArtistTracksPage, AppError> {
    let id = body.id;
    if id <= 0 {
        return invalid("NCM artist id must be positive");
    }

    let limit = body
        .limit
        .unwrap_or(ARTIST_TRACK_PAGE_SIZE)
        .clamp(1, ARTIST_TRACK_PAGE_SIZE_MAX);
    let offset = body.offset.unwrap_or(0).max(0);
    let order = match body.order.as_deref() {
        Some("time") => "time",
        _ => "hot",
    };

    let mut query = NcmQuery::new()
        .param("id", &id.to_string())
        .param("limit", &limit.to_string())
        .param("offset", &offset.to_string())
        .param("order", order);
    inject_active_ncm_cookie(data, &mut query);

    match data.client.artist_songs(&query).await {
        Ok(response) => {
            let tracks = read_artist_tracks(&response.body);
            let has_more = read_page_has_more(&response.body, limit, offset, tracks.len());
            Ok(ArtistTracksPage { tracks, has_more })
        }
        Err(err) => ncm_error(err),
    }
}

// Reuse the provider admission/commit lane and business-code checker. The send
// closure is the sole SDK boundary, also used by deterministic offline fixtures.
async fn account_response<F, Fut>(
    data: &RequestContext,
    user: u64,
    mut query: NcmQuery,
    send: F,
) -> Result<serde_json::Value, AppError>
where
    F: FnOnce(NcmQuery) -> Fut,
    Fut: std::future::Future<
            Output = Result<sumi_ncm_api::NcmApiResponse, sumi_ncm_api::NcmApiError>,
        >,
{
    require_user(data, user)?;
    data.commit(|_| Ok(())).await?;
    inject_active_ncm_cookie(data, &mut query);
    checked(send(query).await?)
}

#[cfg(test)]
mod tests;

use super::{invalid, ncm_id, upstream};

use sumi_ncm_api::NcmQuery;

use super::{AppError, RequestContext, types::*};
use super::{
    PlaylistDetailRequest, PlaylistTrackUpdateRequest, PlaylistTracksRequest, UserPlaylistsRequest,
    active_ncm_cookie, filter_playlist_summaries, inject_active_ncm_cookie, ncm_error,
    read_non_empty_string, read_playlist_summary, read_playlist_tracks, read_user_playlists,
};
pub(super) async fn list_ncm_user_playlists(
    data: &RequestContext,
    body: UserPlaylistsRequest,
) -> Result<Vec<NcmPlaylistSummary>, AppError> {
    let request = body;
    if request.uid <= 0 {
        return invalid("NCM user id must be positive");
    }

    let mut query = NcmQuery::new().param("uid", &request.uid.to_string());
    if let Some(limit) = request.limit.filter(|value| *value > 0) {
        query = query.param("limit", &limit.to_string());
    }
    if let Some(offset) = request.offset.filter(|value| *value >= 0) {
        query = query.param("offset", &offset.to_string());
    }
    if let Some(cookie) = active_ncm_cookie(data) {
        query.cookie = Some(cookie);
    }

    match data.client.user_playlist(&query).await {
        Ok(response) => {
            let mode =
                request.mode.as_deref().map(str::trim).filter(|value| {
                    *value == "created-playlists" || *value == "collected-playlists"
                });
            let playlists =
                filter_playlist_summaries(read_user_playlists(&response.body), request.uid, mode);
            Ok(playlists)
        }
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn get_ncm_playlist_detail(
    data: &RequestContext,
    body: PlaylistDetailRequest,
) -> Result<NcmPlaylistSummary, AppError> {
    let request = body;
    if request.id <= 0 {
        return invalid("NCM playlist id must be positive");
    }

    let mut query = NcmQuery::new().param("id", &request.id.to_string());
    inject_active_ncm_cookie(data, &mut query);

    match data.client.playlist_detail(&query).await {
        Ok(response) => match response
            .body
            .get("playlist")
            .and_then(read_playlist_summary)
        {
            Some(playlist) => Ok(playlist),
            None => upstream("Invalid NCM playlist detail payload"),
        },
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_playlist_tracks(
    data: &RequestContext,
    body: PlaylistTracksRequest,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let request = body;
    if request.id <= 0 {
        return invalid("NCM playlist id must be positive");
    }

    let mut query = NcmQuery::new().param("id", &request.id.to_string());
    if let Some(limit) = request.limit.filter(|value| *value > 0) {
        query = query.param("limit", &limit.to_string());
    }
    if let Some(offset) = request.offset.filter(|value| *value >= 0) {
        query = query.param("offset", &offset.to_string());
    }
    inject_active_ncm_cookie(data, &mut query);

    match data.client.playlist_track_all(&query).await {
        Ok(response) => Ok(read_playlist_tracks(&response.body)),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn update_ncm_playlist_tracks(
    data: &RequestContext,
    body: PlaylistTrackUpdateRequest,
) -> Result<usize, AppError> {
    let request = body;
    if request.playlist_id <= 0 {
        return invalid("NCM playlist id must be positive");
    }

    let song_ids = request
        .song_ids
        .into_iter()
        .map(ncm_id)
        .collect::<Result<Vec<_>, _>>()?;
    if song_ids.is_empty() {
        return invalid("NCM song ids must include at least one positive id");
    }

    let op = request
        .op
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("add");
    if op != "add" && op != "del" {
        return invalid("NCM playlist track op must be add or del");
    }

    let mut query = NcmQuery::new()
        .param("pid", &request.playlist_id.to_string())
        .param(
            "tracks",
            &song_ids
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(","),
        )
        .param("op", op);
    inject_active_ncm_cookie(data, &mut query);

    match data.client.playlist_tracks(&query).await {
        Ok(response) => {
            let code = response
                .body
                .get("code")
                .and_then(serde_json::Value::as_i64);
            if code.is_some_and(|value| value != 200) {
                let message = response
                    .body
                    .get("message")
                    .or_else(|| response.body.get("msg"))
                    .and_then(read_non_empty_string)
                    .unwrap_or_else(|| "Failed to update NCM playlist tracks".to_string());
                return upstream(message);
            }

            Ok(song_ids.len())
        }
        Err(err) => ncm_error(err),
    }
}

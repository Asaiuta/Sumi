use super::invalid;

use ncm_api_rs::Query;

use super::{
    inject_active_ncm_cookie, ncm_error, read_cloud_tracks_page, read_likelist_ids,
    CloudDeleteRequest, CloudMatchRequest, CloudTracksRequest, LikelistRequest,
};
use super::{types::*, AppError, RequestContext};
pub(super) async fn list_ncm_likelist_ids(
    data: &RequestContext,
    body: LikelistRequest,
) -> Result<Vec<i64>, AppError> {
    let uid = body.uid;
    if uid <= 0 {
        return invalid("NCM user id must be positive");
    }

    let mut query = Query::new().param("uid", &uid.to_string());
    inject_active_ncm_cookie(data, &mut query);

    match data.client.likelist(&query).await {
        Ok(response) => Ok(read_likelist_ids(&response.body)),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_cloud_tracks(
    data: &RequestContext,
    body: CloudTracksRequest,
) -> Result<NcmCloudTracksPage, AppError> {
    let request = body;
    let mut query = Query::new();
    if let Some(limit) = request.limit.filter(|value| *value > 0) {
        query = query.param("limit", &limit.to_string());
    }
    if let Some(offset) = request.offset.filter(|value| *value >= 0) {
        query = query.param("offset", &offset.to_string());
    }
    inject_active_ncm_cookie(data, &mut query);

    match data.client.user_cloud(&query).await {
        Ok(response) => {
            let page = read_cloud_tracks_page(&response.body);
            Ok(page)
        }
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn delete_ncm_cloud_track(
    data: &RequestContext,
    body: CloudDeleteRequest,
) -> Result<(), AppError> {
    let song_id = body.song_id;
    if song_id <= 0 {
        return invalid("NCM cloud song id must be positive");
    }

    let mut query = Query::new().param("id", &song_id.to_string());
    inject_active_ncm_cookie(data, &mut query);

    match data.client.user_cloud_del(&query).await {
        Ok(_) => Ok(()),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn match_ncm_cloud_track(
    data: &RequestContext,
    body: CloudMatchRequest,
) -> Result<(), AppError> {
    let request = body;
    if request.user_id <= 0 {
        return invalid("NCM user id must be positive");
    }
    if Some(request.user_id) != data.user_id {
        return Err(AppError::Conflict("Cloud mutation account changed".into()));
    }
    if request.song_id <= 0 {
        return invalid("NCM cloud song id must be positive");
    }
    if request.adjust_song_id <= 0 {
        return invalid("NCM target song id must be positive");
    }
    if request.song_id == request.adjust_song_id {
        return invalid("NCM cloud target song id must differ from the source song id");
    }

    let mut query = Query::new()
        .param("uid", &request.user_id.to_string())
        .param("sid", &request.song_id.to_string())
        .param("asid", &request.adjust_song_id.to_string());
    inject_active_ncm_cookie(data, &mut query);

    match data.client.cloud_match(&query).await {
        Ok(_) => Ok(()),
        Err(err) => ncm_error(err),
    }
}

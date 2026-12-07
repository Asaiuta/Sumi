use super::{invalid, ncm_id};

use sumi_ncm_api::NcmQuery;

use super::{AppError, RequestContext, types::*};
use super::{
    CloudDeleteRequest, CloudMatchRequest, CloudTracksRequest, LikelistRequest,
    inject_active_ncm_cookie, ncm_error, read_cloud_tracks_page, read_likelist_ids,
};
pub(super) async fn list_ncm_likelist_ids(
    data: &RequestContext,
    body: LikelistRequest,
) -> Result<Vec<crate::TrackId>, AppError> {
    let uid = body.uid;
    if uid <= 0 {
        return invalid("NCM user id must be positive");
    }

    let mut query = NcmQuery::new().param("uid", &uid.to_string());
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
    let mut query = NcmQuery::new();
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
    let song_id = ncm_id(body.song_id)?;

    let mut query = NcmQuery::new().param("id", &song_id.to_string());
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
    match_with(data, body, |query| async move {
        data.client.cloud_match(&query).await
    })
    .await
}

// The provider seam keeps validation and business-response handling on the
// production path while allowing deterministic, network-free race tests.
async fn match_with<F, Fut>(
    data: &RequestContext,
    body: CloudMatchRequest,
    send: F,
) -> Result<(), AppError>
where
    F: FnOnce(NcmQuery) -> Fut,
    Fut: std::future::Future<
            Output = Result<sumi_ncm_api::NcmApiResponse, sumi_ncm_api::NcmApiError>,
        >,
{
    let request = body;
    if request.user_id <= 0 {
        return invalid("NCM user id must be positive");
    }
    if Some(request.user_id) != data.user_id {
        return Err(AppError::Conflict("Cloud mutation account changed".into()));
    }
    if request
        .account_revision
        .is_some_and(|revision| revision != data.revision)
    {
        return Err(AppError::Conflict("Cloud mutation account changed".into()));
    }
    if data.cookie.is_none() {
        return Err(AppError::Unauthorized("NetEase cloud account".into()));
    }
    let song_id = ncm_id(request.song_id)?;
    let adjust_song_id = ncm_id(request.adjust_song_id)?;
    if song_id > i64::MAX as u64 || adjust_song_id > i64::MAX as u64 {
        return invalid("NCM song id is out of range");
    }
    if song_id == adjust_song_id {
        return invalid("NCM cloud target song id must differ from the source song id");
    }

    let mut query = NcmQuery::new()
        .param("uid", &request.user_id.to_string())
        .param("sid", &song_id.to_string())
        .param("asid", &adjust_song_id.to_string());
    inject_active_ncm_cookie(data, &mut query);

    data.commit(|_| Ok(())).await?;
    let response = send(query).await.map_err(|error| match error {
        sumi_ncm_api::NcmApiError::Transport(_)
        | sumi_ncm_api::NcmApiError::Decode(_)
        | sumi_ncm_api::NcmApiError::Crypto(_)
        | sumi_ncm_api::NcmApiError::InvalidResponse => {
            AppError::OutcomeUnknown(format!("NCM cloud match: {error}"))
        }
        other => other.into(),
    })?;
    if response.body["code"].as_i64().is_none() {
        return Err(AppError::OutcomeUnknown(
            "NCM cloud match response omitted its status code".into(),
        ));
    }
    super::native_operations::checked(response)?;
    Ok(())
}

#[cfg(test)]
mod tests;

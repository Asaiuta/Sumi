use super::invalid;

use sumi_ncm_api::NcmQuery;

use super::types::NcmTrackSummary;
use super::{
    inject_active_ncm_cookie, ncm_error, read_search_playlists, read_search_tracks,
    read_song_detail_tracks, SearchTracksRequest,
};
use super::{types::*, AppError, RequestContext};

pub(super) async fn search_ncm_tracks(
    data: &RequestContext,
    body: SearchTracksRequest,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let request = body;
    let keywords = request.keywords.trim();
    if keywords.is_empty() {
        return invalid("NCM search keywords must not be empty");
    }

    let mut query = NcmQuery::new()
        .param("keywords", keywords)
        .param("type", "1");
    if let Some(limit) = request.limit.filter(|value| *value > 0) {
        query = query.param("limit", &limit.to_string());
    }
    if let Some(offset) = request.offset.filter(|value| *value >= 0) {
        query = query.param("offset", &offset.to_string());
    }
    inject_active_ncm_cookie(data, &mut query);

    let response = match data.client.cloudsearch(&query).await {
        Ok(response) => response,
        Err(err) => {
            log::warn!(
                "NCM cloudsearch tracks failed, falling back to search: {}",
                err
            );
            match data.client.search(&query).await {
                Ok(response) => response,
                Err(search_err) => {
                    log::warn!(
                        "NCM search fallback after cloudsearch failed: {}",
                        search_err
                    );
                    return ncm_error(err);
                }
            }
        }
    };
    let tracks =
        enrich_missing_search_track_artwork(data, read_search_tracks(&response.body)).await;

    Ok(tracks)
}

async fn enrich_missing_search_track_artwork(
    data: &RequestContext,
    mut tracks: Vec<NcmTrackSummary>,
) -> Vec<NcmTrackSummary> {
    let ids = missing_artwork_song_ids(&tracks);
    if ids.is_empty() {
        return tracks;
    }

    let mut detail_query = NcmQuery::new().param(
        "ids",
        &ids.iter()
            .map(|id| id.local())
            .collect::<Vec<_>>()
            .join(","),
    );
    inject_active_ncm_cookie(data, &mut detail_query);

    match data.client.song_detail(&detail_query).await {
        Ok(response) => {
            let details = read_song_detail_tracks(&response.body);
            merge_missing_search_track_artwork(&mut tracks, &details);
        }
        Err(err) => {
            log::warn!(
                "NCM search cover fallback for {} tracks -> ERROR: {}",
                ids.len(),
                err
            );
        }
    }

    tracks
}

fn missing_artwork_song_ids(tracks: &[NcmTrackSummary]) -> Vec<crate::TrackId> {
    let mut ids = Vec::new();
    for track in tracks {
        if track.artwork_url.is_some() || ids.contains(&track.song_id) {
            continue;
        }
        ids.push(track.song_id);
    }
    ids
}

pub(crate) fn merge_missing_search_track_artwork(
    tracks: &mut [NcmTrackSummary],
    details: &[NcmTrackSummary],
) {
    for track in tracks
        .iter_mut()
        .filter(|track| track.artwork_url.is_none())
    {
        let Some(detail) = details
            .iter()
            .find(|detail| detail.song_id == track.song_id && detail.artwork_url.is_some())
        else {
            continue;
        };
        track.artwork_url = detail.artwork_url.clone();
    }
}

pub(super) async fn search_ncm_playlists(
    data: &RequestContext,
    body: SearchTracksRequest,
) -> Result<Vec<NcmPlaylistSummary>, AppError> {
    let request = body;
    let keywords = request.keywords.trim();
    if keywords.is_empty() {
        return invalid("NCM search keywords must not be empty");
    }

    let mut query = NcmQuery::new()
        .param("keywords", keywords)
        .param("type", "1000");
    if let Some(limit) = request.limit.filter(|value| *value > 0) {
        query = query.param("limit", &limit.to_string());
    }
    if let Some(offset) = request.offset.filter(|value| *value >= 0) {
        query = query.param("offset", &offset.to_string());
    }
    inject_active_ncm_cookie(data, &mut query);

    match data.client.search(&query).await {
        Ok(response) => Ok(read_search_playlists(&response.body)),
        Err(err) => ncm_error(err),
    }
}

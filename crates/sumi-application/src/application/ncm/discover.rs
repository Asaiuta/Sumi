use super::{
    discover_initial_param, inject_active_ncm_cookie, invalid, ncm_error,
    read_discover_album_cards, read_discover_artist_cards, read_discover_playlist_cards,
    read_discover_playlist_categories, read_discover_toplists, read_page_has_more,
    read_top_song_tracks, types::*, AppError, RequestContext,
};
use sumi_ncm_api::NcmQuery;

pub(super) async fn list_ncm_discover_playlists(
    data: &RequestContext,
    body: DiscoverPlaylistsRequest,
) -> Result<DiscoverPage, AppError> {
    let request = body;
    let kind = request
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("normal");
    if kind != "normal" && kind != "hq" {
        return invalid("NCM discover playlist kind must be normal or hq");
    }

    let cat = request
        .cat
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("全部歌单");
    let limit = request.limit.filter(|value| *value > 0).unwrap_or(50);
    let offset = request.offset.filter(|value| *value >= 0).unwrap_or(0);
    let mut query = NcmQuery::new()
        .param("cat", cat)
        .param("limit", &limit.to_string());
    if kind == "hq" {
        if let Some(before) = request.before.filter(|value| *value > 0) {
            query = query.param("before", &before.to_string());
        }
    } else {
        query = query
            .param("order", "hot")
            .param("offset", &offset.to_string());
    }
    inject_active_ncm_cookie(data, &mut query);

    let result = if kind == "hq" {
        data.client.top_playlist_highquality(&query).await
    } else {
        data.client.top_playlist(&query).await
    };

    match result {
        Ok(response) => {
            let items = read_discover_playlist_cards(&response.body);
            let has_more = read_page_has_more(&response.body, limit, offset, items.len());
            Ok(DiscoverPage { items, has_more })
        }
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_discover_albums(
    data: &RequestContext,
    body: DiscoverAlbumsRequest,
) -> Result<DiscoverPage, AppError> {
    let request = body;
    let area = request
        .area
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("ALL");
    let limit = request.limit.filter(|value| *value > 0).unwrap_or(50);
    let offset = request.offset.filter(|value| *value >= 0).unwrap_or(0);
    let mut query = NcmQuery::new()
        .param("area", area)
        .param("limit", &limit.to_string())
        .param("offset", &offset.to_string());
    inject_active_ncm_cookie(data, &mut query);

    match data.client.album_new(&query).await {
        Ok(response) => {
            let items = read_discover_album_cards(&response.body);
            let has_more = read_page_has_more(&response.body, limit, offset, items.len());
            Ok(DiscoverPage { items, has_more })
        }
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_discover_artists(
    data: &RequestContext,
    body: DiscoverArtistsRequest,
) -> Result<Vec<NcmDiscoverCard>, AppError> {
    let request = body;
    let limit = request.limit.filter(|value| *value > 0).unwrap_or(50);
    let offset = request.offset.filter(|value| *value >= 0).unwrap_or(0);
    let mut query = NcmQuery::new()
        .param("type", &request.artist_type.unwrap_or(-1).to_string())
        .param("area", &request.area.unwrap_or(-1).to_string())
        .param("limit", &limit.to_string())
        .param("offset", &offset.to_string());
    if let Some(initial) = request.initial.as_ref().and_then(discover_initial_param) {
        query = query.param("initial", &initial);
    }
    inject_active_ncm_cookie(data, &mut query);

    match data.client.artist_list(&query).await {
        Ok(response) => Ok(read_discover_artist_cards(&response.body)),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_discover_toplists(
    data: &RequestContext,
) -> Result<Vec<NcmDiscoverToplist>, AppError> {
    let mut query = NcmQuery::new();
    inject_active_ncm_cookie(data, &mut query);

    match data.client.toplist_detail(&query).await {
        Ok(response) => Ok(read_discover_toplists(&response.body)),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn list_ncm_discover_songs(
    data: &RequestContext,
    body: DiscoverSongsRequest,
) -> Result<Vec<NcmTrackSummary>, AppError> {
    let song_type = body.song_type.unwrap_or(0);
    if !matches!(song_type, 0 | 7 | 96 | 16 | 8) {
        return invalid("NCM discover song type is invalid");
    }

    let mut query = NcmQuery::new().param("type", &song_type.to_string());
    inject_active_ncm_cookie(data, &mut query);

    match data.client.top_song(&query).await {
        Ok(response) => Ok(read_top_song_tracks(&response.body)),
        Err(err) => ncm_error(err),
    }
}

pub(super) async fn get_ncm_discover_playlist_categories(
    data: &RequestContext,
) -> Result<NcmDiscoverPlaylistCategories, AppError> {
    let mut cat_query = NcmQuery::new();
    let mut hq_query = NcmQuery::new();
    inject_active_ncm_cookie(data, &mut cat_query);
    inject_active_ncm_cookie(data, &mut hq_query);

    let (cat_result, hq_result) = tokio::join!(
        data.client.playlist_catlist(&cat_query),
        data.client.playlist_highquality_tags(&hq_query)
    );

    let cat_response = match cat_result {
        Ok(response) => response,
        Err(err) => return ncm_error(err),
    };
    let hq_body = match hq_result {
        Ok(response) => response.body,
        Err(err) => {
            log::warn!("NCM discover highquality tags failed: {}", err);
            serde_json::json!({})
        }
    };

    Ok(read_discover_playlist_categories(
        &cat_response.body,
        &hq_body,
    ))
}

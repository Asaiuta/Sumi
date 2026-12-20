//! Anonymous Kugou search and collection requests.
use crate::{
    ApiError,
    gateway::{self, GatewayRequest},
    sign_params_key, validate_business_status,
};
use reqwest::{Client, Method};
use serde_json::{Value, json};
use sumi_provider_http as http;

pub const MOBILE_SEARCH_ENDPOINT: &str = "http://mobilecdn.kugou.com/api/v3/search/song";
pub const LEGACY_SEARCH_ENDPOINT: &str = "https://songsearch.kugou.com/song_search_v2";
pub const GATEWAY_ENDPOINT: &str = gateway::ENDPOINT;
const OPENAPI_ENDPOINT: &str = "https://openapi.kugou.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionKind {
    Album,
    Artist,
    Playlist,
}

/// `None` indicates transport failure, HTTP 404 or 5xx. A valid empty page is `Some`.
pub async fn search_mobile(
    client: &Client,
    endpoint: &str,
    keywords: &str,
    page: u32,
    page_size: usize,
) -> Result<Option<Value>, ApiError> {
    let page = page.to_string();
    let page_size = page_size.to_string();
    let Ok(response) = client
        .get(endpoint)
        .query(&[
            ("keyword", keywords),
            ("page", page.as_str()),
            ("pagesize", page_size.as_str()),
            ("format", "json"),
            ("showtype", "1"),
        ])
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
    else {
        return Ok(None);
    };
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status.is_server_error() {
        return Ok(None);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(ApiError::Unauthorized(format!(
            "Kugou returned HTTP {status}"
        )));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(ApiError::RateLimited("Kugou returned HTTP 429".into()));
    }
    if !status.is_success() {
        return Err(ApiError::Upstream(format!("Kugou returned HTTP {status}")));
    }
    let payload = http::decode_json(response, "Kugou mobile search").await?;
    validate_business_status(&payload)?;
    Ok(Some(payload))
}

pub async fn search_legacy(
    client: &Client,
    endpoint: &str,
    keywords: &str,
    page: u32,
    page_size: usize,
) -> Result<Value, ApiError> {
    let page = page.to_string();
    let page_size = page_size.to_string();
    let response = client
        .get(endpoint)
        .query(&[
            ("keyword", keywords),
            ("page", page.as_str()),
            ("pagesize", page_size.as_str()),
            ("userid", "0"),
            ("clientver", ""),
            ("platform", "WebFilter"),
            ("filter", "2"),
            ("iscorrection", "1"),
            ("privilege_filter", "0"),
            ("area_code", "1"),
        ])
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|error| ApiError::Upstream(format!("Kugou legacy search failed: {error}")))?;
    let payload: Value = http::decode_json(response, "Kugou legacy search").await?;
    validate_business_status(&payload)?;
    Ok(payload)
}

pub async fn search_collection(
    client: &Client,
    gateway: &str,
    keywords: &str,
    kind: CollectionKind,
    page: u32,
    page_size: usize,
) -> Result<Value, ApiError> {
    let path = match kind {
        CollectionKind::Album => "/v1/search/album",
        CollectionKind::Artist => "/v1/search/author",
        CollectionKind::Playlist => "/v1/search/special",
    };
    let mut gateway_request = GatewayRequest::new(
        Method::GET,
        format!("{}{path}", gateway.trim_end_matches('/')),
    )?;
    gateway_request.router = Some("complexsearch.kugou.com");
    gateway_request.query.extend([
        ("keyword".into(), keywords.to_owned()),
        ("page".into(), page.to_string()),
        ("pagesize".into(), page_size.to_string()),
        ("platform".into(), "AndroidFilter".into()),
        ("iscorrection".into(), "1".into()),
    ]);
    if kind == CollectionKind::Album {
        gateway_request.query.extend([
            ("albumhide".into(), "0".into()),
            ("nocollect".into(), "0".into()),
        ]);
    }
    gateway_request.send(client).await
}

/// Raw rows and provider fields; total may be a string or number.
pub struct CollectionPage {
    pub metadata: Value,
    pub rows: Vec<Value>,
    pub total: Option<Value>,
}

fn take_rows(data: &mut Value, field: &str, error: &str) -> Result<Vec<Value>, ApiError> {
    data.get_mut(field)
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .ok_or_else(|| ApiError::Upstream(error.into()))
}

pub async fn album_tracks(
    client: &Client,
    id: &str,
    page: u32,
    page_size: usize,
) -> Result<CollectionPage, ApiError> {
    let mut detail_request =
        GatewayRequest::new(Method::POST, format!("{}/kmr/v2/albums", gateway::ENDPOINT))?;
    detail_request.body = Some(json!({
        "data": [{"album_id": id}],
        "fields": "album_id,album_name,publish_date,sizable_cover,intro,authors,author_name"
    }));
    detail_request.router = Some("openapi.kugou.com");
    detail_request.kg_tid = Some("255");
    let mut detail = detail_request.send(client).await?;
    let metadata = detail
        .pointer_mut("/data/0")
        .map(Value::take)
        .ok_or_else(|| ApiError::Upstream("Kugou album response is missing metadata".into()))?;
    verify_kugou_id(metadata.get("album_id"), id)?;
    let page = page.to_string();
    let page_size = page_size.to_string();
    let mut songs_request = GatewayRequest::new(
        Method::POST,
        format!("{}/v1/album_audio/lite", gateway::ENDPOINT),
    )?;
    songs_request.body =
        Some(json!({"album_id": id, "is_buy": "", "page": page, "pagesize": page_size}));
    songs_request.router = Some("openapi.kugou.com");
    songs_request.kg_tid = Some("255");
    let mut song_data = songs_request.send(client).await?;
    let mut data = song_data
        .get_mut("data")
        .map(Value::take)
        .ok_or_else(|| ApiError::Upstream("Kugou album response is missing data".into()))?;
    let total = data
        .get_mut("total")
        .or_else(|| song_data.get_mut("total"))
        .map(Value::take);
    let rows = match data {
        Value::Array(rows) => rows,
        _ => take_rows(&mut data, "songs", "Kugou album response is missing songs")?,
    };
    Ok(CollectionPage {
        metadata,
        rows,
        total,
    })
}

pub async fn artist_tracks(
    client: &Client,
    id: &str,
    page: u32,
    page_size: usize,
) -> Result<CollectionPage, ApiError> {
    let mut detail_request =
        GatewayRequest::new(Method::POST, format!("{}/kmr/v3/author", gateway::ENDPOINT))?;
    detail_request.body = Some(json!({"author_id": id}));
    detail_request.router = Some("openapi.kugou.com");
    detail_request.kg_tid = Some("36");
    let mut detail = detail_request.send(client).await?;
    let metadata = detail
        .get_mut("data")
        .map(Value::take)
        .ok_or_else(|| ApiError::Upstream("Kugou artist response is missing metadata".into()))?;
    verify_kugou_id(metadata.get("author_id"), id)?;
    let mut songs_request = GatewayRequest::new(
        Method::POST,
        format!("{OPENAPI_ENDPOINT}/kmr/v1/audio_group/author"),
    )?;
    let client_time = songs_request.client_time();
    songs_request.body = Some(json!({
        "author_id": id,
        "pagesize": page_size,
        "page": page,
        "sort": 1,
        "area_code": "all",
        "clienttime": client_time,
        "key": sign_params_key(client_time),
    }));
    songs_request.router = Some("openapi.kugou.com");
    songs_request.kg_tid = Some("220");
    let mut songs = songs_request.send(client).await?;
    let rows = take_rows(&mut songs, "data", "Kugou artist response is missing songs")?;
    Ok(CollectionPage {
        metadata,
        rows,
        total: songs.get_mut("total").map(Value::take),
    })
}

pub async fn artist_albums(
    client: &Client,
    id: &str,
    page: u32,
    page_size: usize,
) -> Result<CollectionPage, ApiError> {
    let mut albums_request = GatewayRequest::new(
        Method::POST,
        format!("{}/kmr/v1/author/albums", gateway::ENDPOINT),
    )?;
    albums_request.body = Some(json!({
        "author_id": id,
        "pagesize": page_size,
        "page": page,
        "sort": 3,
        "category": 1,
        "area_code": "all",
    }));
    albums_request.router = Some("openapi.kugou.com");
    albums_request.kg_tid = Some("36");
    let mut data = albums_request.send(client).await?;
    let rows = take_rows(
        &mut data,
        "data",
        "Kugou artist albums response is missing data",
    )?;
    Ok(CollectionPage {
        metadata: Value::Null,
        rows,
        total: data.get_mut("total").map(Value::take),
    })
}

pub async fn playlist(
    client: &Client,
    id: &str,
    begin: usize,
    page_size: usize,
) -> Result<CollectionPage, ApiError> {
    let mut playlist_request = GatewayRequest::new(
        Method::GET,
        format!(
            "{}/pubsongs/v2/get_other_list_file_nofilt",
            gateway::ENDPOINT
        ),
    )?;
    playlist_request.query.extend(
        [
            ("global_collection_id", id.to_owned()),
            ("begin_idx", begin.to_string()),
            ("pagesize", page_size.to_string()),
            ("area_code", "1".to_owned()),
            ("plat", "1".to_owned()),
            ("type", "1".to_owned()),
            ("mode", "1".to_owned()),
            ("personal_switch", "1".to_owned()),
        ]
        .map(|(key, value)| (key.to_owned(), value)),
    );
    let mut data = playlist_request.send(client).await?;
    let response = data
        .get_mut("data")
        .ok_or_else(|| ApiError::Upstream("Kugou playlist response is missing data".into()))?;
    let rows = take_rows(
        response,
        "songs",
        "Kugou playlist response is missing songs",
    )?;
    Ok(CollectionPage {
        metadata: response
            .get_mut("list_info")
            .map(Value::take)
            .unwrap_or(Value::Null),
        rows,
        total: response.get_mut("count").map(Value::take),
    })
}

fn read_text_or_number(value: Option<&Value>) -> Option<String> {
    value.and_then(|value| {
        value
            .as_str()
            .map(str::to_owned)
            .or_else(|| value.as_u64().map(|number| number.to_string()))
    })
}

fn verify_kugou_id(actual: Option<&Value>, expected: &str) -> Result<(), ApiError> {
    if read_text_or_number(actual)
        .as_deref()
        .is_some_and(|actual| actual != expected)
    {
        return Err(ApiError::Upstream(
            "Kugou collection identity differs from request".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kugou_collection_identity_mismatch_is_rejected() {
        assert!(verify_kugou_id(Some(&json!(9)), "8").is_err());
        assert!(verify_kugou_id(Some(&json!(8)), "8").is_ok());
    }
}

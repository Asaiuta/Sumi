//! Anonymous QQ Music collection requests and response envelopes.
use crate::{ApiError, LITE_ENDPOINT, lite_request};
use reqwest::Client;
use serde_json::{Value, json};
use sumi_provider_http as http;

const PLAYLIST_ENDPOINT: &str = "https://c.y.qq.com/qzone/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg";

/// Unwrapped collection fields and the original rows, before application mapping.
pub struct Collection {
    pub metadata: Value,
    pub rows: Vec<Value>,
}

fn collection(mut metadata: Value, field: &str, name: &str) -> Result<Collection, ApiError> {
    let rows = metadata
        .get_mut(field)
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .ok_or_else(|| ApiError::Upstream(format!("QQ {name} response is missing {field}")))?;
    Ok(Collection { metadata, rows })
}

pub async fn album_tracks(
    client: &Client,
    id: &str,
    begin: usize,
    page_size: usize,
) -> Result<Collection, ApiError> {
    let data = lite_request(
        client,
        LITE_ENDPOINT,
        "music.musichallAlbum.AlbumSongList",
        "GetAlbumSongList",
        json!({
            "albumMid": id,
            "albumID": 0,
            "begin": begin,
            "num": page_size,
            "order": 2,
        }),
    )
    .await?;
    collection(data, "songList", "album")
}

pub async fn artist_tracks(
    client: &Client,
    id: &str,
    begin: usize,
    page_size: usize,
) -> Result<Collection, ApiError> {
    let data = lite_request(
        client,
        LITE_ENDPOINT,
        "musichall.song_list_server",
        "GetSingerSongList",
        json!({
            "singerMid": id,
            "order": 1,
            "begin": begin,
            "num": page_size,
        }),
    )
    .await?;
    collection(data, "songList", "artist")
}

pub async fn artist_albums(
    client: &Client,
    id: &str,
    begin: usize,
    page_size: usize,
) -> Result<Collection, ApiError> {
    let data = lite_request(
        client,
        LITE_ENDPOINT,
        "music.web_singer_info_svr",
        "get_singer_album",
        json!({
            "singermid": id,
            "order": "time",
            "begin": begin,
            "num": page_size,
            "exstatus": 1,
        }),
    )
    .await?;
    collection(data, "list", "artist albums")
}

pub async fn playlist(client: &Client, id: &str) -> Result<Collection, ApiError> {
    let response = client
        .get(PLAYLIST_ENDPOINT)
        .query(&[
            ("type", "1"),
            ("json", "1"),
            ("utf8", "1"),
            ("onlysonglist", "0"),
            ("platform", "yqq"),
            ("needNewCode", "0"),
            ("disstid", id),
        ])
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|error| ApiError::Upstream(format!("QQ playlist request failed: {error}")))?;
    let text = http::decode_text(response, "QQ playlist").await?;
    parse_playlist(&text, id)
}

/// The playlist endpoint may return either plain JSON or a JSONP callback.
pub fn parse_playlist(text: &str, id: &str) -> Result<Collection, ApiError> {
    let text = text.trim();
    let text = text.strip_prefix("jsonCallback(").unwrap_or(text);
    let text = text
        .strip_suffix(");")
        .or_else(|| text.strip_suffix(')'))
        .unwrap_or(text);
    let mut payload: Value = serde_json::from_str(text.trim())
        .map_err(|error| ApiError::Upstream(format!("Invalid QQ playlist response: {error}")))?;
    let cd = payload
        .pointer_mut("/cdlist/0")
        .ok_or_else(|| ApiError::Upstream("QQ playlist response is missing cdlist".into()))?;
    let actual = cd.get("disstid").and_then(|value| match value {
        Value::String(value) => Some(value.clone()),
        _ => value.as_u64().map(|number| number.to_string()),
    });
    if actual.as_deref() != Some(id) {
        return Err(ApiError::Upstream(
            "QQ playlist identity differs from request".into(),
        ));
    }
    collection(cd.take(), "songlist", "playlist")
}

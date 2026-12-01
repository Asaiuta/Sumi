use super::{
    collections::ParsedCollectionPage,
    parsers::{
        kugou_cover, qq_album_cover, read_count, read_kugou_playlist_track,
        read_kugou_resource_track, read_qq_playlist_track, read_qq_track, secure_url,
    },
};
use super::{
    types::CollectionReference, CatalogCollection, CatalogEntry, CatalogError, CollectionId,
    CollectionKind, CollectionPageRequest, CollectionSection, Provider,
};
use crate::application::{
    providers::{
        http,
        kugou::{
            self,
            gateway::{self, GatewayRequest},
        },
        qq,
    },
    AppError,
};
use reqwest::{Client, Method};
use serde_json::{json, Value};

const QQ_PLAYLIST_ENDPOINT: &str =
    "https://c.y.qq.com/qzone/fcg-bin/fcg_ucc_getcdinfo_byids_cp.fcg";
const KUGOU_OPENAPI_ENDPOINT: &str = "https://openapi.kugou.com";

pub(super) async fn fetch_page(
    client: &Client,
    request: CollectionPageRequest,
) -> Result<super::CatalogCollectionPage, AppError> {
    let parsed = match request.query().collection().provider() {
        Provider::Ncm => {
            return Err(AppError::InvalidInput(
                "NCM collection details must use the NCM application adapter".into(),
            ));
        }
        Provider::Qq => fetch_qq_page(client, &request).await?,
        Provider::Kugou => fetch_kugou_page(client, &request).await?,
    };
    request.finish(parsed).map_err(catalog_error)
}

async fn fetch_qq_page(
    client: &Client,
    request: &CollectionPageRequest,
) -> Result<ParsedCollectionPage, AppError> {
    let collection = request.query().collection();
    match (collection.kind(), request.query().section()) {
        (CollectionKind::Album, CollectionSection::Tracks) => {
            fetch_qq_album(client, request, collection).await
        }
        (CollectionKind::Artist, CollectionSection::Tracks) => {
            fetch_qq_artist_tracks(client, request, collection).await
        }
        (CollectionKind::Artist, CollectionSection::Albums) => {
            fetch_qq_artist_albums(client, request, collection).await
        }
        (CollectionKind::Playlist, CollectionSection::Tracks) => {
            fetch_qq_playlist(client, request, collection).await
        }
        _ => Err(AppError::InvalidInput(
            "QQ collection section is not supported".into(),
        )),
    }
}

async fn fetch_qq_album(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let begin = collection_offset(request)?;
    let data = qq::lite_request(
        client,
        qq::LITE_ENDPOINT,
        "music.musichallAlbum.AlbumSongList",
        "GetAlbumSongList",
        json!({
            "albumMid": collection.native_id(),
            "albumID": 0,
            "begin": begin,
            "num": request.query().page_size(),
            "order": 2,
        }),
    )
    .await?;
    let rows = data
        .get("songList")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("QQ album response is missing songList".into()))?;
    let raw_count = rows.len();
    if raw_count > request.query().page_size() {
        return Err(AppError::Upstream(
            "QQ album page exceeds the local limit".into(),
        ));
    }
    let entries = rows
        .iter()
        .map(|row| row.get("songInfo").unwrap_or(row))
        .filter_map(read_qq_track)
        .map(CatalogEntry::Track)
        .collect::<Vec<_>>();
    let total = read_count(data.get("totalNum"));
    let header = qq_collection_header(
        collection,
        first_text(&data, &["albumName", "name"]),
        first_text(&data, &["singerName", "singer"]),
        first_text(&data, &["albumPic", "picUrl"]),
        total,
    );
    let rejected_count = raw_count.saturating_sub(entries.len());
    Ok(ParsedCollectionPage::new(
        header,
        first_text(&data, &["desc", "description"]),
        entries,
        raw_count,
        rejected_count,
        total,
    ))
}

async fn fetch_qq_artist_tracks(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let begin = collection_offset(request)?;
    let data = qq::lite_request(
        client,
        qq::LITE_ENDPOINT,
        "musichall.song_list_server",
        "GetSingerSongList",
        json!({
            "singerMid": collection.native_id(),
            "order": 1,
            "begin": begin,
            "num": request.query().page_size(),
        }),
    )
    .await?;
    let rows = data
        .get("songList")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("QQ artist response is missing songList".into()))?;
    if rows.len() > request.query().page_size() {
        return Err(AppError::Upstream(
            "QQ artist page exceeds the local limit".into(),
        ));
    }
    let entries = rows
        .iter()
        .map(|row| row.get("songInfo").unwrap_or(row))
        .filter_map(read_qq_track)
        .map(CatalogEntry::Track)
        .collect::<Vec<_>>();
    let total = read_count(data.get("totalNum"));
    let title = first_text(&data, &["singerName", "name"]);
    let rejected_count = rows.len().saturating_sub(entries.len());
    Ok(ParsedCollectionPage::new(
        qq_collection_header(collection, title, None, None, total),
        None,
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}

async fn fetch_qq_artist_albums(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let begin = collection_offset(request)?;
    let data = qq::lite_request(
        client,
        qq::LITE_ENDPOINT,
        "music.web_singer_info_svr",
        "get_singer_album",
        json!({
            "singermid": collection.native_id(),
            "order": "time",
            "begin": begin,
            "num": request.query().page_size(),
            "exstatus": 1,
        }),
    )
    .await?;
    let rows = data
        .get("list")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("QQ artist albums response is missing list".into()))?;
    if rows.len() > request.query().page_size() {
        return Err(AppError::Upstream(
            "QQ artist album page exceeds the local limit".into(),
        ));
    }
    let entries = rows
        .iter()
        .filter_map(|row| {
            let native_id = first_text(row, &["album_mid", "albumMid"])?;
            let id = CollectionId::new(Provider::Qq, CollectionKind::Album, native_id).ok()?;
            let artwork_url = qq_artist_album_cover(row, id.native_id());
            Some(CatalogEntry::Collection(CatalogCollection {
                id,
                title: first_text(row, &["album_name", "albumName"]).unwrap_or_default(),
                related_artists: vec![CollectionReference {
                    id: Some(collection.clone()),
                    name: first_text(row, &["singer_name", "singerName"]).unwrap_or_default(),
                }],
                artwork_url: Some(artwork_url),
                track_count: read_count(row.get("song_count").or_else(|| row.get("songCount"))),
                album_count: None,
            }))
        })
        .collect::<Vec<_>>();
    let total = read_count(data.get("total"));
    let rejected_count = rows.len().saturating_sub(entries.len());
    Ok(ParsedCollectionPage::new(
        None,
        None,
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}

fn qq_artist_album_cover(row: &Value, album_mid: &str) -> String {
    first_text(row, &["pic", "album_pic"])
        .map(secure_url)
        .unwrap_or_else(|| qq_album_cover(album_mid))
}

async fn fetch_qq_playlist(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let response = client
        .get(QQ_PLAYLIST_ENDPOINT)
        .query(&[
            ("type", "1"),
            ("json", "1"),
            ("utf8", "1"),
            ("onlysonglist", "0"),
            ("platform", "yqq"),
            ("needNewCode", "0"),
            ("disstid", collection.native_id()),
        ])
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ playlist request failed: {error}")))?;
    let text = http::decode_text(response, "QQ playlist").await?;
    let payload = parse_qq_jsonp(&text)?;
    let cd = payload
        .pointer("/cdlist/0")
        .ok_or_else(|| AppError::Upstream("QQ playlist response is missing cdlist".into()))?;
    if read_text_or_number(cd.get("disstid")).as_deref() != Some(collection.native_id()) {
        return Err(AppError::Upstream(
            "QQ playlist identity differs from request".into(),
        ));
    }
    let rows = cd
        .get("songlist")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("QQ playlist response is missing songlist".into()))?;
    let total = read_count(cd.get("songnum")).or(Some(rows.len() as u64));
    let begin = collection_offset(request)?;
    let start = begin.min(rows.len());
    let end = start + request.query().page_size().min(rows.len() - start);
    let slice = &rows[start..end];
    let raw_count = slice.len();
    let entries = slice
        .iter()
        .filter_map(read_qq_playlist_track)
        .map(CatalogEntry::Track)
        .collect::<Vec<_>>();
    let rejected_count = raw_count - entries.len();
    let header = qq_collection_header(
        collection,
        first_text(cd, &["dissname"]),
        first_text(cd, &["nickname"]),
        first_text(cd, &["logo"]),
        total,
    );
    Ok(ParsedCollectionPage::new(
        header,
        first_text(cd, &["desc"]),
        entries,
        raw_count,
        rejected_count,
        total,
    ))
}

async fn fetch_kugou_page(
    client: &Client,
    request: &CollectionPageRequest,
) -> Result<ParsedCollectionPage, AppError> {
    let collection = request.query().collection();
    match (collection.kind(), request.query().section()) {
        (CollectionKind::Album, CollectionSection::Tracks) => {
            fetch_kugou_album(client, request, collection).await
        }
        (CollectionKind::Artist, CollectionSection::Tracks) => {
            fetch_kugou_artist_tracks(client, request, collection).await
        }
        (CollectionKind::Artist, CollectionSection::Albums) => {
            fetch_kugou_artist_albums(client, request, collection).await
        }
        (CollectionKind::Playlist, CollectionSection::Tracks) => {
            fetch_kugou_playlist(client, request, collection).await
        }
        _ => Err(AppError::InvalidInput(
            "Kugou collection section is not supported".into(),
        )),
    }
}

async fn fetch_kugou_album(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let id = collection.native_id();
    let mut detail_request =
        GatewayRequest::new(Method::POST, format!("{}/kmr/v2/albums", gateway::ENDPOINT))?;
    detail_request.body = Some(json!({
        "data": [{"album_id": id}],
        "fields": "album_id,album_name,publish_date,sizable_cover,intro,authors,author_name"
    }));
    detail_request.router = Some("openapi.kugou.com");
    detail_request.kg_tid = Some("255");
    let detail = detail_request.send(client).await?;
    let metadata = detail
        .pointer("/data/0")
        .ok_or_else(|| AppError::Upstream("Kugou album response is missing metadata".into()))?;
    verify_kugou_id(metadata.get("album_id"), id)?;
    let page = request.page().to_string();
    let page_size = request.query().page_size().to_string();
    let mut songs_request = GatewayRequest::new(
        Method::POST,
        format!("{}/v1/album_audio/lite", gateway::ENDPOINT),
    )?;
    songs_request.body =
        Some(json!({"album_id": id, "is_buy": "", "page": page, "pagesize": page_size}));
    songs_request.router = Some("openapi.kugou.com");
    songs_request.kg_tid = Some("255");
    let song_data = songs_request.send(client).await?;
    let (rows, total) = kugou_songs(&song_data)?;
    let entries = rows
        .iter()
        .filter_map(|row| read_kugou_resource_track(row, Some(metadata), None))
        .map(CatalogEntry::Track)
        .collect::<Vec<_>>();
    let header = kugou_collection_header(
        collection,
        first_text(metadata, &["album_name"]),
        first_text(metadata, &["author_name"]),
        first_text(metadata, &["sizable_cover"]),
        total,
    );
    let rejected_count = rows.len().saturating_sub(entries.len());
    Ok(ParsedCollectionPage::new(
        header,
        first_text(metadata, &["intro"]),
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}

async fn fetch_kugou_artist_tracks(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let id = collection.native_id();
    let mut detail_request =
        GatewayRequest::new(Method::POST, format!("{}/kmr/v3/author", gateway::ENDPOINT))?;
    detail_request.body = Some(json!({"author_id": id}));
    detail_request.router = Some("openapi.kugou.com");
    detail_request.kg_tid = Some("36");
    let detail = detail_request.send(client).await?;
    let metadata = detail
        .get("data")
        .ok_or_else(|| AppError::Upstream("Kugou artist response is missing metadata".into()))?;
    verify_kugou_id(metadata.get("author_id"), id)?;
    let mut songs_request = GatewayRequest::new(
        Method::POST,
        format!("{KUGOU_OPENAPI_ENDPOINT}/kmr/v1/audio_group/author"),
    )?;
    let client_time = songs_request.client_time();
    songs_request.body = Some(json!({
        "author_id": id,
        "pagesize": request.query().page_size(),
        "page": request.page(),
        "sort": 1,
        "area_code": "all",
        "clienttime": client_time,
        "key": kugou::sign_params_key(client_time),
    }));
    songs_request.router = Some("openapi.kugou.com");
    songs_request.kg_tid = Some("220");
    let songs = songs_request.send(client).await?;
    let rows = songs
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("Kugou artist response is missing songs".into()))?;
    if rows.len() > request.query().page_size() {
        return Err(AppError::Upstream(
            "Kugou artist page exceeds the local limit".into(),
        ));
    }
    let entries = rows
        .iter()
        .filter_map(|row| read_kugou_resource_track(row, None, Some(id)))
        .map(CatalogEntry::Track)
        .collect::<Vec<_>>();
    let total = read_count(songs.get("total"));
    let rejected_count = rows.len().saturating_sub(entries.len());
    let header = kugou_collection_header(
        collection,
        first_text(metadata, &["author_name"]),
        None,
        first_text(metadata, &["sizable_avatar"]),
        total,
    );
    Ok(ParsedCollectionPage::new(
        header,
        first_text(metadata, &["intro"]),
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}

async fn fetch_kugou_artist_albums(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let mut albums_request = GatewayRequest::new(
        Method::POST,
        format!("{}/kmr/v1/author/albums", gateway::ENDPOINT),
    )?;
    albums_request.body = Some(json!({
        "author_id": collection.native_id(),
        "pagesize": request.query().page_size(),
        "page": request.page(),
        "sort": 3,
        "category": 1,
        "area_code": "all",
    }));
    albums_request.router = Some("openapi.kugou.com");
    albums_request.kg_tid = Some("36");
    let data = albums_request.send(client).await?;
    let rows = data
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("Kugou artist albums response is missing data".into()))?;
    if rows.len() > request.query().page_size() {
        return Err(AppError::Upstream(
            "Kugou artist album page exceeds the local limit".into(),
        ));
    }
    let entries = rows
        .iter()
        .filter_map(|row| {
            let id = read_text_or_number(row.get("album_id"))?;
            let id = CollectionId::new(Provider::Kugou, CollectionKind::Album, id).ok()?;
            Some(CatalogEntry::Collection(CatalogCollection {
                id,
                title: first_text(row, &["album_name"]).unwrap_or_default(),
                related_artists: vec![CollectionReference {
                    id: Some(collection.clone()),
                    name: first_text(row, &["author_name"]).unwrap_or_default(),
                }],
                artwork_url: first_text(row, &["sizable_cover"]).map(kugou_cover),
                track_count: read_count(row.get("song_count")),
                album_count: None,
            }))
        })
        .collect::<Vec<_>>();
    let total = read_count(data.get("total"));
    let rejected_count = rows.len().saturating_sub(entries.len());
    Ok(ParsedCollectionPage::new(
        None,
        None,
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}

async fn fetch_kugou_playlist(
    client: &Client,
    request: &CollectionPageRequest,
    collection: &CollectionId,
) -> Result<ParsedCollectionPage, AppError> {
    let begin = (request.page() - 1) * request.query().page_size() as u32;
    let mut playlist_request = GatewayRequest::new(
        Method::GET,
        format!(
            "{}/pubsongs/v2/get_other_list_file_nofilt",
            gateway::ENDPOINT
        ),
    )?;
    playlist_request.query.extend(
        [
            ("global_collection_id", collection.native_id().to_owned()),
            ("begin_idx", begin.to_string()),
            ("pagesize", request.query().page_size().to_string()),
            ("area_code", "1".to_owned()),
            ("plat", "1".to_owned()),
            ("type", "1".to_owned()),
            ("mode", "1".to_owned()),
            ("personal_switch", "1".to_owned()),
        ]
        .map(|(key, value)| (key.to_owned(), value)),
    );
    let data = playlist_request.send(client).await?;
    let response = data
        .get("data")
        .ok_or_else(|| AppError::Upstream("Kugou playlist response is missing data".into()))?;
    let info = response.get("list_info").unwrap_or(&Value::Null);
    let rows = response
        .get("songs")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("Kugou playlist response is missing songs".into()))?;
    if rows.len() > request.query().page_size() {
        return Err(AppError::Upstream(
            "Kugou playlist page exceeds the local limit".into(),
        ));
    }
    let entries = rows
        .iter()
        .filter_map(read_kugou_playlist_track)
        .map(CatalogEntry::Track)
        .collect::<Vec<_>>();
    let total = read_count(response.get("count"));
    let header = kugou_collection_header(
        collection,
        first_text(info, &["name"]),
        first_text(info, &["list_create_username"]),
        first_text(info, &["pic"]),
        total,
    );
    let rejected_count = rows.len().saturating_sub(entries.len());
    Ok(ParsedCollectionPage::new(
        header,
        first_text(info, &["intro"]),
        entries,
        rows.len(),
        rejected_count,
        total,
    ))
}

fn qq_collection_header(
    id: &CollectionId,
    title: Option<String>,
    artist: Option<String>,
    artwork: Option<String>,
    track_count: Option<u64>,
) -> Option<CatalogCollection> {
    let title = title.filter(|title| !title.trim().is_empty())?;
    Some(CatalogCollection {
        id: id.clone(),
        title,
        related_artists: artist
            .filter(|artist| !artist.trim().is_empty())
            .into_iter()
            .map(|name| CollectionReference { id: None, name })
            .collect(),
        artwork_url: artwork,
        track_count,
        album_count: None,
    })
}

fn kugou_collection_header(
    id: &CollectionId,
    title: Option<String>,
    artist: Option<String>,
    artwork: Option<String>,
    track_count: Option<u64>,
) -> Option<CatalogCollection> {
    let title = title.filter(|title| !title.trim().is_empty())?;
    Some(CatalogCollection {
        id: id.clone(),
        title,
        related_artists: artist
            .filter(|artist| !artist.trim().is_empty())
            .into_iter()
            .map(|name| CollectionReference { id: None, name })
            .collect(),
        artwork_url: artwork.map(kugou_cover),
        track_count,
        album_count: None,
    })
}

fn collection_offset(request: &CollectionPageRequest) -> Result<usize, AppError> {
    (request.page() as usize - 1)
        .checked_mul(request.query().page_size())
        .ok_or_else(|| AppError::InvalidInput("Collection page position overflowed".into()))
}

fn first_text(value: &Value, fields: &[&str]) -> Option<String> {
    fields.iter().find_map(|field| {
        value
            .get(*field)
            .and_then(Value::as_str)
            .map(super::parsers::normalize_provider_text)
            .filter(|text| !text.is_empty())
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

fn parse_qq_jsonp(text: &str) -> Result<Value, AppError> {
    let text = text.trim();
    let text = text.strip_prefix("jsonCallback(").unwrap_or(text);
    let text = text
        .strip_suffix(");")
        .or_else(|| text.strip_suffix(')'))
        .unwrap_or(text);
    serde_json::from_str(text.trim())
        .map_err(|error| AppError::Upstream(format!("Invalid QQ playlist response: {error}")))
}

fn kugou_songs(payload: &Value) -> Result<(&[Value], Option<u64>), AppError> {
    let data = payload
        .get("data")
        .ok_or_else(|| AppError::Upstream("Kugou album response is missing data".into()))?;
    let songs = data
        .get("songs")
        .and_then(Value::as_array)
        .or_else(|| data.as_array())
        .ok_or_else(|| AppError::Upstream("Kugou album response is missing songs".into()))?;
    let total = read_count(data.get("total").or_else(|| payload.get("total")));
    Ok((songs, total))
}

fn verify_kugou_id(actual: Option<&Value>, expected: &str) -> Result<(), AppError> {
    if read_text_or_number(actual)
        .as_deref()
        .is_some_and(|actual| actual != expected)
    {
        return Err(AppError::Upstream(
            "Kugou collection identity differs from request".into(),
        ));
    }
    Ok(())
}

fn catalog_error(error: CatalogError) -> AppError {
    match error {
        CatalogError::ContinuationMismatch => AppError::Conflict(error.to_string()),
        CatalogError::InvalidPageSize | CatalogError::EmptyKeywords => {
            AppError::InvalidInput(error.to_string())
        }
        _ => AppError::Upstream(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::parsers::normalize_provider_text;
    use super::*;
    use crate::track_metadata::ProviderTrackMetadata;
    use serde_json::json;

    #[test]
    fn qq_artist_album_cover_uses_provider_url_or_album_mid_fallback() {
        let album_mid = "002ycMir3MTfxh";
        assert_eq!(
            qq_artist_album_cover(&json!({}), album_mid),
            format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{album_mid}.jpg")
        );
        assert_eq!(
            qq_artist_album_cover(
                &json!({"album_pic": "http://img.example/cover.jpg"}),
                album_mid
            ),
            "https://img.example/cover.jpg"
        );
    }

    #[test]
    fn qq_jsonp_and_playlist_track_preserve_native_song_and_collection_ids() {
        let payload = parse_qq_jsonp(
            r#"jsonCallback({"code":0,"cdlist":[{"disstid":"12345","songlist":[{"songid":42,"songmid":"001qvvgF38HVc4","songname":"Song","albumname":"Album","albummid":"001abc","strMediaMid":"media-mid","singer":[{"name":"Artist","mid":"artist-mid"}],"size128":1000,"sizeflac":4000}]}]});"#,
        )
        .unwrap();
        let row = &payload["cdlist"][0]["songlist"][0];
        let track = read_qq_playlist_track(row).unwrap();
        assert_eq!(track.quality_label.as_deref(), Some("Lossless"));
        assert_eq!(
            track.id,
            crate::TrackId::from_parts("qq", "001qvvgF38HVc4").unwrap()
        );
        assert_eq!(track.title, "Song");
        assert_eq!(
            track
                .album
                .as_ref()
                .unwrap()
                .id
                .as_ref()
                .unwrap()
                .native_id(),
            "001abc"
        );
        assert_eq!(
            track.provider_metadata,
            ProviderTrackMetadata::Qq {
                numeric_song_id: Some("42".into()),
                media_mid: Some("media-mid".into()),
            }
        );
    }

    #[test]
    fn provider_detail_text_removes_markup_and_decodes_html_entities() {
        assert_eq!(
            normalize_provider_text("Eason&#9825;<br><b>A &amp; B</b> &nbsp; &#x1F3B5;"),
            "Eason♡ A & B 🎵"
        );
    }

    #[test]
    fn kugou_resource_track_preserves_field_precedence_and_quality_metadata() {
        let album_metadata = json!({
            "album_id": "metadata-album",
            "album_name": "Metadata Album",
            "sizable_cover": "http://images.example/metadata.jpg"
        });
        let track = read_kugou_resource_track(
            &json!({
                "base": {
                    "audio_id": 1,
                    "album_audio_id": 7,
                    "audio_name": "<b>Song</b> &amp; Title",
                    "album_id": 8
                },
                "audio_info": {
                    "hash": "0123456789abcdef0123456789abcdef",
                    "hash_320": "1123456789abcdef0123456789abcdef",
                    "hash_flac": "2123456789abcdef0123456789abcdef",
                    "hash_high": "3123456789abcdef0123456789abcdef",
                    "filesize": "1000",
                    "filesize_128": 1500,
                    "filesize_320": 2000,
                    "filesize_flac": 3000,
                    "filesize_high": 4000,
                    "timelength_128": "205500",
                    "timelength": 999
                },
                "album_info": {
                    "album_name": "Album &amp; Name",
                    "cover": "http://images.example/album.jpg"
                },
                "authors": [{"author_id": 9, "author_name": "Artist"}],
                "trans_param": {"union_cover": "http://images.example/union.jpg"}
            }),
            Some(&album_metadata),
            None,
        )
        .unwrap();

        assert_eq!(
            track.id,
            crate::TrackId::from_parts("kugou", "0123456789abcdef0123456789abcdef").unwrap()
        );
        assert_eq!(track.title, "Song & Title");
        assert_eq!(track.artists[0].name, "Artist");
        assert_eq!(track.artists[0].id.as_ref().unwrap().native_id(), "9");
        assert_eq!(track.album.as_ref().unwrap().name, "Album & Name");
        assert_eq!(
            track
                .album
                .as_ref()
                .unwrap()
                .id
                .as_ref()
                .unwrap()
                .native_id(),
            "8"
        );
        assert_eq!(
            track.artwork_url.as_deref(),
            Some("https://images.example/union.jpg")
        );
        assert_eq!(track.duration_secs, Some(205.5));
        assert_eq!(track.quality_label.as_deref(), Some("Hi-Res"));
        assert_eq!(
            track.provider_metadata,
            ProviderTrackMetadata::Kugou {
                album_audio_id: Some("7".into()),
                album_id: Some("8".into()),
                quality_hashes: vec![
                    crate::track_metadata::KugouQualityHash {
                        quality: crate::track_metadata::KugouQuality::K128,
                        hash: hex::decode("0123456789abcdef0123456789abcdef")
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    },
                    crate::track_metadata::KugouQualityHash {
                        quality: crate::track_metadata::KugouQuality::K320,
                        hash: hex::decode("1123456789abcdef0123456789abcdef")
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    },
                    crate::track_metadata::KugouQualityHash {
                        quality: crate::track_metadata::KugouQuality::Flac,
                        hash: hex::decode("2123456789abcdef0123456789abcdef")
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    },
                    crate::track_metadata::KugouQualityHash {
                        quality: crate::track_metadata::KugouQuality::Flac24,
                        hash: hex::decode("3123456789abcdef0123456789abcdef")
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    },
                ],
            }
        );

        let album_fallback = read_kugou_resource_track(
            &json!({
                "audio_info": {"hash": "0123456789abcdef0123456789abcdef"}
            }),
            Some(&album_metadata),
            None,
        )
        .unwrap();
        assert_eq!(
            album_fallback
                .album
                .as_ref()
                .unwrap()
                .id
                .as_ref()
                .unwrap()
                .native_id(),
            "metadata-album"
        );
        assert_eq!(
            album_fallback.album.as_ref().unwrap().name,
            "Metadata Album"
        );
        assert_eq!(
            album_fallback.artwork_url.as_deref(),
            Some("https://images.example/metadata.jpg")
        );
    }

    #[test]
    fn kugou_artist_fallback_only_applies_when_authors_are_missing() {
        let artist_track = |authors: Option<Value>| {
            let mut row = json!({
                "audio_name": "Song",
                "author_name": "Fallback Artist",
                "hash": "0123456789abcdef0123456789abcdef",
                "filesize": 1000
            });
            if let Some(authors) = authors {
                row["authors"] = authors;
            }
            read_kugou_resource_track(&row, None, Some("artist-id")).unwrap()
        };

        let fallback = artist_track(None);
        assert_eq!(fallback.artists.len(), 1);
        assert_eq!(
            fallback.artists[0].id.as_ref().unwrap().native_id(),
            "artist-id"
        );
        assert_eq!(fallback.artists[0].name, "Fallback Artist");

        let empty = artist_track(Some(json!([])));
        assert_eq!(empty.artists.len(), 1);
        assert_eq!(empty.artists[0].name, "Fallback Artist");

        let malformed = artist_track(Some(json!([{"author_id": "no-name"}])));
        assert!(malformed.artists.is_empty());

        let existing = artist_track(Some(json!([{
            "author_id": "original-id",
            "author_name": "Original Artist"
        }])));
        assert_eq!(existing.artists.len(), 1);
        assert_eq!(
            existing.artists[0].id.as_ref().unwrap().native_id(),
            "original-id"
        );
        assert_eq!(existing.artists[0].name, "Original Artist");

        let present_but_empty_alias = artist_track(Some(json!([{
            "author_id": null,
            "id": "shadow-id",
            "author_name": null,
            "name": "Shadow Artist"
        }])));
        assert!(present_but_empty_alias.artists.is_empty());
    }

    #[test]
    fn kugou_collection_identity_mismatch_is_rejected() {
        assert!(verify_kugou_id(Some(&json!(9)), "8").is_err());
        assert!(verify_kugou_id(Some(&json!(8)), "8").is_ok());
    }

    #[test]
    fn kugou_collection_header_normalizes_cover_templates() {
        let id =
            CollectionId::new(Provider::Kugou, CollectionKind::Playlist, "playlist-1").unwrap();
        let header = kugou_collection_header(
            &id,
            Some("Playlist".into()),
            None,
            Some("http://images.example/soft/collection/{size}/cover.jpg".into()),
            Some(54),
        )
        .unwrap();

        assert_eq!(
            header.artwork_url.as_deref(),
            Some("https://images.example/soft/collection/300/cover.jpg")
        );
    }
}

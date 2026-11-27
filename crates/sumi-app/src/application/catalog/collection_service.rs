use super::{
    collections::ParsedCollectionPage,
    parsers::{kugou_cover, qq_album_cover, secure_url},
    service,
};
use super::{
    types::CollectionReference, CatalogCollection, CatalogEntry, CatalogError, CollectionId,
    CollectionKind, CollectionPageRequest, CollectionSection, Provider,
};
use crate::application::{ncm::comments::providers, ncm::http, AppError};
use reqwest::{Client, Method};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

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
    let body = qq_fcg_request(
        "music.musichallAlbum.AlbumSongList",
        "GetAlbumSongList",
        json!({
            "albumMid": collection.native_id(),
            "albumID": 0,
            "begin": begin,
            "num": request.query().page_size(),
            "order": 2,
        }),
    );
    let data = send_qq_fcg(client, body).await?;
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
        .filter_map(super::parsers::read_qq_track)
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
    let body = qq_fcg_request(
        "musichall.song_list_server",
        "GetSingerSongList",
        json!({
            "singerMid": collection.native_id(),
            "order": 1,
            "begin": begin,
            "num": request.query().page_size(),
        }),
    );
    let data = send_qq_fcg(client, body).await?;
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
        .filter_map(super::parsers::read_qq_track)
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
    let body = qq_fcg_request(
        "music.web_singer_info_svr",
        "get_singer_album",
        json!({
            "singermid": collection.native_id(),
            "order": "time",
            "begin": begin,
            "num": request.query().page_size(),
            "exstatus": 1,
        }),
    );
    let data = send_qq_fcg(client, body).await?;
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
    let slice = rows
        .iter()
        .skip(begin)
        .take(request.query().page_size())
        .collect::<Vec<_>>();
    let raw_count = slice.len();
    let entries = slice
        .iter()
        .filter_map(|row| qq_playlist_track(row))
        .map(CatalogEntry::Track)
        .collect::<Vec<_>>();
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
        raw_count.saturating_sub(
            slice
                .iter()
                .filter(|row| qq_playlist_track(row).is_some())
                .count(),
        ),
        total,
    ))
}

async fn send_qq_fcg(client: &Client, body: Value) -> Result<Value, AppError> {
    let bytes = serde_json::to_vec(&body).map_err(|error| {
        AppError::Failed(format!("Could not encode QQ detail request: {error}"))
    })?;
    let signature = providers::qq_sign(&bytes);
    let response = client
        .post(service::QQ_SEARCH_ENDPOINT)
        .query(&[("sign", signature)])
        .header("Content-Type", "application/json")
        .header("Cookie", "tmeLoginType=-1;")
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "QQMusic 14090008(android 15)")
        .body(bytes)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ Music detail request failed: {error}")))?;
    let response: Value = http::decode_json(response, "QQ Music detail").await?;
    let outer_code = response
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    let inner_code = response
        .pointer("/request/code")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    if outer_code != 0 || inner_code != 0 {
        return Err(AppError::Upstream(format!(
            "QQ Music detail business error outer={outer_code} inner={inner_code}"
        )));
    }
    response
        .pointer("/request/data")
        .or_else(|| response.get("data"))
        .cloned()
        .ok_or_else(|| AppError::Upstream("QQ Music detail response is missing data".into()))
}

fn qq_fcg_request(module: &str, method: &str, param: Value) -> Value {
    json!({
        "comm": {
            "ct": 11,
            "cv": "1003006",
            "v": "1003006",
            "chid": "10003505",
            "os_ver": "15",
            "phonetype": "24122RKC7C",
            "tmeAppID": "qqmusiclight",
            "nettype": "NETWORK_WIFI",
            "udid": "0",
            "OpenUDID": "0",
            "QIMEI36": "0",
            "uin": "0"
        },
        "request": {"module": module, "method": method, "param": param}
    })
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
    let detail = kugou_gateway_json(
        client,
        Method::POST,
        "/kmr/v2/albums",
        json!({
            "data": [{"album_id": id}],
            "fields": "album_id,album_name,publish_date,sizable_cover,intro,authors,author_name"
        }),
        service::KUGOU_GATEWAY_ENDPOINT,
        "openapi.kugou.com",
        &[("kg-tid", "255")],
    )
    .await?;
    let metadata = detail
        .pointer("/data/0")
        .ok_or_else(|| AppError::Upstream("Kugou album response is missing metadata".into()))?;
    verify_kugou_id(metadata.get("album_id"), id)?;
    let page = request.page().to_string();
    let page_size = request.query().page_size().to_string();
    let song_data = kugou_gateway_json(
        client,
        Method::POST,
        "/v1/album_audio/lite",
        json!({"album_id": id, "is_buy": "", "page": page, "pagesize": page_size}),
        service::KUGOU_GATEWAY_ENDPOINT,
        "openapi.kugou.com",
        &[("kg-tid", "255")],
    )
    .await?;
    let (rows, total) = kugou_songs(&song_data)?;
    let entries = rows
        .iter()
        .filter_map(|row| kugou_resource_track(row, Some(metadata)))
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
    let detail = kugou_gateway_json(
        client,
        Method::POST,
        "/kmr/v3/author",
        json!({"author_id": id}),
        service::KUGOU_GATEWAY_ENDPOINT,
        "openapi.kugou.com",
        &[("kg-tid", "36")],
    )
    .await?;
    let metadata = detail
        .get("data")
        .ok_or_else(|| AppError::Upstream("Kugou artist response is missing metadata".into()))?;
    verify_kugou_id(metadata.get("author_id"), id)?;
    let client_time = now_seconds();
    let data = json!({
        "author_id": id,
        "pagesize": request.query().page_size(),
        "page": request.page(),
        "sort": 1,
        "area_code": "all",
        "clienttime": client_time,
        "key": providers::kugou_sign_params_key(client_time),
    });
    let songs = kugou_gateway_json(
        client,
        Method::POST,
        "/kmr/v1/audio_group/author",
        data,
        KUGOU_OPENAPI_ENDPOINT,
        "openapi.kugou.com",
        &[("kg-tid", "220")],
    )
    .await?;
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
        .filter_map(|row| kugou_artist_track(row, id))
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
    let data = kugou_gateway_json(
        client,
        Method::POST,
        "/kmr/v1/author/albums",
        json!({
            "author_id": collection.native_id(),
            "pagesize": request.query().page_size(),
            "page": request.page(),
            "sort": 3,
            "category": 1,
            "area_code": "all",
        }),
        service::KUGOU_GATEWAY_ENDPOINT,
        "openapi.kugou.com",
        &[("kg-tid", "36")],
    )
    .await?;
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
    let params = [
        ("global_collection_id", collection.native_id().to_owned()),
        ("begin_idx", begin.to_string()),
        ("pagesize", request.query().page_size().to_string()),
        ("area_code", "1".to_owned()),
        ("plat", "1".to_owned()),
        ("type", "1".to_owned()),
        ("mode", "1".to_owned()),
        ("personal_switch", "1".to_owned()),
    ];
    let mut values = BTreeMap::new();
    for (key, value) in params {
        values.insert(key.to_owned(), value);
    }
    let data = kugou_gateway_request(
        client,
        Method::GET,
        "/pubsongs/v2/get_other_list_file_nofilt",
        values,
        None,
        "",
        &[],
    )
    .await?;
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
        .filter_map(kugou_playlist_track)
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

async fn kugou_gateway_json(
    client: &Client,
    method: Method,
    path: &str,
    body: Value,
    base_url: &str,
    router: &str,
    headers: &[(&str, &str)],
) -> Result<Value, AppError> {
    let base = format!("{}{path}", base_url.trim_end_matches('/'));
    let json_body = serde_json::to_vec(&body).map_err(|error| {
        AppError::Failed(format!("Could not encode Kugou detail request: {error}"))
    })?;
    let body_text = String::from_utf8(json_body.clone()).map_err(|error| {
        AppError::Failed(format!("Could not encode Kugou detail request: {error}"))
    })?;
    let mut params = service::gateway_defaults();
    let signature = providers::kugou_android_signature(&params, &body_text);
    params.insert("signature".into(), signature);
    let mut builder = client
        .request(method, base)
        .query(&params)
        .header(
            "User-Agent",
            "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
        )
        .header("kg-rc", "1")
        .header("kg-thash", "5d816a0")
        .header("kg-rec", "1")
        .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F");
    if !router.is_empty() {
        builder = builder.header("x-router", router);
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    if body != Value::Null {
        builder = builder
            .header("Content-Type", "application/json")
            .body(json_body);
    }
    let response = builder
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou detail request failed: {error}")))?;
    let text = http::decode_text(response, "Kugou detail").await?;
    let payload = service::parse_kugou_json(&text)?;
    service::validate_kugou_business_status(&payload)?;
    Ok(payload)
}

async fn kugou_gateway_request(
    client: &Client,
    method: Method,
    path: &str,
    mut params: BTreeMap<String, String>,
    body: Option<Value>,
    router: &str,
    headers: &[(&str, &str)],
) -> Result<Value, AppError> {
    let endpoint = format!("{}{path}", service::KUGOU_GATEWAY_ENDPOINT);
    let body = body.unwrap_or(Value::Null);
    let json_body = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).map_err(|error| {
            AppError::Failed(format!("Could not encode Kugou detail request: {error}"))
        })?
    };
    let body_text = String::from_utf8(json_body.clone()).map_err(|error| {
        AppError::Failed(format!("Could not encode Kugou detail request: {error}"))
    })?;
    let mut defaults = service::gateway_defaults();
    defaults.append(&mut params);
    let signature = providers::kugou_android_signature(&defaults, &body_text);
    defaults.insert("signature".into(), signature);
    let mut builder = client
        .request(method, endpoint)
        .query(&defaults)
        .header(
            "User-Agent",
            "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
        )
        .header("kg-rc", "1")
        .header("kg-thash", "5d816a0")
        .header("kg-rec", "1")
        .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F");
    if !router.is_empty() {
        builder = builder.header("x-router", router);
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    if !json_body.is_empty() {
        builder = builder
            .header("Content-Type", "application/json")
            .body(json_body);
    }
    let response = builder
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou detail request failed: {error}")))?;
    let text = http::decode_text(response, "Kugou detail").await?;
    let payload = service::parse_kugou_json(&text)?;
    service::validate_kugou_business_status(&payload)?;
    Ok(payload)
}

fn qq_playlist_track(row: &Value) -> Option<super::CatalogTrack> {
    let mut normalized = row.clone();
    normalized["mid"] = row.get("songmid")?.clone();
    normalized["title"] = row.get("songname")?.clone();
    normalized["id"] = row.get("songid").cloned().unwrap_or(Value::Null);
    normalized["album"] = json!({
        "name": row.get("albumname").cloned().unwrap_or(Value::Null),
        "mid": row.get("albummid").cloned().unwrap_or(Value::Null)
    });
    normalized["file"] = json!({
        "size_128mp3": row.get("size128").cloned().unwrap_or(Value::Null),
        "size_320mp3": row.get("size320").cloned().unwrap_or(Value::Null),
        "size_flac": row.get("sizeflac").cloned().unwrap_or(Value::Null),
        "media_mid": row.get("strMediaMid").cloned().unwrap_or(Value::Null)
    });
    super::parsers::read_qq_track(&normalized)
}

fn kugou_resource_track(value: &Value, album: Option<&Value>) -> Option<super::CatalogTrack> {
    let base = value.get("base").unwrap_or(value);
    let audio = value.get("audio_info").unwrap_or(value);
    let album_info = value.get("album_info").unwrap_or(&Value::Null);
    let mut normalized = json!({
        "hash": first_text(audio, &["hash", "hash_128"]),
        "320hash": first_text(audio, &["hash_320"]),
        "sqhash": first_text(audio, &["hash_flac"]),
        "hires_hash": first_text(audio, &["hash_high"]),
        "filesize": first_number(audio, &["filesize", "filesize_128"]),
        "320filesize": first_number(audio, &["filesize_320"]),
        "sqfilesize": first_number(audio, &["filesize_flac"]),
        "hires_filesize": first_number(audio, &["filesize_high"]),
        "duration": first_number(
            audio,
            &["timelength_128", "timelength", "timelength_320", "timelength_flac", "duration_128", "duration", "duration_320", "duration_flac", "duration_high"],
        ).map(|milliseconds| milliseconds / 1000.0),
        "songname": first_text(base, &["audio_name"]),
        "album_audio_id": read_text_or_number(base.get("album_audio_id")),
        "album_id": read_text_or_number(base.get("album_id")).or_else(|| {
            album.and_then(|metadata| read_text_or_number(metadata.get("album_id")))
        }),
        "album_name": first_text(album_info, &["album_name"]).or_else(|| {
            album.and_then(|metadata| first_text(metadata, &["album_name"]))
        }),
        "cover": first_text(album_info, &["cover"]).or_else(|| {
            album.and_then(|metadata| first_text(metadata, &["sizable_cover"]))
        }),
        "singers": value.get("authors").cloned().unwrap_or_else(|| json!([])),
        "trans_param": value.get("trans_param").cloned().unwrap_or_else(|| json!({})),
    });
    let singers = normalized
        .get_mut("singers")
        .and_then(Value::as_array_mut)?;
    for singer in singers {
        if let Some(name) = singer.get("author_name").cloned() {
            singer["name"] = name;
        }
        if let Some(id) = singer.get("author_id").cloned() {
            singer["id"] = id;
        }
    }
    super::parsers::read_kugou_track(&normalized)
}

fn kugou_artist_track(value: &Value, artist_id: &str) -> Option<super::CatalogTrack> {
    let mut normalized = value.clone();
    let base = json!({
        "audio_id": value.get("audio_id").cloned().unwrap_or(Value::Null),
        "album_audio_id": value.get("album_audio_id").cloned().unwrap_or(Value::Null),
        "audio_name": value.get("audio_name").cloned().unwrap_or(Value::Null),
        "album_id": value.get("album_id").cloned().unwrap_or(Value::Null),
        "author_name": value.get("author_name").cloned().unwrap_or(Value::Null),
    });
    normalized["base"] = base;
    if normalized
        .get("authors")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
    {
        normalized["authors"] = json!([{
            "author_id": artist_id,
            "author_name": value.get("author_name").cloned().unwrap_or(Value::Null)
        }]);
    }
    kugou_resource_track(&normalized, None)
}

fn kugou_playlist_track(value: &Value) -> Option<super::CatalogTrack> {
    let name = first_text(value, &["name"]).unwrap_or_default();
    let (artist, title) = name
        .split_once(" - ")
        .map_or((String::new(), name.as_str()), |(artist, title)| {
            (artist.to_owned(), title)
        });
    let variants = value.get("relate_goods").and_then(Value::as_array);
    let variant = |level: u64| {
        variants
            .into_iter()
            .flatten()
            .find(|variant| variant.get("level").and_then(Value::as_u64) == Some(level))
    };
    let mut normalized = json!({
        "hash": first_text(value, &["hash"]),
        "320hash": variant(4).and_then(|v| first_text(v, &["hash"])),
        "sqhash": variant(5).and_then(|v| first_text(v, &["hash"])),
        "hires_hash": variant(6).and_then(|v| first_text(v, &["hash"])),
        "filesize": first_number(value, &["size"]),
        "320filesize": variant(4).and_then(|v| first_number(v, &["size"])),
        "sqfilesize": variant(5).and_then(|v| first_number(v, &["size"])),
        "hires_filesize": variant(6).and_then(|v| first_number(v, &["size"])),
        "duration": first_number(value, &["timelen"]).map(|ms| ms / 1000.0),
        "songname": title,
        "album_audio_id": read_text_or_number(value.get("mixsongid")),
        "album_id": read_text_or_number(value.get("album_id"))
            .or_else(|| read_text_or_number(value.pointer("/albuminfo/id"))),
        "album_name": first_text(value.pointer("/albuminfo").unwrap_or(&Value::Null), &["name"]),
        "singername": artist,
        "cover": first_text(value, &["cover"]),
    });
    if let Some(singers) = value.get("singerinfo").and_then(Value::as_array) {
        normalized["singers"] = Value::Array(singers.clone());
    }
    super::parsers::read_kugou_track(&normalized)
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

fn read_count(value: Option<&Value>) -> Option<u64> {
    value.and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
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
            .map(normalize_provider_text)
            .filter(|text| !text.is_empty())
    })
}

fn normalize_provider_text(value: &str) -> String {
    let characters = value.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(value.len());
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '<' {
            if let Some(relative_end) = characters[index + 1..]
                .iter()
                .position(|character| *character == '>')
            {
                output.push(' ');
                index += relative_end + 2;
                continue;
            }
        }
        if characters[index] == '&' {
            if let Some(relative_end) = characters[index + 1..]
                .iter()
                .take(17)
                .position(|character| *character == ';')
            {
                let entity = characters[index + 1..index + relative_end + 1]
                    .iter()
                    .collect::<String>();
                if let Some(decoded) = decode_html_entity(&entity) {
                    output.push(if decoded.is_control() { ' ' } else { decoded });
                    index += relative_end + 2;
                    continue;
                }
            }
        }
        output.push(characters[index]);
        index += 1;
    }
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_html_entity(entity: &str) -> Option<char> {
    let code_point = match entity {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        "nbsp" => return Some(' '),
        _ => {
            if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                entity.strip_prefix('#')?.parse::<u32>().ok()?
            }
        }
    };
    char::from_u32(code_point)
}

fn first_number(value: &Value, fields: &[&str]) -> Option<f64> {
    fields.iter().find_map(|field| {
        value.get(*field).and_then(|value| {
            value
                .as_f64()
                .or_else(|| value.as_str()?.parse::<f64>().ok())
                .filter(|number| number.is_finite() && *number >= 0.0)
        })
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

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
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
    use super::*;
    use crate::application::catalog::ProviderTrackMetadata;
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
        let track = qq_playlist_track(row).unwrap();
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
    fn kugou_album_audio_normalization_retains_identity_and_valid_quality_variants() {
        let track = kugou_resource_track(
            &json!({
                "base": {
                    "audio_id": 1,
                    "album_audio_id": 7,
                    "audio_name": "Song",
                    "album_id": 8,
                    "author_name": "Artist"
                },
                "audio_info": {
                    "hash": "0123456789abcdef0123456789abcdef",
                    "hash_320": "1123456789abcdef0123456789abcdef",
                    "hash_flac": "2123456789abcdef0123456789abcdef",
                    "filesize": 1000,
                    "filesize_320": 2000,
                    "filesize_flac": 3000
                },
                "album_info": {"album_name": "Album"},
                "authors": [{"author_id": 9, "author_name": "Artist"}]
            }),
            None,
        )
        .unwrap();

        assert_eq!(
            track.id,
            crate::TrackId::from_parts("kugou", "0123456789abcdef0123456789abcdef").unwrap()
        );
        assert_eq!(
            track.provider_metadata,
            ProviderTrackMetadata::Kugou {
                album_audio_id: Some("7".into()),
                album_id: Some("8".into()),
                quality_hashes: vec![
                    super::super::KugouQualityHash {
                        quality: super::super::KugouQuality::K128,
                        hash: hex::decode("0123456789abcdef0123456789abcdef")
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    },
                    super::super::KugouQualityHash {
                        quality: super::super::KugouQuality::K320,
                        hash: hex::decode("1123456789abcdef0123456789abcdef")
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    },
                    super::super::KugouQualityHash {
                        quality: super::super::KugouQuality::Flac,
                        hash: hex::decode("2123456789abcdef0123456789abcdef")
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    },
                ],
            }
        );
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

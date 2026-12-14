use super::{
    Comment, CommentKind, CommentPage, CommentReply, CommentSource, CommentsRequest, PageWindow,
};
use crate::{
    TrackId,
    application::{
        AppError,
        providers::{http, kugou::gateway::GatewayRequest, metadata_match::MetadataMatch, qq},
    },
};
use reqwest::{Client, Method};
use serde_json::{Value, json};

const KUGOU_SEARCH_ENDPOINT: &str = "https://mobilecdn.kugou.com/api/v3/search/song";
const KUGOU_COMMENT_ENDPOINT: &str = "https://gateway.kugou.com/mcomment/v1/cmtlist";
#[derive(Clone, Debug)]
struct ProviderTrack {
    id: String,
    title: String,
    artist: Option<String>,
    hash: Option<String>,
}

pub(super) async fn comments(
    request: CommentsRequest,
    window: PageWindow,
    client: &Client,
) -> Result<CommentPage, AppError> {
    let PageWindow { limit, offset } = window;
    let title = request.title.as_deref().map(str::trim);
    let artist = request
        .artist
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let track_id = request.song_id;
    let provider_track = match request.source {
        CommentSource::Netease => unreachable!("Netease requests use the SDK path"),
        CommentSource::QqMusic => find_qq_track(client, track_id, title, artist).await?,
        CommentSource::Kugou => find_kugou_track(client, track_id, title, artist).await?,
    };
    let Some(provider_track) = provider_track else {
        return Ok(CommentPage::default());
    };
    match request.source {
        CommentSource::Netease => unreachable!("Netease requests use the SDK path"),
        CommentSource::QqMusic => {
            let offset = usize::try_from(offset)
                .map_err(|_| AppError::InvalidInput("Comment offset cannot be negative".into()))?;
            let page = offset / limit + 1;
            read_qq_comments(client, &provider_track.id, request.kind, page, limit).await
        }
        CommentSource::Kugou => {
            let offset = usize::try_from(offset)
                .map_err(|_| AppError::InvalidInput("Comment offset cannot be negative".into()))?;
            let page = offset / limit + 1;
            read_kugou_comments(client, &provider_track.id, page, limit).await
        }
    }
}

async fn find_qq_track(
    client: &Client,
    track_id: Option<TrackId>,
    title: Option<&str>,
    artist: Option<&str>,
) -> Result<Option<ProviderTrack>, AppError> {
    if let Some(TrackId::Qq(mid)) = track_id {
        return Ok(Some(ProviderTrack {
            id: String::from_utf8_lossy(&mid).into_owned(),
            title: title.unwrap_or("").to_owned(),
            artist: artist.map(str::to_owned),
            hash: None,
        }));
    }
    let Some(title) = title.filter(|title| !title.is_empty()) else {
        return Ok(None);
    };

    let query = match artist {
        Some(artist) => format!("{title} {artist}"),
        None => title.to_owned(),
    };
    let page = read_qq_search(client, &query).await?;
    Ok(best_match(&page, title, artist))
}

async fn find_kugou_track(
    client: &Client,
    track_id: Option<TrackId>,
    title: Option<&str>,
    artist: Option<&str>,
) -> Result<Option<ProviderTrack>, AppError> {
    let title = title.filter(|title| !title.is_empty());
    let query = match (title, artist, track_id) {
        (Some(title), Some(artist), _) => format!("{title} {artist}"),
        (Some(title), None, _) => title.to_owned(),
        (None, _, Some(TrackId::Kugou(hash))) => hex::encode(hash),
        _ => return Ok(None),
    };
    let tracks = read_kugou_search(client, &query).await?;
    if let Some(TrackId::Kugou(hash)) = track_id {
        let expected_hash = hex::encode(hash);
        if let Some(track) = tracks.iter().find(|track| {
            track
                .hash
                .as_deref()
                .is_some_and(|candidate| candidate.eq_ignore_ascii_case(&expected_hash))
        }) {
            return Ok(Some(track.clone()));
        }
    }
    let Some(title) = title else {
        return Ok(None);
    };
    Ok(best_match(&tracks, title, artist))
}

fn best_match(
    tracks: &[ProviderTrack],
    title: &str,
    artist: Option<&str>,
) -> Option<ProviderTrack> {
    let matcher = MetadataMatch::new(title, artist);
    let mut best = None;
    let mut best_score = i32::MIN;
    for track in tracks {
        let score = matcher.score(Some(&track.title), track.artist.as_deref());
        if score > best_score {
            best = Some(track.clone());
            best_score = score;
        }
    }
    best
}

async fn read_qq_search(client: &Client, query: &str) -> Result<Vec<ProviderTrack>, AppError> {
    let response = qq::search(
        client,
        qq::NATIVE_ENDPOINT,
        query,
        qq::SearchKind::Track,
        1,
        20,
    )
    .await?;
    let songs = response
        .pointer("/body/item_song")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("QQ search response is missing item_song".into()))?;
    Ok(songs.iter().filter_map(parse_qq_search_track).collect())
}

async fn read_qq_comments(
    client: &Client,
    id: &str,
    kind: CommentKind,
    page: usize,
    limit: usize,
) -> Result<CommentPage, AppError> {
    let (method, params) = match kind {
        CommentKind::Hot => (
            "GetHotCommentList",
            json!({"BizType": 1, "BizId": id, "LastCommentSeqNo": "", "PageSize": limit, "PageNum": page - 1, "PicEnable": 1, "HotType": 1, "WithAirborne": 0}),
        ),
        CommentKind::Latest => (
            "GetNewCommentList",
            json!({"BizType": 1, "BizId": id, "LastCommentSeqNo": "", "PageSize": limit, "PageNum": page - 1, "PicEnable": 1, "HashTagID": "", "SelfSeeEnable": 1, "AudioEnable": 1}),
        ),
    };
    let response = qq::comments_request(client, qq::NATIVE_ENDPOINT, method, params).await?;
    parse_qq_page(&response)
}

async fn read_kugou_search(client: &Client, query: &str) -> Result<Vec<ProviderTrack>, AppError> {
    let response = client
        .get(KUGOU_SEARCH_ENDPOINT)
        .query(&[
            ("keyword", query),
            ("page", "1"),
            ("pagesize", "20"),
            ("format", "json"),
            ("showtype", "1"),
        ])
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou search failed: {error}")))?;
    let payload = http::decode_json::<Value>(response, "Kugou search").await?;
    let tracks = payload
        .pointer("/data/info")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("Kugou search response is missing data.info".into()))?;
    Ok(tracks.iter().filter_map(parse_kugou_search_track).collect())
}

async fn read_kugou_comments(
    client: &Client,
    id: &str,
    page: usize,
    limit: usize,
) -> Result<CommentPage, AppError> {
    read_kugou_comments_at(client, KUGOU_COMMENT_ENDPOINT, id, page, limit).await
}

async fn read_kugou_comments_at(
    client: &Client,
    endpoint: &str,
    id: &str,
    page: usize,
    limit: usize,
) -> Result<CommentPage, AppError> {
    let mut request = GatewayRequest::new(Method::POST, endpoint)?;
    request.query.extend([
        ("extdata".to_owned(), "0".to_owned()),
        ("mixsongid".to_owned(), id.to_owned()),
        ("need_show_image".to_owned(), "1".to_owned()),
        ("p".to_owned(), page.to_string()),
        ("pagesize".to_owned(), limit.to_string()),
        ("show_classify".to_owned(), "0".to_owned()),
        ("show_hotword_list".to_owned(), "0".to_owned()),
        (
            "code".to_owned(),
            "fc4be23b4e972707f36b8a828a93ba8a".to_owned(),
        ),
    ]);
    let payload = request.send(client).await?;
    parse_kugou_page(&payload)
}

fn parse_qq_search_track(value: &Value) -> Option<ProviderTrack> {
    let id = non_empty_value(value.get("mid")?)?;
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .or_else(|| value.get("name").and_then(Value::as_str))?
        .trim()
        .to_owned();
    if title.is_empty() {
        return None;
    }
    let artist = value
        .get("singer")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|singer| singer.get("name").and_then(Value::as_str))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" / ");
    Some(ProviderTrack {
        id,
        title,
        artist: (!artist.is_empty()).then_some(artist),
        hash: None,
    })
}

fn parse_kugou_search_track(value: &Value) -> Option<ProviderTrack> {
    let id = value
        .get("album_audio_id")
        .and_then(value_id)
        .or_else(|| value.get("audio_id").and_then(value_id))?;
    let title = value
        .get("songname")
        .and_then(Value::as_str)
        .or_else(|| value.get("filename").and_then(Value::as_str))?
        .trim()
        .to_owned();
    if title.is_empty() {
        return None;
    }
    Some(ProviderTrack {
        id,
        title,
        artist: value
            .get("singername")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|artist| !artist.is_empty())
            .map(str::to_owned),
        hash: value
            .get("hash")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase),
    })
}

fn parse_qq_page(payload: &Value) -> Result<CommentPage, AppError> {
    let data = payload
        .get("CommentList")
        .ok_or_else(|| AppError::Upstream("QQ Music response is missing CommentList".into()))?;
    let comments = data
        .get("Comments")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("QQ Music response is missing comments".into()))?;
    let items = comments
        .iter()
        .map(parse_qq_comment)
        .collect::<Result<Vec<_>, _>>()?;
    let total = data
        .get("Total")
        .and_then(Value::as_u64)
        .ok_or_else(|| AppError::Upstream("QQ Music response is missing a valid total".into()))?;
    let total = usize::try_from(total)
        .map_err(|_| AppError::Upstream("QQ Music comment total is too large".into()))?;
    Ok(CommentPage { items, total })
}

fn parse_qq_comment(value: &Value) -> Result<Comment, AppError> {
    let id = value
        .get("CmId")
        .and_then(non_empty_value)
        .ok_or_else(|| AppError::Upstream("QQ Music comment is missing CmId".into()))?;
    let content = value
        .get("Content")
        .and_then(non_empty_string)
        .ok_or_else(|| AppError::Upstream("QQ Music comment is missing Content".into()))?;
    let reply_rows = value
        .get("RepliedComments")
        .filter(|value| value.as_array().is_some_and(|rows| !rows.is_empty()))
        .or_else(|| value.get("SubComments"));
    let replies = match reply_rows {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(rows)) => rows
            .iter()
            .map(parse_qq_comment_reply)
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => {
            return Err(AppError::Upstream(
                "QQ Music comment replies must be an array".into(),
            ));
        }
    };
    let liked_count = optional_comment_count(value.get("PraiseNum"), "QQ Music PraiseNum")?;
    let images = optional_single_image(value.get("Pic"), "QQ Music Pic")?;
    Ok(Comment {
        id,
        user: value.get("Nick").and_then(non_empty_string),
        avatar_url: value
            .get("Avatar")
            .and_then(non_empty_string)
            .map(|url| url.replace("http://", "https://")),
        content,
        time: value
            .get("PubTime")
            .and_then(Value::as_i64)
            .map(|seconds| seconds.saturating_mul(1000)),
        location: value.get("Location").and_then(non_empty_string),
        liked_count,
        liked: false,
        images,
        replies,
    })
}

fn parse_qq_comment_reply(value: &Value) -> Result<CommentReply, AppError> {
    Ok(CommentReply {
        user: value.get("Nick").and_then(non_empty_string),
        content: value
            .get("Content")
            .and_then(non_empty_string)
            .ok_or_else(|| AppError::Upstream("QQ Music reply is missing Content".into()))?,
    })
}

fn parse_kugou_page(payload: &Value) -> Result<CommentPage, AppError> {
    let error_code = payload
        .get("error_code")
        .or_else(|| payload.get("errcode"))
        .or_else(|| payload.get("err_code"))
        .and_then(Value::as_i64)
        .ok_or_else(|| AppError::Upstream("Kugou response is missing a valid error code".into()))?;
    if error_code != 0 && error_code != 200 {
        return Err(AppError::Upstream(format!("Kugou error code {error_code}")));
    }
    let data = payload
        .get("data")
        .ok_or_else(|| AppError::Upstream("Kugou response is missing data".into()))?;
    let comments = data
        .get("list")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::Upstream("Kugou response is missing comments".into()))?;
    let items = comments
        .iter()
        .map(parse_kugou_comment)
        .collect::<Result<Vec<_>, _>>()?;
    let total = data.get("count").and_then(Value::as_u64).ok_or_else(|| {
        AppError::Upstream("Kugou response is missing a valid comment count".into())
    })?;
    let total = usize::try_from(total)
        .map_err(|_| AppError::Upstream("Kugou comment count is too large".into()))?;
    Ok(CommentPage { items, total })
}

fn parse_kugou_comment(value: &Value) -> Result<Comment, AppError> {
    let id = value
        .get("id")
        .and_then(non_empty_value)
        .ok_or_else(|| AppError::Upstream("Kugou comment is missing id".into()))?;
    let content = value
        .get("content")
        .and_then(non_empty_string)
        .ok_or_else(|| AppError::Upstream("Kugou comment is missing content".into()))?;
    let image_rows = match value.get("images") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(rows)) => rows.as_slice(),
        Some(_) => {
            return Err(AppError::Upstream(
                "Kugou comment images must be an array".into(),
            ));
        }
    };
    let images = image_rows
        .iter()
        .map(|image| {
            image
                .get("url")
                .and_then(non_empty_string)
                .map(|url| url.replace("http://", "https://"))
                .ok_or_else(|| AppError::Upstream("Kugou comment image is missing url".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let time = optional_kugou_time(value.get("addtime"))?;
    let liked_count = optional_comment_count(value.pointer("/like/count"), "Kugou like/count")?;
    Ok(Comment {
        id,
        user: value.get("user_name").and_then(non_empty_string),
        avatar_url: value
            .get("user_pic")
            .and_then(non_empty_string)
            .map(|url| url.replace("http://", "https://")),
        content,
        time,
        location: value.get("location").and_then(non_empty_string),
        liked_count,
        liked: false,
        images,
        replies: Vec::new(),
    })
}

fn optional_comment_count(value: Option<&Value>, field: &str) -> Result<u64, AppError> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(value) => value.as_u64().ok_or_else(|| {
            AppError::Upstream(format!(
                "Comment response field {field} is not a nonnegative integer"
            ))
        }),
    }
}

fn optional_single_image(value: Option<&Value>, field: &str) -> Result<Vec<String>, AppError> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(url)) if url.trim().is_empty() => Ok(Vec::new()),
        Some(Value::String(url)) => Ok(vec![url.replace("http://", "https://")]),
        Some(_) => Err(AppError::Upstream(format!(
            "Comment response field {field} is not a string"
        ))),
    }
}

fn optional_kugou_time(value: Option<&Value>) -> Result<Option<i64>, AppError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let value = value.as_str().ok_or_else(|| {
                AppError::Upstream("Kugou comment addtime is not a string".into())
            })?;
            parse_kugou_time(value).map(Some)
        }
    }
}

fn parse_kugou_time(value: &str) -> Result<i64, AppError> {
    let value = value.replace(' ', "T");
    let format = time::format_description::parse_borrowed::<3>(
        "[year]-[month]-[day]T[hour]:[minute]:[second]",
    )
    .map_err(|error| AppError::Failed(format!("Invalid Kugou time format: {error}")))?;
    let timestamp = time::PrimitiveDateTime::parse(&value, &format)
        .map_err(|error| AppError::Upstream(format!("Invalid Kugou comment addtime: {error}")))?
        .assume_utc()
        .unix_timestamp_nanos()
        .checked_div(1_000_000)
        .ok_or_else(|| AppError::Upstream("Kugou comment addtime is out of range".into()))?;
    i64::try_from(timestamp)
        .map_err(|_| AppError::Upstream("Kugou comment addtime is out of range".into()))
}

fn value_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_i64().map(|id| id.to_string()))
}

fn non_empty_value(value: &Value) -> Option<String> {
    value_id(value)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn non_empty_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::{
        Client, ProviderTrack, best_match, parse_kugou_page, parse_qq_page, read_kugou_comments_at,
    };
    use crate::application::test_support::serve_http_once;
    use serde_json::json;

    #[test]
    fn qq_parser_normalizes_replies_and_images_and_rejects_invalid_rows() {
        let page = parse_qq_page(&json!({"CommentList": {
            "Total": 21,
            "Comments": [{
                "CmId": "c1", "Content": " Nice ", "Nick": "Listener",
                "Avatar": "http://img.example/a", "PubTime": 7, "PraiseNum": 3,
                "Pic": "http://img.example/p", "RepliedComments": [{"Nick": "Artist", "Content": "Thanks"}]
            }]
        }}))
        .unwrap();
        assert_eq!(page.total, 21);
        assert_eq!(page.items[0].content, "Nice");
        assert_eq!(page.items[0].time, Some(7_000));
        assert_eq!(page.items[0].images, ["https://img.example/p"]);
        assert_eq!(page.items[0].replies[0].content, "Thanks");
        assert!(
            parse_qq_page(&json!({"CommentList": {
                "Total": 1,
                "Comments": [{"CmId": "c1", "Content": "Nice", "PraiseNum": "invalid"}]
            }}))
            .is_err()
        );
        assert!(parse_qq_page(&json!({"CommentList": {"Comments": []}})).is_err());
        assert!(parse_qq_page(&json!({})).is_err());
    }

    #[test]
    fn kugou_parser_requires_valid_nested_comment_rows() {
        let page = parse_kugou_page(&json!({
            "error_code": 0,
            "data": {"count": 4, "current_page": 2, "list": [{
                "id": 17, "content": "Great", "addtime": "2024-01-02 03:04:05",
                "user_name": "Listener", "like": {"count": 5},
                "images": [{"url": "http://img.example/a"}]
            }]}
        }))
        .unwrap();
        assert_eq!(page.total, 4);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "17");
        assert_eq!(page.items[0].images, ["https://img.example/a"]);
        assert!(
            parse_kugou_page(&json!({
                "error_code": 0,
                "data": {"count": 1, "list": [{"content": "invalid"}]}
            }))
            .is_err()
        );
        assert!(parse_kugou_page(&json!({
            "error_code": 0,
            "data": {"count": 1, "list": [{"id": 17, "content": "Great", "like": {"count": "invalid"}}]}
        }))
        .is_err());
        assert!(
            parse_kugou_page(&json!({
                "error_code": 0,
                "count": 0,
                "list": []
            }))
            .is_err()
        );
        assert!(parse_kugou_page(&json!({"error_code": 500})).is_err());
        assert!(parse_kugou_page(&json!({"data": {"count": 0, "list": []}})).is_err());
        assert!(parse_kugou_page(&json!({"error_code": 0, "data": {"list": []}})).is_err());
    }

    #[test]
    fn provider_metadata_match_prefers_exact_title_and_artist() {
        let tracks = [
            ProviderTrack {
                id: "live".into(),
                title: "Song (Live)".into(),
                artist: Some("Other Artist".into()),
                hash: None,
            },
            ProviderTrack {
                id: "exact".into(),
                title: "Song".into(),
                artist: Some("Artist".into()),
                hash: None,
            },
        ];
        assert_eq!(
            best_match(&tracks, "Song", Some("Artist")).unwrap().id,
            "exact"
        );
    }

    #[tokio::test]
    async fn kugou_comment_request_signs_pagination_without_account_cookies() {
        let response = r#"{"error_code":0,"data":{"count":0,"list":[]}}"#;
        let (endpoint, server) = serve_http_once(200, response);
        let page = read_kugou_comments_at(&Client::new(), &endpoint, "mix-song", 2, 20)
            .await
            .unwrap();
        assert_eq!(page.total, 0);
        let request = String::from_utf8(server.join().unwrap()).unwrap();
        assert!(request.starts_with("POST /fixture?"));
        assert!(request.contains("mixsongid=mix-song"));
        assert!(request.contains("p=2"));
        assert!(request.contains("signature="));
        assert!(!request.to_ascii_lowercase().contains("\r\ncookie:"));
    }
}

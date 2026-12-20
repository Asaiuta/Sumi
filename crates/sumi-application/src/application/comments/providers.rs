use super::{
    Comment, CommentKind, CommentPage, CommentReply, CommentSource, CommentsRequest, PageWindow,
};
use crate::{
    TrackId,
    application::{AppError, providers::metadata_match::MetadataMatch},
};
use reqwest::Client;
use serde_json::Value;
use sumi_kugou_api::comments as kugou;
use sumi_qq_api::comments as qq;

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
            read_kugou_comments_at(client, kugou::ENDPOINT, &provider_track.id, page, limit).await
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
    let songs = qq::search_tracks(client, &query).await?;
    let tracks: Vec<_> = songs.iter().filter_map(parse_qq_search_track).collect();
    Ok(best_match(&tracks, title, artist))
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
    let songs = kugou::search_tracks(client, &query).await?;
    let tracks: Vec<_> = songs.iter().filter_map(parse_kugou_search_track).collect();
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

async fn read_qq_comments(
    client: &Client,
    id: &str,
    kind: CommentKind,
    page: usize,
    limit: usize,
) -> Result<CommentPage, AppError> {
    let kind = match kind {
        CommentKind::Hot => qq::CommentKind::Hot,
        CommentKind::Latest => qq::CommentKind::Latest,
    };
    let response = qq::fetch(client, id, kind, page, limit).await?;
    parse_qq_page(&response)
}

async fn read_kugou_comments_at(
    client: &Client,
    endpoint: &str,
    id: &str,
    page: usize,
    limit: usize,
) -> Result<CommentPage, AppError> {
    let payload = kugou::fetch(client, endpoint, id, page, limit).await?;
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
    let page = qq::parse_page(payload)?;
    let items = page
        .comments
        .iter()
        .map(parse_qq_comment)
        .collect::<Result<Vec<_>, _>>()?;
    let total = page.total()?;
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
    let page = kugou::parse_page(payload)?;
    let items = page
        .comments
        .iter()
        .map(parse_kugou_comment)
        .collect::<Result<Vec<_>, _>>()?;
    let total = page.total()?;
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

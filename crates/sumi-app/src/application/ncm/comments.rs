use super::{
    native_operations::checked, resolution::search_ncm_song_for_metadata, AppError, NcmService,
    RequestContext,
};
use crate::{application::jobs::Ticket, TrackId};
use ncm_api_rs::Query;
use serde::Serialize;
use serde_json::Value;

pub(crate) mod providers;

const COMMENT_PAGE_SIZE: usize = 20;
const MAX_COMMENT_PAGE_SIZE: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentKind {
    Hot,
    Latest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentSource {
    #[default]
    Netease,
    QqMusic,
    Kugou,
}

impl CommentSource {
    pub fn for_track(track: Option<TrackId>) -> Self {
        match track {
            Some(TrackId::Qq(_)) => Self::QqMusic,
            Some(TrackId::Kugou(_)) => Self::Kugou,
            _ => Self::Netease,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Netease => "网易云",
            Self::QqMusic => "QQ 音乐",
            Self::Kugou => "酷狗",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CommentsRequest {
    pub source: CommentSource,
    pub kind: CommentKind,
    pub song_id: Option<TrackId>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct CommentLikeRequest {
    pub song_id: Option<TrackId>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub comment_id: String,
    pub liked: bool,
}

impl CommentLikeRequest {
    pub fn for_song(song_id: TrackId, comment_id: String, liked: bool) -> Self {
        Self {
            song_id: Some(song_id),
            title: None,
            artist: None,
            comment_id,
            liked,
        }
    }

    pub fn for_metadata(
        title: String,
        artist: Option<String>,
        comment_id: String,
        liked: bool,
    ) -> Self {
        Self {
            song_id: None,
            title: Some(title),
            artist,
            comment_id,
            liked,
        }
    }
}

impl CommentsRequest {
    pub fn for_song(song_id: TrackId, kind: CommentKind, offset: usize) -> Self {
        Self {
            source: CommentSource::for_track(Some(song_id)),
            kind,
            song_id: Some(song_id),
            title: None,
            artist: None,
            limit: COMMENT_PAGE_SIZE,
            offset,
        }
    }

    pub fn for_metadata(
        title: String,
        artist: Option<String>,
        kind: CommentKind,
        offset: usize,
    ) -> Self {
        Self {
            source: CommentSource::Netease,
            kind,
            song_id: None,
            title: Some(title),
            artist,
            limit: COMMENT_PAGE_SIZE,
            offset,
        }
    }

    pub fn for_metadata_from(
        source: CommentSource,
        title: String,
        artist: Option<String>,
        kind: CommentKind,
        offset: usize,
    ) -> Self {
        Self {
            source,
            kind,
            song_id: None,
            title: Some(title),
            artist,
            limit: COMMENT_PAGE_SIZE,
            offset,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CommentPage {
    pub items: Vec<Comment>,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Comment {
    pub id: String,
    pub user: Option<String>,
    pub avatar_url: Option<String>,
    pub content: String,
    pub time: Option<i64>,
    pub location: Option<String>,
    pub liked_count: u64,
    pub liked: bool,
    pub images: Vec<String>,
    pub replies: Vec<CommentReply>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommentReply {
    pub user: Option<String>,
    pub content: String,
}

impl NcmService {
    pub fn comments(&self, request: CommentsRequest) -> Result<Ticket<CommentPage>, AppError> {
        self.perform(false, move |context| async move {
            if request.source != CommentSource::Netease {
                let limit = request.limit.clamp(1, MAX_COMMENT_PAGE_SIZE);
                let offset = i64::try_from(request.offset)
                    .map_err(|_| AppError::InvalidInput("Comment offset is too large".into()))?;
                return providers::comments(request, limit, offset).await;
            }
            let song_id = resolve_song_id(&context, &request).await?;
            let limit = request.limit.clamp(1, MAX_COMMENT_PAGE_SIZE);
            let offset = i64::try_from(request.offset)
                .map_err(|_| AppError::InvalidInput("Comment offset is too large".into()))?;
            let mut query = Query::new()
                .param("id", &song_id.to_string())
                .param("limit", &limit.to_string())
                .param("offset", &offset.to_string());
            query.cookie = context.cookie.clone();

            let response = match request.kind {
                CommentKind::Hot => {
                    context
                        .client
                        .comment_hot(&query.param("type", "0"))
                        .await?
                }
                CommentKind::Latest => context.client.comment_music(&query).await?,
            };
            parse_page(&checked(response)?, request.kind)
        })
    }

    pub fn set_comment_liked(&self, request: CommentLikeRequest) -> Result<Ticket<bool>, AppError> {
        self.perform(true, move |context| async move {
            if context.user_id.is_none() || context.cookie.is_none() {
                return Err(AppError::Unauthorized("NetEase account required".into()));
            }
            let comment_id = request.comment_id.trim();
            if comment_id.is_empty() || !comment_id.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(AppError::InvalidInput("Invalid comment id".into()));
            }
            let song_id = resolve_song_id(
                &context,
                &CommentsRequest {
                    source: CommentSource::Netease,
                    kind: CommentKind::Hot,
                    song_id: request.song_id,
                    title: request.title,
                    artist: request.artist,
                    limit: COMMENT_PAGE_SIZE,
                    offset: 0,
                },
            )
            .await?;
            let mut query = Query::new()
                .param("type", "0")
                .param("id", &song_id.to_string())
                .param("cid", comment_id)
                .param("t", if request.liked { "1" } else { "0" });
            query.cookie = context.cookie.clone();
            checked(context.client.comment_like(&query).await?)?;
            Ok(request.liked)
        })
    }
}

async fn resolve_song_id(
    context: &RequestContext,
    request: &CommentsRequest,
) -> Result<u64, AppError> {
    if let Some(song_id) = request.song_id {
        return song_id
            .ncm()
            .filter(|id| *id > 0)
            .ok_or_else(|| AppError::InvalidInput("Comments require a NetEase track".into()));
    }

    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or_else(|| AppError::InvalidInput("Track title is required".into()))?;
    search_ncm_song_for_metadata(context, title, request.artist.as_deref(), 20)
        .await?
        .and_then(TrackId::ncm)
        .ok_or_else(|| AppError::NotFound("No matching NetEase track for comments".into()))
}

fn parse_page(payload: &Value, kind: CommentKind) -> Result<CommentPage, AppError> {
    let comments = match kind {
        CommentKind::Hot => payload
            .get("hotComments")
            .or_else(|| payload.get("data").and_then(|data| data.get("comments"))),
        CommentKind::Latest => payload.get("comments"),
    }
    .and_then(Value::as_array)
    .ok_or_else(|| AppError::Upstream("Comment response is missing its item list".into()))?;
    let items = comments
        .iter()
        .filter_map(parse_comment)
        .collect::<Vec<_>>();
    let total = payload
        .get("total")
        .or_else(|| payload.get("data").and_then(|data| data.get("totalCount")))
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(items.len());
    Ok(CommentPage { items, total })
}

fn parse_comment(value: &Value) -> Option<Comment> {
    let id = value
        .get("commentId")
        .and_then(value_id)
        .or_else(|| value.get("id").and_then(value_id))?;
    let replies = value
        .get("beReplied")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|reply| {
            Some(CommentReply {
                user: reply
                    .get("user")
                    .and_then(|user| user.get("nickname"))
                    .and_then(non_empty_string),
                content: reply.get("content").and_then(non_empty_string)?,
            })
        })
        .collect();
    Some(Comment {
        id,
        user: value
            .get("user")
            .and_then(|user| user.get("nickname"))
            .and_then(non_empty_string),
        avatar_url: value
            .get("user")
            .and_then(|user| user.get("avatarUrl"))
            .and_then(non_empty_string),
        content: value
            .get("content")
            .and_then(non_empty_string)
            .unwrap_or_default(),
        time: value.get("time").and_then(Value::as_i64),
        location: value
            .get("ipLocation")
            .and_then(|location| location.get("location"))
            .and_then(non_empty_string),
        liked_count: value
            .get("likedCount")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        liked: value.get("liked").and_then(Value::as_bool).unwrap_or(false),
        images: value
            .get("images")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(non_empty_string)
            .collect(),
        replies,
    })
}

fn value_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.as_i64().map(|id| id.to_string()))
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
    use super::{parse_page, CommentKind, CommentSource};
    use crate::application::ncm::resolution::pick_best_lyrics_match;
    use crate::{application::ncm::types::NcmTrackSummary, TrackId};
    use serde_json::json;

    fn candidate(song_id: u64, title: &str, artist: &str) -> NcmTrackSummary {
        NcmTrackSummary {
            id: song_id.to_string(),
            song_id: TrackId::Ncm(song_id),
            source_path: String::new(),
            title: Some(title.into()),
            artist: Some(artist.into()),
            album: None,
            duration_secs: None,
            artwork_url: None,
            size_bytes: None,
            quality_label: None,
            privilege_tag: None,
            explicit: false,
            original_tag: None,
            mv_id: None,
            is_cloud: false,
        }
    }

    #[test]
    fn metadata_match_prefers_the_exact_title_and_artist_candidate() {
        let tracks = [
            candidate(1, "Song (Live)", "Other Artist"),
            candidate(2, "Song", "Artist"),
        ];
        assert_eq!(
            pick_best_lyrics_match(&tracks, "Song", Some("Artist")),
            Some(TrackId::Ncm(2))
        );
    }

    #[test]
    fn comment_source_defaults_follow_provider_identity() {
        assert_eq!(
            CommentSource::for_track(Some(TrackId::Ncm(1))),
            CommentSource::Netease
        );
        assert_eq!(
            CommentSource::for_track(Some(TrackId::Qq(*b"001qvvgF38HVc4"))),
            CommentSource::QqMusic
        );
        assert_eq!(
            CommentSource::for_track(Some(TrackId::Kugou([1; 16]))),
            CommentSource::Kugou
        );
        assert_eq!(CommentSource::for_track(None), CommentSource::Netease);
    }

    #[test]
    fn parses_hot_comment_fields_and_total() {
        let page = parse_page(
            &json!({
                "hotComments": [{
                    "commentId": 17,
                    "content": "Nice song",
                    "time": 1234,
                    "likedCount": 9,
                    "liked": true,
                    "user": {"nickname": "Listener", "avatarUrl": "https://img.test/a"},
                    "ipLocation": {"location": "Shanghai"},
                    "beReplied": [{"content": "Quoted", "user": {"nickname": "Author"}}]
                }],
                "total": 31
            }),
            CommentKind::Hot,
        )
        .unwrap();

        assert_eq!(page.total, 31);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "17");
        assert_eq!(page.items[0].user.as_deref(), Some("Listener"));
        assert_eq!(page.items[0].location.as_deref(), Some("Shanghai"));
        assert!(page.items[0].liked);
        assert_eq!(page.items[0].replies[0].content, "Quoted");
    }

    #[test]
    fn parses_latest_empty_page_and_nested_total() {
        let page = parse_page(
            &json!({"comments": [], "data": {"totalCount": 0}}),
            CommentKind::Latest,
        )
        .unwrap();
        assert!(page.items.is_empty());
        assert_eq!(page.total, 0);
    }

    #[test]
    fn rejects_payload_without_comment_list() {
        assert!(parse_page(&json!({"total": 0}), CommentKind::Latest).is_err());
    }

    #[test]
    fn liking_requires_an_active_account_without_sending_a_request() {
        use crate::application::{AppOptions, AppRuntime};

        let directory =
            std::env::temp_dir().join(format!("sumi-comment-like-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let result = services
            .ncm()
            .set_comment_liked(super::CommentLikeRequest::for_song(
                TrackId::Ncm(1),
                "2".into(),
                true,
            ))
            .unwrap()
            .blocking_result();
        assert!(matches!(
            result,
            Err(crate::application::AppError::Unauthorized(_))
        ));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

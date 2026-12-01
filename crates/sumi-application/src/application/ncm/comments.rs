//! NetEase account snapshot, SDK requests, and account-bound comment completion.
use super::{native_operations::checked, resolution::search_ncm_song_for_metadata, RequestContext};
use crate::{
    application::{
        changes::Domain,
        comments::{
            Comment, CommentKind, CommentLikeRequest, CommentPage, CommentReply, CommentsRequest,
            PageWindow,
        },
        AppError, AppServices,
    },
    TrackId,
};
use ncm_api_rs::Query;
use serde_json::Value;
use std::{sync::atomic::Ordering, time::Instant};

async fn capture(services: &AppServices, deadline: Instant) -> Result<RequestContext, AppError> {
    let state = services.state()?;
    let owned = state.clone();
    state
        .control
        .submit(move || {
            owned.closing.check()?;
            if Instant::now() >= deadline {
                return Err(AppError::Timeout("Comment request timed out".into()));
            }
            let account = owned
                .app_db
                .active_ncm_account()
                .map_err(AppError::Failed)?;
            Ok(RequestContext {
                state: owned.clone(),
                client: owned.online.ncm_client.clone(),
                user_id: account.as_ref().map(|account| account.user_id),
                cookie: account
                    .map(|account| account.cookie)
                    .filter(|cookie| !cookie.trim().is_empty()),
                revision: owned.online.account_revision.load(Ordering::Acquire),
                playback_intent: None,
                deadline,
            })
        })?
        .result()
        .await
}

pub(crate) async fn page(
    services: &AppServices,
    request: CommentsRequest,
    window: PageWindow,
    deadline: Instant,
) -> Result<CommentPage, AppError> {
    let context = capture(services, deadline).await?;
    let song_id = resolve_song_id(
        &context,
        request.song_id,
        request.title.as_deref(),
        request.artist.as_deref(),
    )
    .await?;
    let mut query = Query::new()
        .param("id", &song_id.to_string())
        .param("limit", &window.limit.to_string())
        .param("offset", &window.offset.to_string());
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
    let page = parse_page(&checked(response)?, request.kind)?;
    context.commit(move |_| Ok(page)).await
}

pub(crate) async fn set_liked(
    services: &AppServices,
    request: CommentLikeRequest,
    deadline: Instant,
) -> Result<bool, AppError> {
    let context = capture(services, deadline).await?;
    if context.user_id.is_none() || context.cookie.is_none() {
        return Err(AppError::Unauthorized("NetEase account required".into()));
    }
    let comment_id = request.comment_id.trim();
    if comment_id.is_empty() || !comment_id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(AppError::InvalidInput("Invalid comment id".into()));
    }
    let song_id = resolve_song_id(
        &context,
        request.song_id,
        request.title.as_deref(),
        request.artist.as_deref(),
    )
    .await?;
    let mut query = Query::new()
        .param("type", "0")
        .param("id", &song_id.to_string())
        .param("cid", comment_id)
        .param("t", if request.liked { "1" } else { "0" });
    query.cookie = context.cookie.clone();
    checked(context.client.comment_like(&query).await?)?;
    context
        .commit(move |state| {
            state.changes.publish(&[Domain::Providers]);
            Ok(request.liked)
        })
        .await
}

async fn resolve_song_id(
    context: &RequestContext,
    song_id: Option<TrackId>,
    title: Option<&str>,
    artist: Option<&str>,
) -> Result<u64, AppError> {
    if let Some(song_id) = song_id {
        return song_id
            .ncm()
            .filter(|id| *id > 0)
            .ok_or_else(|| AppError::InvalidInput("Comments require a NetEase track".into()));
    }

    let title = title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or_else(|| AppError::InvalidInput("Track title is required".into()))?;
    search_ncm_song_for_metadata(context, title, artist, 20)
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
    use super::{parse_page, CommentKind};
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

    #[tokio::test]
    async fn ncm_comment_completion_keeps_the_account_revision_barrier() {
        use crate::application::{test_support::playback_test_state, AppError, AppServices};
        use std::{
            sync::atomic::Ordering,
            time::{Duration, Instant},
        };
        let (state, directory) = playback_test_state("ncm-comment-account-barrier");
        let services = AppServices::from_state(&state);
        let context = super::capture(&services, Instant::now() + Duration::from_secs(12))
            .await
            .unwrap();
        let changing = state.clone();
        state
            .control
            .submit(move || {
                changing
                    .online
                    .account_revision
                    .fetch_add(1, Ordering::AcqRel);
                Ok(())
            })
            .unwrap()
            .result()
            .await
            .unwrap();
        assert!(matches!(
            context.commit(|_| Ok(())).await,
            Err(AppError::Conflict(_))
        ));
        drop(context);
        state.control.drain().unwrap();
        drop(services);
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn liking_requires_an_active_account_without_sending_a_request() {
        use crate::application::{AppOptions, AppRuntime};

        let directory =
            std::env::temp_dir().join(format!("sumi-comment-like-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let result = services
            .comments()
            .set_liked(super::CommentLikeRequest::for_song(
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

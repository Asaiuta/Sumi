use crate::ApiError;
use reqwest::Client;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum CommentKind {
    Hot,
    Latest,
}

pub async fn search_tracks(client: &Client, query: &str) -> Result<Vec<Value>, ApiError> {
    let mut response = crate::search(
        client,
        crate::NATIVE_ENDPOINT,
        query,
        crate::SearchKind::Track,
        1,
        20,
    )
    .await?;
    response
        .pointer_mut("/body/item_song")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .ok_or_else(|| ApiError::Upstream("QQ search response is missing item_song".into()))
}

pub async fn fetch(
    client: &Client,
    id: &str,
    kind: CommentKind,
    page: usize,
    limit: usize,
) -> Result<Value, ApiError> {
    let page_num = page
        .checked_sub(1)
        .ok_or_else(|| ApiError::InvalidInput("QQ comment pages start at one".into()))?;
    let (method, params) = match kind {
        CommentKind::Hot => (
            "GetHotCommentList",
            json!({"BizType": 1, "BizId": id, "LastCommentSeqNo": "", "PageSize": limit, "PageNum": page_num, "PicEnable": 1, "HotType": 1, "WithAirborne": 0}),
        ),
        CommentKind::Latest => (
            "GetNewCommentList",
            json!({"BizType": 1, "BizId": id, "LastCommentSeqNo": "", "PageSize": limit, "PageNum": page_num, "PicEnable": 1, "HashTagID": "", "SelfSeeEnable": 1, "AudioEnable": 1}),
        ),
    };
    crate::comments_request(client, crate::NATIVE_ENDPOINT, method, params).await
}

pub struct Page<'a> {
    pub comments: &'a [Value],
    data: &'a Value,
}

pub fn parse_page(payload: &Value) -> Result<Page<'_>, ApiError> {
    let data = payload
        .get("CommentList")
        .ok_or_else(|| ApiError::Upstream("QQ Music response is missing CommentList".into()))?;
    let comments = data
        .get("Comments")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::Upstream("QQ Music response is missing comments".into()))?;
    Ok(Page { comments, data })
}

impl Page<'_> {
    pub fn total(&self) -> Result<usize, ApiError> {
        let total = self
            .data
            .get("Total")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                ApiError::Upstream("QQ Music response is missing a valid total".into())
            })?;
        usize::try_from(total)
            .map_err(|_| ApiError::Upstream("QQ Music comment total is too large".into()))
    }
}

use crate::{ApiError, gateway::GatewayRequest};
use reqwest::{Client, Method};
use serde_json::Value;
use sumi_provider_http as http;

const SEARCH_ENDPOINT: &str = "https://mobilecdn.kugou.com/api/v3/search/song";
pub const ENDPOINT: &str = "https://gateway.kugou.com/mcomment/v1/cmtlist";

pub async fn search_tracks(client: &Client, query: &str) -> Result<Vec<Value>, ApiError> {
    let response = client
        .get(SEARCH_ENDPOINT)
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
        .map_err(|error| ApiError::Upstream(format!("Kugou search failed: {error}")))?;
    let mut payload = http::decode_json::<Value>(response, "Kugou search").await?;
    payload
        .pointer_mut("/data/info")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .ok_or_else(|| ApiError::Upstream("Kugou search response is missing data.info".into()))
}

pub async fn fetch(
    client: &Client,
    endpoint: &str,
    id: &str,
    page: usize,
    limit: usize,
) -> Result<Value, ApiError> {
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
    request.send(client).await
}

pub struct Page<'a> {
    pub comments: &'a [Value],
    data: &'a Value,
}

pub fn parse_page(payload: &Value) -> Result<Page<'_>, ApiError> {
    let error_code = payload
        .get("error_code")
        .or_else(|| payload.get("errcode"))
        .or_else(|| payload.get("err_code"))
        .and_then(Value::as_i64)
        .ok_or_else(|| ApiError::Upstream("Kugou response is missing a valid error code".into()))?;
    if error_code != 0 && error_code != 200 {
        return Err(ApiError::Upstream(format!("Kugou error code {error_code}")));
    }
    let data = payload
        .get("data")
        .ok_or_else(|| ApiError::Upstream("Kugou response is missing data".into()))?;
    let comments = data
        .get("list")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::Upstream("Kugou response is missing comments".into()))?;
    Ok(Page { comments, data })
}

impl Page<'_> {
    pub fn total(&self) -> Result<usize, ApiError> {
        let total = self
            .data
            .get("count")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                ApiError::Upstream("Kugou response is missing a valid comment count".into())
            })?;
        usize::try_from(total)
            .map_err(|_| ApiError::Upstream("Kugou comment count is too large".into()))
    }
}

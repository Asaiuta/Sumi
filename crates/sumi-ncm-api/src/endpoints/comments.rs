use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn comment_hot(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let resource_type = query.get_or("type", "0");
        let id = query.get_or("id", "0");
        let prefix = match resource_type.as_str() {
            "0" => Some("R_SO_4_"),
            "1" => Some("R_MV_5_"),
            "2" => Some("A_PL_0_"),
            "3" => Some("R_AL_3_"),
            "4" => Some("A_DJ_1_"),
            "5" => Some("R_VI_62_"),
            "6" => Some("A_EV_2_"),
            "7" => Some("A_DR_14_"),
            _ => None,
        };
        let thread_id = prefix
            .map(|prefix| format!("{prefix}{id}"))
            .unwrap_or_default();
        let data = json!({
            "rid": id,
            "limit": query.get_or("limit", "20").parse::<i64>().unwrap_or(20),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "beforeTime": query.get_or("before", "0").parse::<i64>().unwrap_or(0)
        });
        let uri = format!("/api/v1/resource/hotcomments/{thread_id}");
        send(self, query, &uri, data, NcmCrypto::Weapi).await
    }

    pub async fn comment_music(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let id = query.get_or("id", "0");
        let data = json!({
            "rid": id,
            "limit": query.get_or("limit", "20").parse::<i64>().unwrap_or(20),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "beforeTime": query.get_or("before", "0").parse::<i64>().unwrap_or(0)
        });
        let uri = format!("/api/v1/resource/comments/R_SO_4_{id}");
        send(self, query, &uri, data, NcmCrypto::Weapi).await
    }

    pub async fn comment_like(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let path = if query.get_or("t", "1") == "1" {
            "like"
        } else {
            "unlike"
        };
        let resource_type = query.get_or("type", "0");
        let prefix = match resource_type.as_str() {
            "0" => Some("R_SO_4_"),
            "1" => Some("R_MV_5_"),
            "2" => Some("A_PL_0_"),
            "3" => Some("R_AL_3_"),
            "4" => Some("A_DJ_1_"),
            "5" => Some("R_VI_62_"),
            "6" => Some("A_EV_2_"),
            "7" => Some("A_DR_14_"),
            _ => None,
        };
        let thread_id = prefix
            .map(|prefix| format!("{prefix}{}", query.get_or("id", "0")))
            .unwrap_or_default();
        let data = json!({
            "threadId": thread_id,
            "commentId": query.get_or("cid", "0")
        });
        let uri = format!("/api/v1/comment/{path}");
        send(self, query, &uri, data, NcmCrypto::Weapi).await
    }
}

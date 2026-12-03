use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn like(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "alg": "itembased",
            "trackId": query.get_or("id", "0"),
            "like": query.get_or("like", "true") == "true",
            "time": "3"
        });
        send(self, query, "/api/radio/like", data, NcmCrypto::Weapi).await
    }

    pub async fn likelist(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({ "uid": query.get_or("uid", "0") });
        send(self, query, "/api/song/like/get", data, NcmCrypto::Eapi).await
    }

    pub async fn user_cloud(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0)
        });
        send(self, query, "/api/v1/cloud/get", data, NcmCrypto::Weapi).await
    }

    pub async fn user_cloud_del(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "songIds": [query.get_or("id", "0")]
        });
        send(self, query, "/api/cloud/del", data, NcmCrypto::Weapi).await
    }

    pub async fn cloud_match(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "userId": query.get_or("uid", ""),
            "songId": query.get_or("sid", ""),
            "adjustSongId": query.get_or("asid", "")
        });
        send(
            self,
            query,
            "/api/cloud/user/song/match",
            data,
            NcmCrypto::Weapi,
        )
        .await
    }
}

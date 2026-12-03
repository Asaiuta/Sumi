use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn personal_fm(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/v1/radio/get",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn personal_fm_mode(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "mode": query.get_or("mode", "DEFAULT"),
            "subMode": query.get_or("submode", ""),
            "limit": query.get_or("limit", "3").parse::<i64>().unwrap_or(3)
        });
        send(self, query, "/api/v1/radio/get", data, NcmCrypto::Eapi).await
    }

    pub async fn playmode_intelligence_list(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let id = query.get_or("id", "0");
        let data = json!({
            "songId": id,
            "type": "fromPlayOne",
            "playlistId": query.get_or("pid", "0"),
            "startMusicId": query.get_or("sid", &id),
            "count": query.get_or("count", "1").parse::<i64>().unwrap_or(1)
        });
        send(
            self,
            query,
            "/api/playmode/intelligence/list",
            data,
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn fm_trash(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "songId": query.get_or("id", "0"),
            "alg": "RT",
            "time": query.get_or("time", "25").parse::<i64>().unwrap_or(25)
        });
        send(self, query, "/api/radio/trash/add", data, NcmCrypto::Weapi).await
    }
}

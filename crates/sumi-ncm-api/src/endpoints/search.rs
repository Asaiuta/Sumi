use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn search(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let search_type = query.get_or("type", "1").parse::<i64>().unwrap_or(1);

        if search_type == 2000 {
            let data = json!({
                "keyword": query.get_or("keywords", ""),
                "scene": "normal",
                "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
                "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0)
            });
            send(self, query, "/api/search/voice/get", data, NcmCrypto::Eapi).await
        } else {
            let data = json!({
                "s": query.get_or("keywords", ""),
                "type": search_type,
                "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
                "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0)
            });
            send(self, query, "/api/search/get", data, NcmCrypto::Eapi).await
        }
    }

    pub async fn cloudsearch(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "s": query.get_or("keywords", ""),
            "type": query.get_or("type", "1").parse::<i64>().unwrap_or(1),
            "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        send(self, query, "/api/cloudsearch/pc", data, NcmCrypto::Eapi).await
    }

    pub async fn search_suggest(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let suggest_type = if query.get_or("type", "") == "mobile" {
            "keyword"
        } else {
            "web"
        };
        let data = json!({ "s": query.get_or("keywords", "") });
        let uri = format!("/api/search/suggest/{suggest_type}");
        send(self, query, &uri, data, NcmCrypto::Weapi).await
    }

    pub async fn search_hot_detail(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/hotsearchlist/get",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }
}

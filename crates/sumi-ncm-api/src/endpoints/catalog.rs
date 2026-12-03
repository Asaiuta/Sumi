use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn album(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let uri = format!("/api/v1/album/{}", query.get_or("id", "0"));
        send(self, query, &uri, json!({}), NcmCrypto::Weapi).await
    }

    pub async fn artists(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let uri = format!("/api/v1/artist/{}", query.get_or("id", "0"));
        send(self, query, &uri, json!({}), NcmCrypto::Weapi).await
    }

    pub async fn album_detail_dynamic(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({ "id": query.get_or("id", "0") });
        send(
            self,
            query,
            "/api/album/detail/dynamic",
            data,
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn artist_songs(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "id": query.get_or("id", "0"),
            "private_cloud": "true",
            "work_type": 1,
            "order": query.get_or("order", "hot"),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "limit": query.get_or("limit", "100").parse::<i64>().unwrap_or(100)
        });
        send(self, query, "/api/v1/artist/songs", data, NcmCrypto::Eapi).await
    }

    pub async fn artist_album(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        let uri = format!("/api/artist/albums/{}", query.get_or("id", "0"));
        send(self, query, &uri, data, NcmCrypto::Weapi).await
    }

    pub async fn artist_list(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let initial_text = query.get_or("initial", "");
        let initial = if initial_text.is_empty() {
            serde_json::Value::Null
        } else if let Ok(value) = initial_text.parse::<i64>() {
            json!(value)
        } else {
            let first = initial_text.to_uppercase().chars().next().unwrap_or('A');
            json!(first as i64)
        };
        let data = json!({
            "initial": initial,
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
            "total": true,
            "type": query.get_or("type", "1"),
            "area": query.get_or("area", "")
        });
        send(self, query, "/api/v1/artist/list", data, NcmCrypto::Weapi).await
    }

    pub async fn top_artists(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "limit": query.get_or("limit", "50").parse::<i64>().unwrap_or(50),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        send(self, query, "/api/artist/top", data, NcmCrypto::Weapi).await
    }

    pub async fn album_new(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "total": true,
            "area": query.get_or("area", "ALL")
        });
        send(self, query, "/api/album/new", data, NcmCrypto::Weapi).await
    }

    pub async fn top_song(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "areaId": query.get_or("type", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        send(
            self,
            query,
            "/api/v1/discovery/new/songs",
            data,
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn toplist_detail(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/toplist/detail",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }
}

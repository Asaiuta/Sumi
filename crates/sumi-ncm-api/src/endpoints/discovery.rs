use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn top_playlist(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "cat": query.get_or("cat", "全部"),
            "order": query.get_or("order", "hot"),
            "limit": query.get_or("limit", "50").parse::<i64>().unwrap_or(50),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        send(self, query, "/api/playlist/list", data, NcmCrypto::Weapi).await
    }

    pub async fn top_playlist_highquality(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "cat": query.get_or("cat", "全部"),
            "limit": query.get_or("limit", "50").parse::<i64>().unwrap_or(50),
            "lasttime": query.get_or("before", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        send(
            self,
            query,
            "/api/playlist/highquality/list",
            data,
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn playlist_catlist(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/playlist/catalogue",
            json!({}),
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn playlist_highquality_tags(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/playlist/highquality/tags",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn recommend_resource(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/v1/discovery/recommend/resource",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn personalized(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
            "total": true,
            "n": 1000
        });
        send(
            self,
            query,
            "/api/personalized/playlist",
            data,
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn recommend_songs(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(
            self,
            query,
            "/api/v3/discovery/recommend/songs",
            json!({}),
            NcmCrypto::Weapi,
        )
        .await
    }

    pub async fn recommend_songs_dislike(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "resId": query.get_or("id", "0"),
            "resType": 4,
            "sceneType": 1
        });
        send(
            self,
            query,
            "/api/v2/discovery/recommend/dislike",
            data,
            NcmCrypto::Weapi,
        )
        .await
    }
}

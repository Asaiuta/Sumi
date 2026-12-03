use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn song_detail(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let ids = query.get_or("ids", "");
        let songs: Vec<serde_json::Value> = ids
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| json!({ "id": id.parse::<i64>().unwrap_or(0) }))
            .collect();
        let data = json!({
            "c": serde_json::to_string(&songs).unwrap_or_default()
        });
        send(self, query, "/api/v3/song/detail", data, NcmCrypto::Weapi).await
    }

    pub async fn song_url_v1(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let id = query.get_or("id", "0");
        let level = query.get_or("level", "standard");
        let mut data = json!({
            "ids": format!("[{id}]"),
            "level": level,
            "encodeType": "flac"
        });
        if level == "sky" {
            data["immerseType"] = json!("c51");
        }
        send(
            self,
            query,
            "/api/song/enhance/player/url/v1",
            data,
            NcmCrypto::Xeapi,
        )
        .await
    }

    pub async fn song_dynamic_cover(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({ "songId": query.get_or("id", "0") });
        send(
            self,
            query,
            "/api/songplay/dynamic-cover",
            data,
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn song_download_url_v1(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "id": query.get_or("id", "0"),
            "immerseType": "c51",
            "level": query.get_or("level", "standard")
        });
        send(
            self,
            query,
            "/api/song/enhance/download/url/v1",
            data,
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn lyric_new(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "id": query.get_or("id", "0"),
            "cp": false,
            "tv": 0,
            "lv": 0,
            "rv": 0,
            "kv": 0,
            "yv": 0,
            "ytv": 0,
            "yrv": 0
        });
        send(self, query, "/api/song/lyric/v1", data, NcmCrypto::Eapi).await
    }

    pub async fn scrobble(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let logs = json!([{
            "action": "play",
            "json": {
                "download": 0,
                "end": "playend",
                "id": query.get_or("id", "0"),
                "sourceId": query.get_or("sourceid", ""),
                "time": query.get_or("time", "0").parse::<i64>().unwrap_or(0),
                "type": "song",
                "wifi": 0,
                "source": "list",
                "mainsite": 1,
                "content": ""
            }
        }]);
        let data = json!({
            "logs": serde_json::to_string(&logs).unwrap_or_default()
        });
        send(self, query, "/api/feedback/weblog", data, NcmCrypto::Weapi).await
    }
}

use super::send;
use crate::{NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery};
use serde_json::json;

impl NcmApiClient {
    pub async fn user_playlist(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "uid": query.get_or("uid", "0"),
            "limit": query.get_or("limit", "30").parse::<i64>().unwrap_or(30),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "includeVideo": true
        });
        send(self, query, "/api/user/playlist", data, NcmCrypto::Weapi).await
    }

    pub async fn playlist_detail(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "id": query.get_or("id", "0"),
            "n": 100000,
            "s": query.get_or("s", "8").parse::<i64>().unwrap_or(8)
        });
        send(
            self,
            query,
            "/api/v6/playlist/detail",
            data,
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn playlist_track_all(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let id = query.get_or("id", "0");
        let limit = query.get_or("limit", "1000").parse::<i64>().unwrap_or(1000);
        let offset = query.get_or("offset", "0").parse::<i64>().unwrap_or(0);
        let detail = send(
            self,
            query,
            "/api/v6/playlist/detail",
            json!({
                "id": id,
                "n": 100000,
                "s": query.get_or("s", "8").parse::<i64>().unwrap_or(8)
            }),
            NcmCrypto::Eapi,
        )
        .await?;

        let Some(track_ids) = detail.body["playlist"]["trackIds"].as_array() else {
            return Ok(detail);
        };
        let start = offset as usize;
        let end = std::cmp::min(start + limit as usize, track_ids.len());
        let sliced = &track_ids[start..end];
        let ids: Vec<String> = sliced
            .iter()
            .filter_map(|track| track["id"].as_i64())
            .map(|id| format!(r#"{{"id":{id}}}"#))
            .collect();
        let data = json!({ "c": format!("[{}]", ids.join(",")) });
        send(self, query, "/api/v3/song/detail", data, NcmCrypto::Eapi).await
    }

    pub async fn playlist_tracks(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let tracks: Vec<String> = query
            .get_or("tracks", "")
            .split(',')
            .map(|track| track.trim().to_owned())
            .filter(|track| !track.is_empty())
            .collect();
        let data = json!({
            "op": query.get_or("op", "add"),
            "pid": query.get_or("pid", "0"),
            "trackIds": serde_json::to_string(&tracks).unwrap_or_default(),
            "imme": "true"
        });
        send(
            self,
            query,
            "/api/playlist/manipulate/tracks",
            data,
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn playlist_create(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "name": query.get_or("name", ""),
            "privacy": query.get_or("privacy", "0"),
            "type": query.get_or("type", "NORMAL")
        });
        send(self, query, "/api/playlist/create", data, NcmCrypto::Weapi).await
    }

    pub async fn playlist_name_update(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "id": query.get_or("id", ""),
            "name": query.get_or("name", "")
        });
        send(
            self,
            query,
            "/api/playlist/update/name",
            data,
            NcmCrypto::Eapi,
        )
        .await
    }

    pub async fn playlist_delete(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({ "ids": format!("[{}]", query.get_or("id", "0")) });
        send(self, query, "/api/playlist/remove", data, NcmCrypto::Weapi).await
    }

    pub async fn playlist_subscribe(
        &self,
        query: &NcmQuery,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let path = if query.get_or("t", "1") == "1" {
            "subscribe"
        } else {
            "unsubscribe"
        };
        let data = json!({ "id": query.get_or("id", "0") });
        let uri = format!("/api/playlist/{path}");
        send(self, query, &uri, data, NcmCrypto::Eapi).await
    }

    pub async fn album_sub(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let path = if query.get_or("t", "1") == "1" {
            "sub"
        } else {
            "unsub"
        };
        let data = json!({ "id": query.get_or("id", "0") });
        let uri = format!("/api/album/{path}");
        send(self, query, &uri, data, NcmCrypto::Weapi).await
    }

    pub async fn artist_sub(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let path = if query.get_or("t", "1") == "1" {
            "sub"
        } else {
            "unsub"
        };
        let id = query.get_or("id", "0");
        let data = json!({
            "artistId": id,
            "artistIds": format!("[{id}]")
        });
        let uri = format!("/api/artist/{path}");
        send(self, query, &uri, data, NcmCrypto::Weapi).await
    }

    pub async fn album_sublist(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "limit": query.get_or("limit", "25").parse::<i64>().unwrap_or(25),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        send(self, query, "/api/album/sublist", data, NcmCrypto::Weapi).await
    }

    pub async fn artist_sublist(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        let data = json!({
            "limit": query.get_or("limit", "25").parse::<i64>().unwrap_or(25),
            "offset": query.get_or("offset", "0").parse::<i64>().unwrap_or(0),
            "total": true
        });
        send(self, query, "/api/artist/sublist", data, NcmCrypto::Weapi).await
    }

    pub async fn user_subcount(&self, query: &NcmQuery) -> Result<NcmApiResponse, NcmApiError> {
        send(self, query, "/api/subcount", json!({}), NcmCrypto::Weapi).await
    }
}

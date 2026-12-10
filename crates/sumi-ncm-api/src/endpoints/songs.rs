use super::send;
use crate::{
    NcmApiClient, NcmApiError, NcmApiResponse, NcmCrypto, NcmQuery, NcmScrobbleReport,
    NcmScrobbleResourceKind,
};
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

    pub async fn scrobble_start(
        &self,
        cookie: &str,
        resource_id: u64,
        resource_kind: NcmScrobbleResourceKind,
    ) -> Result<NcmApiResponse, NcmApiError> {
        if resource_id == 0 {
            return Err(NcmApiError::InvalidRequest(
                "scrobble resource id must be positive".into(),
            ));
        }
        let logs = scrobble_start_log(resource_id, resource_kind);
        let data = json!({
            "logs": serde_json::to_string(&logs).unwrap_or_default()
        });
        self.request_web_log(
            "/api/feedback/weblog",
            data,
            NcmQuery::new().cookie(cookie).options(NcmCrypto::Weapi),
        )
        .await
    }

    pub async fn scrobble_legacy(
        &self,
        cookie: &str,
        report: &NcmScrobbleReport,
    ) -> Result<NcmApiResponse, NcmApiError> {
        report.validate()?;
        let logs = scrobble_play_log(&report.normalized());
        let data = json!({
            "logs": serde_json::to_string(&logs).unwrap_or_default()
        });
        self.request_web_log(
            "/api/feedback/weblog",
            data,
            NcmQuery::new().cookie(cookie).options(NcmCrypto::Weapi),
        )
        .await
    }
}

fn scrobble_start_log(
    resource_id: u64,
    resource_kind: NcmScrobbleResourceKind,
) -> serde_json::Value {
    json!([{ "action": "startPlay", "json": {
        "mainSite": "2",
        "mainSiteWeb": "2",
        "id": resource_id.to_string(),
        "type": resource_kind.wire_value(),
        "content": ""
    }}])
}

fn scrobble_play_log(report: &NcmScrobbleReport) -> serde_json::Value {
    json!([{ "action": "play", "json": {
        "mainSite": "2",
        "mainSiteWeb": "2",
        "id": report.resource_id.to_string(),
        "type": report.resource_kind.wire_value(),
        "content": "",
        "time": report.played_seconds as f64,
        "wifi": 0,
        "download": 0
    }}])
}

#[cfg(test)]
mod tests {
    use super::{scrobble_play_log, scrobble_start_log};
    use crate::{NcmScrobbleReport, NcmScrobbleResourceKind, NcmScrobbleSourceKind};
    use serde_json::json;

    fn report(resource_kind: NcmScrobbleResourceKind) -> NcmScrobbleReport {
        NcmScrobbleReport {
            resource_id: 123,
            resource_kind,
            played_seconds: 25,
            total_seconds: 180,
            source_id: 123,
            source_kind: NcmScrobbleSourceKind::Track,
            bitrate: 320,
            level: "exhigh".into(),
            fee: 0,
        }
    }

    #[test]
    fn legacy_start_play_matches_the_reference_web_log_shape() {
        assert_eq!(
            scrobble_start_log(123, NcmScrobbleResourceKind::Song),
            json!([{
                "action": "startPlay",
                "json": {
                    "mainSite": "2",
                    "mainSiteWeb": "2",
                    "id": "123",
                    "type": "song",
                    "content": ""
                }
            }])
        );
    }

    #[test]
    fn legacy_play_matches_song_and_dj_reference_web_log_shapes() {
        for (resource_type, kind) in [
            (NcmScrobbleResourceKind::Song, "song"),
            (NcmScrobbleResourceKind::Dj, "dj"),
        ] {
            assert_eq!(
                scrobble_play_log(&report(resource_type)),
                json!([{
                    "action": "play",
                    "json": {
                        "mainSite": "2",
                        "mainSiteWeb": "2",
                        "id": "123",
                        "type": kind,
                        "content": "",
                        "time": 25.0,
                        "wifi": 0,
                        "download": 0
                    }
                }])
            );
        }
    }

    #[test]
    fn legacy_play_requires_a_positive_actual_duration() {
        let mut invalid = report(NcmScrobbleResourceKind::Song);
        invalid.played_seconds = 0;
        assert!(invalid.validate().is_err());
        invalid.played_seconds = 25;
        invalid.resource_id = 0;
        assert!(invalid.validate().is_err());
    }
}

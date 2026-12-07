use super::{ANDROID_APP_ID, ANDROID_CLIENT_VERSION, android_signature, validate_business_status};
use crate::application::{AppError, providers::http};
use reqwest::{Client, Method};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const ENDPOINT: &str = "https://gateway.kugou.com";

/// A single anonymous Android request. The same client ID and serialized body
/// are used by the caller's playback key, the signature, and the HTTP request.
pub(crate) struct GatewayRequest {
    endpoint: String,
    method: Method,
    client_id: &'static str,
    client_time: u64,
    pub query: BTreeMap<String, String>,
    /// `None` sends no body; `Some(Value::Null)` sends the JSON bytes `null`.
    pub body: Option<Value>,
    pub router: Option<&'static str>,
    pub kg_tid: Option<&'static str>,
}

impl GatewayRequest {
    pub fn new(method: Method, endpoint: impl Into<String>) -> Result<Self, AppError> {
        static CLIENT_ID: OnceLock<String> = OnceLock::new();
        let client_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| {
                AppError::Failed(format!("System clock is before Unix epoch: {error}"))
            })?
            .as_secs();
        Ok(Self {
            endpoint: endpoint.into(),
            method,
            client_id: CLIENT_ID.get_or_init(|| rand::random::<u128>().max(1).to_string()),
            client_time,
            query: BTreeMap::new(),
            body: None,
            router: None,
            kg_tid: None,
        })
    }

    pub fn client_id(&self) -> &str {
        self.client_id
    }

    pub fn client_time(&self) -> u64 {
        self.client_time
    }

    pub async fn send(self, client: &Client) -> Result<Value, AppError> {
        let body = self
            .body
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| {
                AppError::Failed(format!("Could not encode Kugou request: {error}"))
            })?;
        let mut params = self.query;
        params.extend([
            ("appid".into(), ANDROID_APP_ID.into()),
            ("clientver".into(), ANDROID_CLIENT_VERSION.into()),
            ("clienttime".into(), self.client_time.to_string()),
            ("dfid".into(), "-".into()),
            ("mid".into(), self.client_id.into()),
            ("uuid".into(), "-".into()),
        ]);
        let signature = android_signature(&params, body.as_deref().unwrap_or(""));
        params.insert("signature".into(), signature);
        let mut request = client
            .request(self.method, &self.endpoint)
            .query(&params)
            .header(
                "User-Agent",
                "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
            )
            .header("kg-rc", "1")
            .header("kg-thash", "5d816a0")
            .header("kg-rec", "1")
            .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F");
        if let Some(router) = self.router {
            request = request.header("x-router", router);
        }
        if let Some(kg_tid) = self.kg_tid {
            request = request.header("kg-tid", kg_tid);
        }
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(body);
        }
        let response = request.send().await.map_err(|error| {
            AppError::Upstream(format!(
                "Kugou request to {} failed: {error}",
                self.endpoint
            ))
        })?;
        let text = http::decode_text(response, "Kugou").await?;
        let payload = decode_envelope(&text)?;
        validate_business_status(&payload)?;
        Ok(payload)
    }
}

fn decode_envelope(text: &str) -> Result<Value, AppError> {
    let text = text.trim();
    let text = text
        .strip_prefix("<!--KG_TAG_RES_START-->")
        .unwrap_or(text)
        .trim();
    let text = text
        .strip_suffix("<!--KG_TAG_RES_END-->")
        .unwrap_or(text)
        .trim();
    serde_json::from_str(text)
        .map_err(|error| AppError::Upstream(format!("Invalid Kugou response: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::test_support::serve_http_once;
    use serde_json::json;

    #[tokio::test]
    async fn absent_null_and_json_bodies_sign_the_bytes_actually_sent() {
        for (body, wire_body, signature) in [
            (None, "", "af794afa8f55c064ae2c2f7ded2f51ae"),
            (
                Some(Value::Null),
                "null",
                "248d234f4c1e0951d983f4d060ff46b5",
            ),
            (
                Some(json!({"song": "夜曲"})),
                r#"{"song":"夜曲"}"#,
                "841d292856d16b4c807d0c58957a119f",
            ),
        ] {
            let (endpoint, server) = serve_http_once(
                200,
                "<!--KG_TAG_RES_START-->{\"error_code\":0,\"data\":{}}<!--KG_TAG_RES_END-->",
            );
            let has_body = body.is_some();
            let request = GatewayRequest {
                endpoint,
                method: Method::POST,
                client_id: "fixture-mid",
                client_time: 1_700_000_000,
                query: BTreeMap::from([("mixsongid".into(), "track".into())]),
                body,
                router: Some("openapi.kugou.com"),
                kg_tid: Some("255"),
            };
            let response = request.send(&Client::new()).await.unwrap();
            assert_eq!(response, json!({"error_code":0,"data":{}}));
            let captured = String::from_utf8(server.join().unwrap()).unwrap();
            let (headers, body) = captured.split_once("\r\n\r\n").unwrap();
            assert_eq!(body, wire_body);
            assert!(
                headers
                    .lines()
                    .next()
                    .unwrap()
                    .contains(&format!("signature={signature}"))
            );
            let headers = headers.to_ascii_lowercase();
            assert_eq!(
                headers.contains("\r\ncontent-type: application/json"),
                has_body
            );
            assert!(headers.contains("\r\nx-router: openapi.kugou.com"));
            assert!(headers.contains("\r\nkg-tid: 255"));
            assert!(!headers.contains("\r\ncookie:"));
        }
    }
}

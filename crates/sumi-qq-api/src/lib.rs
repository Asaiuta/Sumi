//! QQ Music endpoints using caller-supplied HTTP clients.
//! Account selection, persistence, and playback policy belong to the application.

pub mod auth;
pub mod catalog;
pub mod comments;
pub mod lyrics;
pub mod stream;

pub use sumi_provider_http::ApiError;

use base64::Engine;
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::time::{SystemTime, UNIX_EPOCH};
use sumi_provider_http as http;

pub const LITE_ENDPOINT: &str = "https://u.y.qq.com/cgi-bin/musics.fcg";
pub const NATIVE_ENDPOINT: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";

#[derive(Clone, Copy)]
pub enum SearchKind {
    Track,
    Artist,
    Album,
    Playlist,
}

impl SearchKind {
    fn code(self) -> u8 {
        match self {
            Self::Track => 0,
            Self::Artist => 1,
            Self::Album => 2,
            Self::Playlist => 3,
        }
    }
}

/// Shared Lite search protocol used by catalog search and comment track matching.
pub async fn search(
    client: &Client,
    endpoint: &str,
    query: &str,
    kind: SearchKind,
    page: u32,
    page_size: usize,
) -> Result<Value, ApiError> {
    lite_request(
        client,
        endpoint,
        "music.search.SearchCgiService",
        "DoSearchForQQMusicLite",
        json!({
            "search_id": search_id()?,
            "remoteplace": "search.android.keyboard",
            "query": query,
            "page_num": page,
            "num_per_page": page_size,
            "search_type": kind.code(),
            "highlight": 0,
            "nqc_flag": 0,
            "page_id": 1,
            "grp": 1
        }),
    )
    .await
}

/// A signed, anonymous QQ Music Lite request; returns its unwrapped business data.
pub(crate) async fn lite_request(
    client: &Client,
    endpoint: &str,
    module: &str,
    method: &str,
    params: Value,
) -> Result<Value, ApiError> {
    let body = encode_request(
        android_comm("1003006", "qqmusiclight"),
        module,
        method,
        params,
    )?;
    let signature = sign(&body);
    let request = post(client, endpoint, body)
        .query(&[("sign", signature)])
        .header("Cookie", "tmeLoginType=-1;");
    send(request, method).await
}

/// Only the optional translation is plain LRC in this response. The caller
/// keeps the primary lyric from the public lyric endpoint.
pub async fn lyric_translation(
    client: &Client,
    endpoint: &str,
    mid: &str,
) -> Result<Option<String>, ApiError> {
    let body = json!({
        "comm": {
            "ct": 11, "cv": "1003006", "v": "1003006", "tmeAppID": "qqmusiclight",
            "nettype": "NETWORK_WIFI", "udid": "0", "uid": "0"
        },
        "req_0": {
            "module": "music.musichallSong.PlayLyricInfo",
            "method": "GetPlayLyricInfo",
            "param": {
                "songMID": mid, "songName": "", "singerName": "", "albumName": "",
                "interval": 0, "crypt": 0, "ct": 19, "cv": 2111, "lrc_t": 0,
                "qrc": 0, "qrc_t": 0, "roma": 0, "roma_t": 0, "trans": 1,
                "trans_t": 0, "type": 0
            }
        }
    });
    let response = client
        .post(endpoint)
        .header("User-Agent", "okhttp/3.14.9")
        .header("Cookie", "tmeLoginType=-1")
        .json(&body)
        .send()
        .await
        .map_err(|error| ApiError::Upstream(format!("QQ lyric translation failed: {error}")))?;
    let payload: Value = http::decode_json(response, "QQ lyric translation").await?;
    let data = req_0_data(&payload, "lyric translation")?;
    Ok(data["trans"].as_str().and_then(decode_translation))
}

pub(crate) fn req_0_data<'a>(payload: &'a Value, operation: &str) -> Result<&'a Value, ApiError> {
    let entry = &payload["req_0"];
    if payload["code"].as_i64() != Some(0)
        || entry["code"].as_i64() != Some(0)
        || entry
            .get("subcode")
            .is_some_and(|code| code.as_i64() != Some(0))
    {
        return Err(ApiError::Upstream(format!(
            "QQ {operation} returned missing or unsuccessful business codes"
        )));
    }
    entry
        .get("data")
        .filter(|data| data.is_object())
        .ok_or_else(|| ApiError::Upstream(format!("QQ {operation} response is missing data")))
}

fn decode_translation(encoded: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// Native comments use a different client identity and no signature or cookie.
pub(crate) async fn comments_request(
    client: &Client,
    endpoint: &str,
    method: &str,
    params: Value,
) -> Result<Value, ApiError> {
    let body = encode_request(
        android_comm("14090008", "qqmusic"),
        "music.globalComment.CommentRead",
        method,
        params,
    )?;
    send(post(client, endpoint, body), method).await
}

fn android_comm(version: &str, app: &str) -> Value {
    json!({
        "ct": 11,
        "cv": version,
        "v": version,
        "chid": "10003505",
        "os_ver": "15",
        "phonetype": "24122RKC7C",
        "tmeAppID": app,
        "nettype": "NETWORK_WIFI",
        "udid": "0",
        "OpenUDID": "0",
        "QIMEI36": "0",
        "uin": "0"
    })
}

fn encode_request(
    comm: Value,
    module: &str,
    method: &str,
    params: Value,
) -> Result<Vec<u8>, ApiError> {
    serde_json::to_vec(&json!({
        "comm": comm,
        "request": {"module": module, "method": method, "param": params}
    }))
    .map_err(|error| ApiError::Failed(format!("Could not encode QQ Music {method}: {error}")))
}

fn post(client: &Client, endpoint: &str, body: Vec<u8>) -> RequestBuilder {
    client
        .post(endpoint)
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "QQMusic 14090008(android 15)")
        .body(body)
}

async fn send(request: RequestBuilder, method: &str) -> Result<Value, ApiError> {
    let response = request
        .send()
        .await
        .map_err(|error| ApiError::Upstream(format!("QQ Music {method} failed: {error}")))?;
    let payload = http::decode_json(response, "QQ Music").await?;
    request_data(payload, method)
}

fn request_data(mut payload: Value, method: &str) -> Result<Value, ApiError> {
    for path in ["/code", "/request/code"] {
        let code = payload
            .pointer(path)
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                ApiError::Upstream(format!(
                    "QQ Music {method} response is missing a valid {path}"
                ))
            })?;
        if code != 0 {
            return Err(ApiError::Upstream(format!(
                "QQ Music {method} business error {path}={code}"
            )));
        }
    }
    payload
        .pointer_mut("/request/data")
        .map(Value::take)
        .ok_or_else(|| ApiError::Upstream(format!("QQ Music {method} response is missing data")))
}

fn search_id() -> Result<String, ApiError> {
    let day_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| ApiError::Failed(format!("System clock is before Unix epoch: {error}")))?
        .as_millis()
        % 86_400_000;
    let group = rand::random::<u64>() % 20 + 1;
    let random = u64::from(rand::random::<u32>()) % 4_194_305;
    Ok(((group << 54) + (random << 32) + day_ms as u64).to_string())
}

/// Signs the exact JSON bytes sent to QQ Music's signed endpoints.
pub fn sign(body: &[u8]) -> String {
    const MASK: [u8; 20] = [
        89, 39, 179, 150, 218, 82, 58, 252, 177, 52, 186, 123, 120, 64, 242, 133, 143, 161, 121,
        179,
    ];
    let digest = Sha1::digest(body);
    let hex_digest = format!("{digest:x}");
    let select_digits = |positions: &[usize]| {
        positions
            .iter()
            .map(|&position| hex_digest.as_bytes()[position] as char)
            .collect::<String>()
    };
    let prefix = select_digits(&[23, 14, 6, 36, 16, 7, 19]);
    let suffix = select_digits(&[16, 1, 32, 12, 19, 27, 8, 5]);
    let masked_digest = MASK
        .iter()
        .zip(digest.iter())
        .map(|(mask, byte)| mask ^ byte)
        .collect::<Vec<_>>();
    let middle = base64::engine::general_purpose::STANDARD
        .encode(masked_digest)
        .chars()
        .filter(|character| !matches!(character, '/' | '+' | '='))
        .collect::<String>();
    format!("zzc{prefix}{middle}{suffix}").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_provider_http::test_support::serve_http_once;

    #[tokio::test]
    async fn native_comments_keep_their_client_identity_without_signatures_or_cookies() {
        let response =
            r#"{"code":0,"request":{"code":0,"data":{"CommentList":{"Comments":[],"Total":0}}}}"#;
        let (endpoint, server) = serve_http_once(200, response);
        let data = comments_request(
            &Client::new(),
            &endpoint,
            "GetHotCommentList",
            json!({"BizId":"song-mid"}),
        )
        .await
        .unwrap();
        assert_eq!(data["CommentList"]["Total"], 0);
        let request = String::from_utf8(server.join().unwrap()).unwrap();
        let (headers, body) = request.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /fixture HTTP/1.1"));
        assert!(!headers.to_ascii_lowercase().contains("\r\ncookie:"));
        let payload: Value = serde_json::from_str(body).unwrap();
        assert_eq!(payload["comm"]["cv"], "14090008");
        assert_eq!(payload["comm"]["tmeAppID"], "qqmusic");
        assert_eq!(
            payload["request"]["module"],
            "music.globalComment.CommentRead"
        );
        assert_eq!(payload["request"]["param"]["BizId"], "song-mid");
    }

    #[tokio::test]
    async fn gateway_rejects_failed_or_incomplete_business_envelopes() {
        for response in [
            r#"{"code":1,"request":{"code":0,"data":{}}}"#,
            r#"{"code":0,"request":{"code":2,"data":{}}}"#,
            r#"{"request":{"code":0,"data":{}}}"#,
            r#"{"code":0,"request":{"data":{}}}"#,
            r#"{"code":0,"request":{"code":0},"data":{}}"#,
        ] {
            let (endpoint, server) = serve_http_once(200, response);
            assert!(matches!(
                lite_request(&Client::new(), &endpoint, "module", "method", json!({})).await,
                Err(ApiError::Upstream(_))
            ));
            server.join().unwrap();
        }
    }

    #[test]
    fn signature_matches_the_qq_protocol_vector() {
        assert_eq!(
            sign(b"fixture"),
            "zzc0fca11ecohavyruywqpsso7tfjwbd5n3hk11b5e2f3"
        );
        assert_ne!(sign(b"fixture"), sign(b"other"));
    }
}

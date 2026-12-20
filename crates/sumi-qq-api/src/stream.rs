use crate::ApiError;
use crate::auth::{self, QqAccountSecret};
use reqwest::Client;
use serde_json::{Value, json};
use sumi_provider_http as http;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileFormat {
    HiRes,
    Flac,
    Mp3_320,
    Mp3_128,
    Aac,
}

impl FileFormat {
    pub fn full_filename(self, mid: &str, media_mid: Option<&str>) -> String {
        let (prefix, extension) = match self {
            Self::HiRes => ("AI00", ".flac"),
            Self::Flac => ("F000", ".flac"),
            Self::Mp3_320 => ("M800", ".mp3"),
            Self::Mp3_128 => ("M500", ".mp3"),
            Self::Aac => ("C400", ".m4a"),
        };
        let media_mid = media_mid.filter(|value| !value.is_empty()).unwrap_or(mid);
        format!("{prefix}{media_mid}{extension}")
    }
}

/// Both authenticated requests for a track share the same GUID and file list.
pub struct AuthenticatedRequest<'a> {
    secret: &'a QqAccountSecret,
    guid: String,
    cookie: String,
    filenames: Vec<String>,
    song_mids: Vec<&'a str>,
    song_types: Vec<i32>,
}

impl<'a> AuthenticatedRequest<'a> {
    pub fn new(secret: &'a QqAccountSecret, mid: &'a str, filenames: Vec<String>) -> Self {
        let song_mids = vec![mid; filenames.len()];
        let song_types = vec![0; filenames.len()];
        let guid = format!(
            "{:010}",
            rand::random::<u32>() % 1_000_000_000 + 1_000_000_000
        );
        let cookie = secret.cookie_header();
        Self {
            secret,
            guid,
            cookie,
            filenames,
            song_mids,
            song_types,
        }
    }

    pub async fn web(&self, client: &Client) -> Result<Value, ApiError> {
        let secret = self.secret;
        let g_tk = auth::hash33(&secret.musickey, 5381);
        let web_body = json!({
            "comm": {
                "ct": 24,
                "cv": 4747474,
                "platform": "yqq.json",
                "format": "json",
                "inCharset": "utf-8",
                "outCharset": "utf-8",
                "notice": 0,
                "needNewCode": 1,
                "uin": secret.musicid,
                "g_tk": g_tk,
                "g_tk_new_20200303": g_tk
            },
            "req_0": {
                "module": "music.vkey.GetVkey",
                "method": "UrlGetVkey",
                "param": {
                    "guid": self.guid,
                    "songmid": self.song_mids,
                    "filename": self.filenames,
                    "songtype": self.song_types,
                    "uin": secret.musicid,
                    "loginflag": 1,
                    "platform": "20"
                }
            }
        });
        let response = client
            .post(crate::NATIVE_ENDPOINT)
            .header("Content-Type", "application/json")
            .header("Referer", "https://y.qq.com/")
            .header("Origin", "https://y.qq.com")
            .header("Cookie", &self.cookie)
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36")
            .json(&web_body)
            .send()
            .await
            .map_err(|error| ApiError::Upstream(format!("QQ web stream request failed: {error}")))?;
        http::decode_json(response, "QQ web stream").await
    }

    pub async fn android(&self, client: &Client) -> Result<Value, ApiError> {
        let secret = self.secret;
        let android_body = json!({
            "comm": {
                "ct": 11,
                "cv": 14090008,
                "v": 14090008,
                "chid": "10003505",
                "tmeAppID": "qqmusic",
                "tmeLoginType": secret.login_type,
                "uin": secret.musicid,
                "authst": secret.musickey,
                "format": "json",
                "inCharset": "utf-8",
                "outCharset": "utf-8"
            },
            "req_0": {
                "module": "music.vkey.GetVkey",
                "method": "UrlGetVkey",
                "param": {
                    "guid": self.guid,
                    "songmid": self.song_mids,
                    "filename": self.filenames,
                    "songtype": self.song_types,
                    "uin": secret.musicid,
                    "ctx": 0
                }
            }
        });
        let response = client
            .post(crate::NATIVE_ENDPOINT)
            .header("Content-Type", "application/json")
            .header("Referer", "https://y.qq.com/")
            .header("Cookie", &self.cookie)
            .header("User-Agent", "QQMusic 14090008(android 15)")
            .json(&android_body)
            .send()
            .await
            .map_err(|error| {
                ApiError::Upstream(format!("QQ authenticated stream request failed: {error}"))
            })?;
        http::decode_json(response, "QQ stream").await
    }
}

pub async fn fetch_media_mid(
    client: &Client,
    mid: &str,
    secret: Option<&QqAccountSecret>,
) -> Result<Option<String>, ApiError> {
    let body = json!({
        "comm": {
            "ct": 24,
            "cv": 4747474,
            "uin": secret.map(|s| s.musicid.as_str()).unwrap_or(""),
            "format": "json",
            "inCharset": "utf-8",
            "outCharset": "utf-8",
            "needNewCode": 1
        },
        "req_0": {
            "module": "music.pf_song_detail_svr",
            "method": "Get_song_detail_yqq",
            "param": {"song_mid": mid}
        }
    });
    let bytes = serde_json::to_vec(&body)
        .map_err(|error| ApiError::Failed(format!("Encode QQ track detail request: {error}")))?;
    let signature = crate::sign(&bytes);
    let mut request = client
        .post(crate::NATIVE_ENDPOINT)
        .query(&[("sign", signature)])
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("User-Agent", "QQMusic 14090008(android 15)");
    if let Some(secret) = secret {
        request = request.header("Cookie", secret.cookie_header());
    }
    let response =
        request.body(bytes).send().await.map_err(|error| {
            ApiError::Upstream(format!("QQ track detail request failed: {error}"))
        })?;
    let payload: Value = http::decode_json(response, "QQ track detail").await?;
    let data = crate::req_0_data(&payload, "track detail")?;
    Ok(data
        .pointer("/track_info/file/media_mid")
        .or_else(|| data.pointer("/songinfo/data/track_info/file/media_mid"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned))
}

pub async fn fetch_anonymous(
    client: &Client,
    mid: &str,
    filenames: &[String],
) -> Result<Value, ApiError> {
    let song_mids = vec![mid; filenames.len()];
    let song_types = vec![0; filenames.len()];
    let body = json!({
        "comm": {
            "uin": "",
            "format": "json",
            "ct": 24,
            "cv": 4747474,
            "platform": "yqq.json",
            "g_tk": 0,
            "g_tk_new_20200303": 0,
            "inCharset": "utf-8",
            "outCharset": "utf-8",
            "notice": 0,
            "needNewCode": 1
        },
        "req_0": {
            "module": "music.vkey.GetVkey",
            "method": "UrlGetVkey",
            "param": {
                "guid": format!("{:032x}", rand::random::<u128>()),
                "songmid": song_mids,
                "filename": filenames,
                "songtype": song_types,
                "uin": "",
                "ctx": 0
            }
        }
    });
    let response = client
        .post(crate::NATIVE_ENDPOINT)
        .header("Content-Type", "application/json")
        .header("Referer", "https://y.qq.com/")
        .header("Origin", "https://y.qq.com")
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/124.0.0.0 Safari/537.36")
        .json(&body)
        .send()
        .await
        .map_err(|error| ApiError::Upstream(format!("QQ stream request failed: {error}")))?;
    http::decode_json(response, "QQ stream").await
}

pub struct StreamData<'a> {
    pub sip: &'a str,
    items: &'a [Value],
}

impl<'a> StreamData<'a> {
    pub fn parse(payload: &'a Value) -> Result<Self, ApiError> {
        let data = crate::req_0_data(payload, "stream")?;
        let sip = data
            .get("sip")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|value| value.starts_with("http"))
            .unwrap_or("https://isure.stream.qqmusic.qq.com/");
        let items = data
            .get("midurlinfo")
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::Upstream("QQ stream response is missing midurlinfo".into()))?;
        Ok(Self { sip, items })
    }

    pub fn path_for(&self, mid: &str, expected: &str) -> Option<&'a str> {
        self.items.iter().find_map(|item| {
            if item.get("filename").and_then(Value::as_str) != Some(expected)
                || item
                    .get("songmid")
                    .is_some_and(|id| id.as_str() != Some(mid))
                || item
                    .get("result")
                    .is_some_and(|code| code.as_i64() != Some(0))
                || item
                    .get("preview")
                    .is_some_and(|flag| flag.as_bool() != Some(false) && flag.as_u64() != Some(0))
            {
                return None;
            }
            // The echoed filename alone cannot rule out a preview or a different recording.
            let path = item.get("purl")?.as_str()?;
            let delivered = path.split(['?', '#']).next()?.rsplit('/').next()?;
            (delivered == expected).then_some(path)
        })
    }
}

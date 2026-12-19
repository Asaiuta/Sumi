//! QQ Music pure-HTTPS ptlogin QR authentication, credential refresh, and manual
//! Cookie/JSON credential parsing (without MQTT).

use crate::application::{AppError, providers::http};
use reqwest::{Client, Url, header::SET_COOKIE};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

const PTLOGIN_HOST: &str = "https://xui.ptlogin2.qq.com";
const LOGIN_JUMP: &str = "https://graph.qq.com/oauth2.0/login_jump";
const AUTHORIZE_URL: &str = "https://graph.qq.com/oauth2.0/authorize";
const REDIRECT_URL: &str = "https://y.qq.com/portal/wx_redirect.html";
const MUSICU_URL: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const PTLOGIN_APP_ID: &str = "716027609";
const CONNECT_CLIENT_ID: &str = "100497308";
const SCOPE: &str = "get_user_info,get_app_friends";
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
const MAX_QR_PNG_BYTES: usize = 64 * 1024;
const MAX_PTUI_BYTES: usize = 16 * 1024;
const WEB_PLAYER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

/// Encrypted secret payload stored via DPAPI in `provider_accounts.secret_ciphertext`.
#[derive(Clone, Serialize, Deserialize)]
pub struct QqAccountSecret {
    pub musicid: String,
    pub musickey: String,
    #[serde(default = "default_login_type")]
    pub login_type: u32,
    #[serde(default)]
    pub openid: Option<String>,
    #[serde(default)]
    pub unionid: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub refresh_key: Option<String>,
    #[serde(default)]
    pub musickey_create_time: Option<i64>,
    #[serde(default)]
    pub key_expires_in: Option<i64>,
}

fn default_login_type() -> u32 {
    2
}

impl QqAccountSecret {
    pub fn cookie_header(&self) -> String {
        format!(
            "uin={id}; qqmusic_uin={id}; qm_keyst={key}; qqmusic_key={key}",
            id = self.musicid,
            key = self.musickey
        )
    }

    pub fn expires_at_ms(&self) -> Option<i64> {
        let created = self.musickey_create_time.filter(|v| *v > 0)?;
        let lifetime = self.key_expires_in.filter(|v| *v > 0)?;
        created.checked_add(lifetime)?.checked_mul(1000)
    }

    pub fn can_refresh(&self) -> bool {
        self.refresh_token
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
            && self
                .refresh_key
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty())
    }
}

impl std::fmt::Debug for QqAccountSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QqAccountSecret")
            .field("musicid", &self.musicid)
            .field("login_type", &self.login_type)
            .field("musickey", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct QqQrChallenge {
    pub qrsig: String,
    pub png_bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct QqProfile {
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub vip_type: Option<i64>,
}

#[derive(Clone, Debug)]
pub enum QqQrPoll {
    Waiting,
    Scanned,
    Expired,
    Confirmed {
        secret: Box<QqAccountSecret>,
        profile: QqProfile,
    },
}

/// Tencent hash33: initial `0` for `ptqrtoken`, `5381` for `g_tk`.
pub(crate) fn hash33(value: &str, initial: i32) -> u32 {
    let mut result = initial;
    for unit in value.encode_utf16() {
        result = result
            .wrapping_add(result.wrapping_shl(5))
            .wrapping_add(i32::from(unit));
    }
    (result & 0x7fff_ffff) as u32
}

fn valid_cookie_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value.bytes().all(|b| {
            b == 0x21
                || (0x23..=0x2b).contains(&b)
                || (0x2d..=0x3a).contains(&b)
                || (0x3c..=0x5b).contains(&b)
                || (0x5d..=0x7e).contains(&b)
        })
}

fn cookie_from_headers(
    headers: &reqwest::header::HeaderMap,
    name: &str,
    expected_domain: &str,
) -> Option<String> {
    let mut found: Option<String> = None;
    for header in headers.get_all(SET_COOKIE) {
        let Ok(raw) = header.to_str() else {
            continue;
        };
        let mut parts = raw.split(';').map(str::trim);
        let Some(first) = parts.next() else {
            continue;
        };
        let Some((cookie_name, cookie_value)) = first.split_once('=') else {
            continue;
        };
        if cookie_name != name {
            continue;
        }
        let attrs: Vec<&str> = parts.collect();
        let declared_domain = attrs.iter().find_map(|attr| {
            let (k, v) = attr.split_once('=')?;
            k.eq_ignore_ascii_case("domain")
                .then(|| v.trim().trim_start_matches('.').to_ascii_lowercase())
        });
        if declared_domain.as_deref() != Some(expected_domain) {
            continue;
        }
        let cleared = attrs
            .iter()
            .any(|attr| attr.eq_ignore_ascii_case("max-age=0"));
        if cleared || !valid_cookie_value(cookie_value) {
            found = None;
        } else {
            found = Some(cookie_value.to_owned());
        }
    }
    found
}

fn trusted_https_url(raw: &str, expected_host: &str, expected_path: &str) -> Result<Url, AppError> {
    let url = Url::parse(raw)
        .map_err(|_| AppError::Upstream("QQ ptlogin returned an invalid redirect URL".into()))?;
    if url.scheme() != "https"
        || url.host_str() != Some(expected_host)
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != expected_path
        || url.fragment().is_some()
    {
        return Err(AppError::Upstream(
            "QQ ptlogin redirect destination is not allowed".into(),
        ));
    }
    Ok(url)
}

fn validate_png(bytes: &[u8]) -> Result<(), AppError> {
    if bytes.len() < 32 || bytes.len() > MAX_QR_PNG_BYTES || !bytes.starts_with(&PNG_SIGNATURE) {
        return Err(AppError::Upstream(
            "QQ ptlogin QR response is not a valid PNG".into(),
        ));
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let ihdr_tag = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if ihdr_len != 13
        || ihdr_tag != 0x4948_4452
        || width == 0
        || width > 2048
        || height == 0
        || height > 2048
    {
        return Err(AppError::Upstream(
            "QQ ptlogin QR image header is invalid".into(),
        ));
    }
    Ok(())
}

/// Parses `ptuiCB('a','b',...)` strictly without executing script.
pub(crate) fn parse_ptui_cb(body: &str) -> Result<Vec<String>, AppError> {
    let trimmed = body.trim().trim_end_matches(';').trim();
    let Some(inner) = trimmed
        .strip_prefix("ptuiCB(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return Err(AppError::Upstream(
            "QQ ptlogin poll response is malformed".into(),
        ));
    };
    let mut rest = inner.trim();
    let mut values = Vec::new();
    while !rest.is_empty() {
        let Some(after_open) = rest.strip_prefix('\'') else {
            return Err(AppError::Upstream(
                "QQ ptlogin poll argument is malformed".into(),
            ));
        };
        let mut value = String::new();
        let mut chars = after_open.char_indices();
        let mut closed_at = None;
        while let Some((idx, ch)) = chars.next() {
            match ch {
                '\'' => {
                    closed_at = Some(idx + 1);
                    break;
                }
                '\\' => {
                    let Some((_, escaped)) = chars.next() else {
                        return Err(AppError::Upstream(
                            "QQ ptlogin poll escape is incomplete".into(),
                        ));
                    };
                    match escaped {
                        'n' => value.push('\n'),
                        'r' => value.push('\r'),
                        't' => value.push('\t'),
                        '\'' | '\\' => value.push(escaped),
                        'x' => {
                            let h1 = chars.next().map(|(_, c)| c);
                            let h2 = chars.next().map(|(_, c)| c);
                            let Some(code) = h1
                                .zip(h2)
                                .and_then(|(a, b)| u8::from_str_radix(&format!("{a}{b}"), 16).ok())
                            else {
                                return Err(AppError::Upstream(
                                    "QQ ptlogin poll hex escape is invalid".into(),
                                ));
                            };
                            value.push(code as char);
                        }
                        'u' => {
                            let mut hex_str = String::with_capacity(4);
                            for _ in 0..4 {
                                let Some((_, c)) = chars.next() else {
                                    return Err(AppError::Upstream(
                                        "QQ ptlogin poll unicode escape is incomplete".into(),
                                    ));
                                };
                                hex_str.push(c);
                            }
                            let code = u32::from_str_radix(&hex_str, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .ok_or_else(|| {
                                    AppError::Upstream(
                                        "QQ ptlogin poll unicode escape is invalid".into(),
                                    )
                                })?;
                            value.push(code);
                        }
                        other => value.push(other),
                    }
                }
                '\r' | '\n' => {
                    return Err(AppError::Upstream(
                        "QQ ptlogin poll argument contains newline".into(),
                    ));
                }
                other => value.push(other),
            }
        }
        let Some(end) = closed_at else {
            return Err(AppError::Upstream(
                "QQ ptlogin poll string is unterminated".into(),
            ));
        };
        values.push(value);
        rest = after_open[end..].trim_start();
        if rest.is_empty() {
            break;
        }
        let Some(after_comma) = rest.strip_prefix(',') else {
            return Err(AppError::Upstream(
                "QQ ptlogin poll separator is missing".into(),
            ));
        };
        if values.len() >= 7 {
            return Err(AppError::Upstream(
                "QQ ptlogin poll returned too many arguments".into(),
            ));
        }
        rest = after_comma.trim_start();
        if rest.is_empty() {
            return Err(AppError::Upstream(
                "QQ ptlogin poll has trailing comma".into(),
            ));
        }
    }
    if !(6..=7).contains(&values.len())
        || values[0].is_empty()
        || values[0].len() > 9
        || !values[0].bytes().all(|b| b.is_ascii_digit())
    {
        return Err(AppError::Upstream(
            "QQ ptlogin poll payload has invalid shape".into(),
        ));
    }
    Ok(values)
}

pub(crate) async fn begin_qr_login(client: &Client) -> Result<QqQrChallenge, AppError> {
    let random_t: f64 = rand::random();
    let response = client
        .get(format!("{PTLOGIN_HOST}/ssl/ptqrshow"))
        .query(&[
            ("appid", PTLOGIN_APP_ID),
            ("e", "2"),
            ("l", "M"),
            ("s", "3"),
            ("d", "72"),
            ("v", "4"),
            ("t", &random_t.to_string()),
            ("daid", "383"),
            ("pt_3rd_aid", CONNECT_CLIENT_ID),
            ("u1", LOGIN_JUMP),
        ])
        .header("User-Agent", WEB_PLAYER_UA)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ ptlogin QR request failed: {error}")))?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(AppError::Upstream(format!(
            "QQ ptlogin QR returned HTTP {}",
            response.status()
        )));
    }
    let qrsig = cookie_from_headers(response.headers(), "qrsig", "ptlogin2.qq.com")
        .ok_or_else(|| AppError::Upstream("QQ ptlogin QR response is missing qrsig".into()))?;
    let png_bytes = http::decode_bytes(response, "QQ ptlogin QR").await?;
    validate_png(&png_bytes)?;
    Ok(QqQrChallenge { qrsig, png_bytes })
}

pub(crate) async fn poll_qr_login(client: &Client, qrsig: &str) -> Result<QqQrPoll, AppError> {
    if !valid_cookie_value(qrsig) {
        return Err(AppError::InvalidInput("QQ ptlogin qrsig is invalid".into()));
    }
    let ptqrtoken = hash33(qrsig, 0).to_string();
    let response = client
        .get(format!("{PTLOGIN_HOST}/ssl/ptqrlogin"))
        .query(&[
            ("u1", LOGIN_JUMP),
            ("from_ui", "1"),
            ("aid", PTLOGIN_APP_ID),
            ("daid", "383"),
            ("pt_3rd_aid", CONNECT_CLIENT_ID),
            ("ptqrtoken", &ptqrtoken),
        ])
        .header("User-Agent", WEB_PLAYER_UA)
        .header("Cookie", format!("qrsig={qrsig}"))
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ ptlogin poll failed: {error}")))?;
    let body = http::decode_text(response, "QQ ptlogin poll").await?;
    if body.len() > MAX_PTUI_BYTES {
        return Err(AppError::Upstream(
            "QQ ptlogin poll response is too large".into(),
        ));
    }
    let args = parse_ptui_cb(&body)?;
    let code: i64 = args[0]
        .parse()
        .map_err(|_| AppError::Upstream("QQ ptlogin poll status code is invalid".into()))?;
    match code {
        66 => Ok(QqQrPoll::Waiting),
        67 => Ok(QqQrPoll::Scanned),
        65 => Ok(QqQrPoll::Expired),
        0 => {
            let check_sig_url =
                trusted_https_url(&args[2], "ssl.ptlogin2.graph.qq.com", "/check_sig")?;
            let (secret, profile) = exchange_ptlogin_credential(client, check_sig_url).await?;
            Ok(QqQrPoll::Confirmed {
                secret: Box::new(secret),
                profile,
            })
        }
        other => Err(AppError::Upstream(format!(
            "QQ ptlogin returned unexpected status {other}"
        ))),
    }
}

async fn exchange_ptlogin_credential(
    client: &Client,
    check_sig_url: Url,
) -> Result<(QqAccountSecret, QqProfile), AppError> {
    let checked = client
        .get(check_sig_url)
        .header("User-Agent", WEB_PLAYER_UA)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ ptlogin check_sig failed: {error}")))?;
    if checked.status() != reqwest::StatusCode::FOUND {
        return Err(AppError::Upstream(format!(
            "QQ ptlogin check_sig returned HTTP {}",
            checked.status()
        )));
    }
    let location = checked
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let jump_url = trusted_https_url(location, "graph.qq.com", "/oauth2.0/login_jump")?;
    let p_uin = cookie_from_headers(checked.headers(), "p_uin", "graph.qq.com");
    let p_skey = cookie_from_headers(checked.headers(), "p_skey", "graph.qq.com");
    let pt_oauth_token = cookie_from_headers(checked.headers(), "pt_oauth_token", "graph.qq.com");
    let (Some(p_uin), Some(p_skey), Some(pt_oauth_token)) = (p_uin, p_skey, pt_oauth_token) else {
        return Err(AppError::Upstream(
            "QQ ptlogin check_sig did not return graph.qq.com cookies".into(),
        ));
    };
    let graph_cookie = format!("p_uin={p_uin}; p_skey={p_skey}; pt_oauth_token={pt_oauth_token}");

    let jumped = client
        .get(jump_url)
        .header("User-Agent", WEB_PLAYER_UA)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ ptlogin login_jump failed: {error}")))?;
    if jumped.status() != reqwest::StatusCode::OK {
        return Err(AppError::Upstream(format!(
            "QQ ptlogin login_jump returned HTTP {}",
            jumped.status()
        )));
    }
    drop(jumped);

    let mut state_bytes = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut state_bytes);
    let state = hex::encode(state_bytes);
    let mut ui_bytes = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut ui_bytes);
    ui_bytes[6] = (ui_bytes[6] & 0x0f) | 0x40;
    ui_bytes[8] = (ui_bytes[8] & 0x3f) | 0x80;
    let ui = format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        ui_bytes[0],
        ui_bytes[1],
        ui_bytes[2],
        ui_bytes[3],
        ui_bytes[4],
        ui_bytes[5],
        ui_bytes[6],
        ui_bytes[7],
        ui_bytes[8],
        ui_bytes[9],
        ui_bytes[10],
        ui_bytes[11],
        ui_bytes[12],
        ui_bytes[13],
        ui_bytes[14],
        ui_bytes[15]
    );
    let auth_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::Failed(format!("System clock error: {error}")))?
        .as_millis()
        .to_string();
    let g_tk = hash33(&p_skey, 5381).to_string();
    let mut redirect_uri = Url::parse(REDIRECT_URL).expect("static redirect URL is valid");
    redirect_uri
        .query_pairs_mut()
        .append_pair("login_type", "1")
        .append_pair("surl", "https://y.qq.com/");

    let authorized = client
        .post(AUTHORIZE_URL)
        .header("User-Agent", WEB_PLAYER_UA)
        .header("Cookie", graph_cookie)
        .form(&[
            ("response_type", "code"),
            ("client_id", CONNECT_CLIENT_ID),
            ("redirect_uri", redirect_uri.as_str()),
            ("scope", SCOPE),
            ("state", &state),
            ("switch", ""),
            ("from_ptlogin", "1"),
            ("src", "1"),
            ("update_auth", "1"),
            ("openapi", "1010_1030"),
            ("g_tk", &g_tk),
            ("auth_time", &auth_time),
            ("ui", &ui),
        ])
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ ptlogin authorize failed: {error}")))?;
    if authorized.status() != reqwest::StatusCode::FOUND {
        return Err(AppError::Upstream(format!(
            "QQ ptlogin authorize returned HTTP {}",
            authorized.status()
        )));
    }
    let back_raw = authorized
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let back = trusted_https_url(back_raw, "y.qq.com", "/portal/wx_redirect.html")?;
    let codes: Vec<String> = back
        .query_pairs()
        .filter_map(|(k, v)| (k == "code").then(|| v.into_owned()))
        .collect();
    let states: Vec<String> = back
        .query_pairs()
        .filter_map(|(k, v)| (k == "state").then(|| v.into_owned()))
        .collect();
    if codes.len() != 1
        || codes[0].len() != 32
        || !codes[0]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
    {
        return Err(AppError::Upstream(
            "QQ ptlogin authorization code is missing or malformed".into(),
        ));
    }
    if states.len() != 1 || states[0] != state {
        return Err(AppError::Upstream("QQ ptlogin state mismatch".into()));
    }

    let payload_body = serde_json::to_string(&json!({
        "comm": {
            "g_tk": 5381,
            "platform": "yqq",
            "ct": 24,
            "cv": 0
        },
        "req": {
            "module": "QQConnectLogin.LoginServer",
            "method": "QQLogin",
            "param": { "code": codes[0] }
        }
    }))
    .map_err(|error| AppError::Failed(format!("Encode QQLogin body: {error}")))?;

    let exchanged = client
        .post(MUSICU_URL)
        .header("User-Agent", WEB_PLAYER_UA)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(payload_body)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQLogin exchange failed: {error}")))?;
    let body: Value = http::decode_json(exchanged, "QQLogin").await?;
    if body.get("code").and_then(Value::as_i64) != Some(0)
        || body.pointer("/req/code").and_then(Value::as_i64) != Some(0)
    {
        return Err(AppError::Upstream(
            "QQLogin rejected the authorization code".into(),
        ));
    }
    let data = body
        .pointer("/req/data")
        .filter(|value| value.is_object())
        .ok_or_else(|| AppError::Upstream("QQLogin response is missing data".into()))?;
    parse_credential_payload(data, 2)
}

/// Refreshes an existing QQ Music credential using `music.login.LoginServer/Login`.
pub(crate) async fn refresh_credential(
    client: &Client,
    secret: &QqAccountSecret,
) -> Result<(QqAccountSecret, QqProfile), AppError> {
    if !secret.can_refresh() {
        return Err(AppError::Unauthorized(
            "QQ credential has no refresh token; please sign in again".into(),
        ));
    }
    let g_tk = hash33(&secret.musickey, 5381);
    let body = json!({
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
            "g_tk_new_20200303": g_tk,
            "tmeLoginType": secret.login_type,
        },
        "req_0": {
            "module": "music.login.LoginServer",
            "method": "Login",
            "param": {
                "openid": secret.openid.as_deref().unwrap_or_default(),
                "refresh_token": secret.refresh_token.as_deref().unwrap_or_default(),
                "str_musicid": secret.musicid,
                "musickey": secret.musickey,
                "unionid": secret.unionid.as_deref().unwrap_or_default(),
                "refresh_key": secret.refresh_key.as_deref().unwrap_or_default(),
                "loginMode": 2,
            }
        }
    });
    let response = client
        .post(MUSICU_URL)
        .header("User-Agent", WEB_PLAYER_UA)
        .header("Referer", "https://y.qq.com/")
        .header("Cookie", secret.cookie_header())
        .json(&body)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ credential refresh failed: {error}")))?;
    let payload: Value = http::decode_json(response, "QQ credential refresh").await?;
    let data = super::qq::req_0_data(&payload, "credential refresh")?;
    let (mut next, profile) = parse_credential_payload(data, secret.login_type)?;
    if next.openid.is_none() {
        next.openid = secret.openid.clone();
    }
    if next.unionid.is_none() {
        next.unionid = secret.unionid.clone();
    }
    if next.refresh_token.is_none() {
        next.refresh_token = secret.refresh_token.clone();
    }
    if next.refresh_key.is_none() {
        next.refresh_key = secret.refresh_key.clone();
    }
    Ok((next, profile))
}

fn parse_credential_payload(
    data: &Value,
    fallback_login_type: u32,
) -> Result<(QqAccountSecret, QqProfile), AppError> {
    let musicid = normalize_uin(
        data.get("str_musicid")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                data.get("musicid").and_then(|v| {
                    v.as_u64()
                        .map(|n| n.to_string())
                        .or_else(|| v.as_str().map(str::to_owned))
                })
            })
            .as_deref(),
    )
    .ok_or_else(|| AppError::Upstream("QQ login payload is missing a valid musicid".into()))?;
    let musickey = data
        .get("musickey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| AppError::Upstream("QQ login payload is missing musickey".into()))?;
    let login_type = data
        .get("loginType")
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .unwrap_or(fallback_login_type);
    let secret = QqAccountSecret {
        musicid,
        musickey,
        login_type,
        openid: non_empty_field(data, "openid"),
        unionid: non_empty_field(data, "unionid"),
        refresh_token: non_empty_field(data, "refresh_token"),
        refresh_key: non_empty_field(data, "refresh_key"),
        musickey_create_time: data.get("musickeyCreateTime").and_then(Value::as_i64),
        key_expires_in: data.get("keyExpiresIn").and_then(Value::as_i64),
    };
    let profile = QqProfile {
        nickname: non_empty_field(data, "nick").or_else(|| non_empty_field(data, "nickname")),
        avatar_url: non_empty_field(data, "headurl").filter(|url| url.starts_with("http")),
        vip_type: data
            .get("vip")
            .or_else(|| data.get("vipType"))
            .and_then(Value::as_i64),
    };
    Ok((secret, profile))
}

fn non_empty_field(data: &Value, key: &str) -> Option<String> {
    data.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn normalize_uin(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    let stripped = trimmed
        .strip_prefix('o')
        .or_else(|| trimmed.strip_prefix('O'))
        .unwrap_or(trimmed)
        .trim_start_matches('0');
    if !stripped.is_empty() && stripped.len() <= 32 && stripped.bytes().all(|b| b.is_ascii_digit())
    {
        Some(stripped.to_owned())
    } else {
        None
    }
}

/// Parses manually pasted QQ Music credentials (Cookie header or JSON object).
pub(crate) fn parse_manual_credentials(raw: &str) -> Result<QqAccountSecret, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "QQ credentials must not be empty".into(),
        ));
    }

    let mut musicid: Option<String> = None;
    let mut musickey: Option<String> = None;
    let mut openid: Option<String> = None;
    let mut unionid: Option<String> = None;
    let mut refresh_token: Option<String> = None;
    let mut refresh_key: Option<String> = None;
    let mut login_type = 2_u32;

    if trimmed.starts_with('{') {
        let value: Value = serde_json::from_str(trimmed)
            .map_err(|error| AppError::InvalidInput(format!("Invalid QQ JSON: {error}")))?;
        musicid = normalize_uin(
            value
                .get("str_musicid")
                .or_else(|| value.get("musicid"))
                .or_else(|| value.get("uin"))
                .or_else(|| value.get("qqmusic_uin"))
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
                .as_deref(),
        );
        musickey = ["musickey", "qqmusic_key", "qm_keyst"]
            .iter()
            .find_map(|field| non_empty_field(&value, field));
        openid = non_empty_field(&value, "openid");
        unionid = non_empty_field(&value, "unionid");
        refresh_token = non_empty_field(&value, "refresh_token");
        refresh_key = non_empty_field(&value, "refresh_key");
        if let Some(lt) = value
            .get("loginType")
            .or_else(|| value.get("login_type"))
            .and_then(Value::as_u64)
        {
            login_type = lt as u32;
        }
    } else {
        for part in trimmed.split([';', '\n']) {
            let Some((key, val)) = part.trim().split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            if val.is_empty() {
                continue;
            }
            match key {
                "uin" | "p_uin" | "qqmusic_uin" | "musicid" | "str_musicid" => {
                    if let Some(id) = normalize_uin(Some(val)) {
                        musicid = Some(id);
                    }
                }
                "qqmusic_key" | "qm_keyst" | "musickey" => {
                    musickey = Some(val.to_owned());
                }
                "openid" => openid = Some(val.to_owned()),
                "unionid" => unionid = Some(val.to_owned()),
                "refresh_token" => refresh_token = Some(val.to_owned()),
                "refresh_key" => refresh_key = Some(val.to_owned()),
                _ => {}
            }
        }
    }

    let musicid = musicid.ok_or_else(|| {
        AppError::InvalidInput("QQ credentials must include uin or qqmusic_uin".into())
    })?;
    let musickey = musickey
        .filter(|key| valid_cookie_value(key))
        .ok_or_else(|| {
            AppError::InvalidInput("QQ credentials must include qqmusic_key or qm_keyst".into())
        })?;
    Ok(QqAccountSecret {
        musicid,
        musickey,
        login_type,
        openid,
        unionid,
        refresh_token,
        refresh_key,
        musickey_create_time: None,
        key_expires_in: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash33_matches_tencent_ptlogin_and_gtk_vectors() {
        assert_eq!(hash33("abc", 0), 108_966);
        assert_eq!(hash33("abc", 5381), 193_485_963);
    }

    #[test]
    fn parses_ptui_cb_and_rejects_malformed_shapes() {
        let parsed = parse_ptui_cb("ptuiCB('66','0','','0','二维码未失效。', '')").unwrap();
        assert_eq!(parsed[0], "66");
        assert_eq!(parsed.len(), 6);

        let confirmed = parse_ptui_cb(
            "ptuiCB('0','0','https://ssl.ptlogin2.graph.qq.com/check_sig?x=1','0','登录成功！', 'User\\x20Name');",
        )
        .unwrap();
        assert_eq!(confirmed[0], "0");
        assert_eq!(
            confirmed[2],
            "https://ssl.ptlogin2.graph.qq.com/check_sig?x=1"
        );
        assert_eq!(confirmed[5], "User Name");

        assert!(parse_ptui_cb("alert('x')").is_err());
        assert!(parse_ptui_cb("ptuiCB('66','0')").is_err());
    }

    #[test]
    fn parses_manual_qq_cookies_and_json() {
        let from_cookie =
            parse_manual_credentials("uin=o0123456789; qm_keyst=Q_H_L_63k3example; other=1")
                .unwrap();
        assert_eq!(from_cookie.musicid, "123456789");
        assert_eq!(from_cookie.musickey, "Q_H_L_63k3example");
        assert!(
            from_cookie
                .cookie_header()
                .contains("qqmusic_key=Q_H_L_63k3example")
        );

        let from_json = parse_manual_credentials(
            r#"{"musicid": 987654, "musickey": "Q_H_L_abc", "refresh_token": "rt", "refresh_key": "rk"}"#,
        )
        .unwrap();
        assert_eq!(from_json.musicid, "987654");
        assert!(from_json.can_refresh());

        assert!(parse_manual_credentials("uin=0; qqmusic_key=abc").is_err());
        assert!(parse_manual_credentials("uin=12345").is_err());
    }
}

//! Kugou Music device registration, QR login, token refresh, profile lookup,
//! and manual credential parsing (Standard 1005 & Lite 3116 editions).

use super::{
    crypto::{
        self, KugouEdition, LITE_T1_IV, LITE_T1_KEY, LITE_T2_IV, LITE_T2_KEY, LOGIN_LITE_IV,
        LOGIN_LITE_KEY, LOGIN_STANDARD_IV, LOGIN_STANDARD_KEY,
    },
    validate_business_status,
};
use crate::application::{AppError, providers::http};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

const REGISTER_DEV_ENDPOINT: &str = "https://userservice.kugou.com/risk/v3/r_register_dev";
const QR_KEY_ENDPOINT: &str = "https://login-user.kugou.com/v2/qrcode";
const QR_CHECK_ENDPOINT: &str = "https://login-user.kugou.com/v2/get_userinfo_qrcode";
const LOGIN_TOKEN_ENDPOINT: &str = "https://gateway.kugou.com/v5/login_by_token";
const USER_DETAIL_ENDPOINT: &str = "https://gateway.kugou.com/v3/get_my_info";
const SRC_APP_ID: &str = "2919";
const QR_LOGIN_APP_ID: &str = "1001";
const ANDROID_USER_AGENT: &str = "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KugouDevice {
    pub mid: String,
    pub guid: String,
    pub dev: String,
    pub mac: String,
    pub dfid: String,
}

impl KugouDevice {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let guid = format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0],
            bytes[1],
            bytes[2],
            bytes[3],
            bytes[4],
            bytes[5],
            bytes[6],
            bytes[7],
            bytes[8],
            bytes[9],
            bytes[10],
            bytes[11],
            bytes[12],
            bytes[13],
            bytes[14],
            bytes[15]
        );
        let mid = crypto::calculate_mid(&guid);
        let dev = crypto::random_upper(10);
        let mut mac_bytes = [0u8; 6];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut mac_bytes);
        let mac = format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            mac_bytes[0], mac_bytes[1], mac_bytes[2], mac_bytes[3], mac_bytes[4], mac_bytes[5]
        );
        Self {
            mid,
            guid,
            dev,
            mac,
            dfid: "-".into(),
        }
    }
}

/// Encrypted secret payload stored via DPAPI in `provider_accounts.secret_ciphertext`.
#[derive(Clone, Serialize, Deserialize)]
pub struct KugouAccountSecret {
    pub edition: KugouEdition,
    pub userid: String,
    pub token: String,
    pub dfid: String,
    pub mid: String,
    pub guid: String,
    pub dev: String,
    pub mac: String,
    #[serde(default)]
    pub t1: Option<String>,
    #[serde(default)]
    pub vip_token: Option<String>,
}

impl std::fmt::Debug for KugouAccountSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KugouAccountSecret")
            .field("edition", &self.edition)
            .field("userid", &self.userid)
            .field("token", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct KugouQrChallenge {
    pub edition: KugouEdition,
    pub qrcode: String,
    pub login_url: String,
    pub device: KugouDevice,
}

#[derive(Clone, Debug)]
pub enum KugouQrPoll {
    Waiting,
    Scanned,
    Expired,
    Confirmed {
        userid: String,
        token: String,
        nickname: Option<String>,
        avatar_url: Option<String>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct KugouProfile {
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub vip_type: Option<i64>,
}

fn unix_secs() -> Result<u64, AppError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::Failed(format!("System clock is before Unix epoch: {error}")))?
        .as_secs())
}

fn unix_millis() -> Result<u64, AppError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::Failed(format!("System clock is before Unix epoch: {error}")))?
        .as_millis() as u64)
}

fn decode_kg_envelope(text: &str) -> Result<Value, AppError> {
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
        .map_err(|error| AppError::Upstream(format!("Invalid Kugou auth response: {error}")))
}

fn base_headers(
    request: reqwest::RequestBuilder,
    dfid: &str,
    mid: &str,
    clienttime: u64,
) -> reqwest::RequestBuilder {
    request
        .header("User-Agent", ANDROID_USER_AGENT)
        .header("dfid", dfid)
        .header("mid", mid)
        .header("clienttime", clienttime.to_string())
        .header("kg-rc", "1")
        .header("kg-thash", "5d816a0")
        .header("kg-rec", "1")
        .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F")
}

/// Registers a virtual Android device to obtain a server-issued `dfid`.
pub(crate) async fn register_dev(
    client: &Client,
    edition: KugouEdition,
    device: &KugouDevice,
    userid: Option<&str>,
    token: Option<&str>,
) -> Result<String, AppError> {
    let now = unix_secs()?;
    let data_map = json!({
        "availableRamSize": 4983533568_u64,
        "availableRomSize": 48114719_u64,
        "availableSDSize": 48114717_u64,
        "basebandVer": "",
        "batteryLevel": 100,
        "batteryStatus": 3,
        "brand": "Redmi",
        "buildSerial": "unknown",
        "device": "marble",
        "imei": device.guid,
        "imsi": "",
        "manufacturer": "Xiaomi",
        "uuid": device.guid,
        "accelerometer": false,
        "accelerometerValue": "",
        "gravity": false,
        "gravityValue": "",
        "gyroscope": false,
        "gyroscopeValue": "",
        "light": false,
        "lightValue": "",
        "magnetic": false,
        "magneticValue": "",
        "orientation": false,
        "orientationValue": "",
        "pressure": false,
        "pressureValue": "",
        "step_counter": false,
        "step_counterValue": "",
        "temperature": false,
        "temperatureValue": "",
    });
    let payload_bytes = serde_json::to_vec(&data_map)
        .map_err(|error| AppError::Failed(format!("Encode Kugou device payload: {error}")))?;
    let (aes_key, body_b64) = crypto::playlist_aes_encrypt(&payload_bytes)?;
    let uid_val: Value = userid
        .and_then(|u| u.parse::<u64>().ok())
        .map(Value::from)
        .unwrap_or_else(|| Value::from(0_u64));
    let p_plain = serde_json::to_vec(&json!({
        "aes": aes_key,
        "uid": uid_val,
        "token": token.unwrap_or_default(),
    }))
    .map_err(|error| AppError::Failed(format!("Encode Kugou register key: {error}")))?;
    let p = crypto::rsa_pkcs1_encrypt_hex(edition, &p_plain)?;

    let mut params = BTreeMap::from([
        ("appid".into(), edition.appid().into()),
        ("clienttime".into(), now.to_string()),
        ("clientver".into(), edition.clientver().into()),
        ("dfid".into(), device.dfid.clone()),
        ("mid".into(), device.mid.clone()),
        ("p".into(), p),
        ("part".into(), "1".into()),
        ("platid".into(), "1".into()),
        ("uuid".into(), "-".into()),
    ]);
    if let Some(u) = userid.filter(|u| !u.is_empty() && *u != "0") {
        params.insert("userid".into(), u.to_owned());
    }
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        params.insert("token".into(), t.to_owned());
    }
    let signature = crypto::android_signature_for(edition, &params, &body_b64);
    params.insert("signature".into(), signature);

    let response = base_headers(
        client.post(REGISTER_DEV_ENDPOINT),
        &device.dfid,
        &device.mid,
        now,
    )
    .query(&params)
    .header("Content-Type", "text/plain")
    .body(body_b64)
    .send()
    .await
    .map_err(|error| AppError::Upstream(format!("Kugou device registration failed: {error}")))?;

    let raw = http::decode_bytes(response, "Kugou register_dev").await?;
    let decrypted = crypto::playlist_aes_decrypt_raw(&raw, &aes_key)?;
    let payload: Value = serde_json::from_slice(&decrypted)
        .map_err(|error| AppError::Upstream(format!("Invalid Kugou register_dev JSON: {error}")))?;
    validate_business_status(&payload)?;
    payload
        .pointer("/data/dfid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "-")
        .map(str::to_owned)
        .ok_or_else(|| AppError::Upstream("Kugou register_dev did not return a dfid".into()))
}

pub(crate) async fn begin_qr_login(
    client: &Client,
    edition: KugouEdition,
) -> Result<KugouQrChallenge, AppError> {
    begin_qr_login_at(client, edition, QR_KEY_ENDPOINT, true).await
}

pub(crate) async fn begin_qr_login_at(
    client: &Client,
    edition: KugouEdition,
    endpoint: &str,
    perform_register_dev: bool,
) -> Result<KugouQrChallenge, AppError> {
    let mut device = KugouDevice::generate();
    if perform_register_dev {
        match register_dev(client, edition, &device, None, None).await {
            Ok(dfid) => device.dfid = dfid,
            Err(error) => {
                log::warn!(
                    "Kugou register_dev failed before QR login ({error}); using fallback dfid"
                );
                device.dfid = crypto::random_lower(24);
            }
        }
    }
    let now = unix_secs()?;
    let qrcode_txt = format!(
        "https://h5.kugou.com/apps/loginQRCode/html/index.html?appid={}&",
        edition.appid()
    );
    let mut params = BTreeMap::from([
        ("appid".into(), QR_LOGIN_APP_ID.into()),
        ("clienttime".into(), now.to_string()),
        ("clientver".into(), edition.clientver().into()),
        ("dfid".into(), device.dfid.clone()),
        ("mid".into(), device.mid.clone()),
        ("plat".into(), "4".into()),
        ("qrcode_txt".into(), qrcode_txt.clone()),
        ("srcappid".into(), SRC_APP_ID.into()),
        ("type".into(), "1".into()),
        ("uuid".into(), "-".into()),
    ]);
    let signature = crypto::web_signature(&params, "");
    params.insert("signature".into(), signature);

    let response = base_headers(client.get(endpoint), &device.dfid, &device.mid, now)
        .query(&params)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou QR creation failed: {error}")))?;
    let text = http::decode_text(response, "Kugou QR").await?;
    let payload = decode_kg_envelope(&text)?;
    validate_business_status(&payload)?;
    let qrcode = payload
        .pointer("/data/qrcode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| AppError::Upstream("Kugou QR response is missing qrcode key".into()))?;
    let login_url = format!("{qrcode_txt}qrcode={qrcode}");
    Ok(KugouQrChallenge {
        edition,
        qrcode,
        login_url,
        device,
    })
}

pub(crate) async fn poll_qr_login(
    client: &Client,
    challenge: &KugouQrChallenge,
) -> Result<KugouQrPoll, AppError> {
    poll_qr_login_at(client, challenge, QR_CHECK_ENDPOINT).await
}

pub(crate) async fn poll_qr_login_at(
    client: &Client,
    challenge: &KugouQrChallenge,
    endpoint: &str,
) -> Result<KugouQrPoll, AppError> {
    let now = unix_secs()?;
    let mut params = BTreeMap::from([
        ("appid".into(), challenge.edition.appid().into()),
        ("clienttime".into(), now.to_string()),
        ("clientver".into(), challenge.edition.clientver().into()),
        ("dev".into(), challenge.device.dev.clone()),
        ("dfid".into(), challenge.device.dfid.clone()),
        ("mid".into(), challenge.device.mid.clone()),
        ("plat".into(), "4".into()),
        ("qrcode".into(), challenge.qrcode.clone()),
        ("srcappid".into(), SRC_APP_ID.into()),
        ("uuid".into(), "-".into()),
    ]);
    let signature = crypto::web_signature(&params, "");
    params.insert("signature".into(), signature);

    let response = base_headers(
        client.get(endpoint),
        &challenge.device.dfid,
        &challenge.device.mid,
        now,
    )
    .query(&params)
    .send()
    .await
    .map_err(|error| AppError::Upstream(format!("Kugou QR status check failed: {error}")))?;
    let text = http::decode_text(response, "Kugou QR status").await?;
    let payload = decode_kg_envelope(&text)?;
    validate_business_status(&payload)?;
    let data = payload
        .get("data")
        .filter(|value| value.is_object())
        .ok_or_else(|| AppError::Upstream("Kugou QR status is missing data".into()))?;
    let status = data.get("status").and_then(Value::as_i64).unwrap_or(-1);
    match status {
        0 => Ok(KugouQrPoll::Expired),
        1 => Ok(KugouQrPoll::Waiting),
        2 => Ok(KugouQrPoll::Scanned),
        4 => {
            let token = data
                .get("token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| AppError::Upstream("Kugou QR confirmation missing token".into()))?;
            let userid = value_to_id(data.get("userid"))
                .ok_or_else(|| AppError::Upstream("Kugou QR confirmation missing userid".into()))?;
            let nickname = data
                .get("nickname")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            let avatar_url = data
                .get("pic")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| value.starts_with("http"))
                .map(str::to_owned);
            Ok(KugouQrPoll::Confirmed {
                userid,
                token,
                nickname,
                avatar_url,
            })
        }
        other => Err(AppError::Upstream(format!(
            "Kugou QR returned unexpected status {other}"
        ))),
    }
}

/// Refreshes or upgrades a Kugou login token via `/v5/login_by_token`.
pub(crate) async fn refresh_token(
    client: &Client,
    secret: &mut KugouAccountSecret,
) -> Result<KugouProfile, AppError> {
    refresh_token_at(client, secret, LOGIN_TOKEN_ENDPOINT).await
}

pub(crate) async fn refresh_token_at(
    client: &Client,
    secret: &mut KugouAccountSecret,
    endpoint: &str,
) -> Result<KugouProfile, AppError> {
    let now_ms = unix_millis()?;
    let now_s = now_ms / 1000;
    let is_lite = secret.edition == KugouEdition::Lite;
    let p3_plain = serde_json::to_vec(&json!({
        "clienttime": now_s,
        "token": secret.token,
    }))
    .map_err(|error| AppError::Failed(format!("Encode Kugou login p3: {error}")))?;
    let p3 = if is_lite {
        crypto::aes256_cbc_encrypt_hex(&p3_plain, LOGIN_LITE_KEY, LOGIN_LITE_IV)?
    } else {
        crypto::aes256_cbc_encrypt_hex(&p3_plain, LOGIN_STANDARD_KEY, LOGIN_STANDARD_IV)?
    };
    let (temp_key, params_cipher) = crypto::aes256_temp_encrypt_hex(b"{}")?;
    let pk_plain = serde_json::to_vec(&json!({
        "clienttime_ms": now_ms,
        "key": temp_key,
    }))
    .map_err(|error| AppError::Failed(format!("Encode Kugou login pk: {error}")))?;
    let pk = crypto::rsa_raw_encrypt_hex(secret.edition, &pk_plain)?;

    let mut body_map = serde_json::Map::new();
    body_map.insert("dfid".into(), Value::String(secret.dfid.clone()));
    body_map.insert("p3".into(), Value::String(p3));
    body_map.insert("plat".into(), Value::from(1));
    if is_lite {
        let t1_input = match secret.t1.as_deref().filter(|value| !value.is_empty()) {
            Some(prev) => format!("{prev}|{now_ms}"),
            None => format!("|{now_ms}"),
        };
        let t1 = crypto::aes256_cbc_encrypt_hex(t1_input.as_bytes(), LITE_T1_KEY, LITE_T1_IV)?;
        let t2_input = format!(
            "{}|0f607264fc6318a92b9e13c65db7cd3c|{}|{}|{now_ms}",
            secret.guid, secret.mac, secret.dev
        );
        let t2 = crypto::aes256_cbc_encrypt_hex(t2_input.as_bytes(), LITE_T2_KEY, LITE_T2_IV)?;
        body_map.insert("t1".into(), Value::String(t1));
        body_map.insert("t2".into(), Value::String(t2));
        body_map.insert("dev".into(), Value::String(secret.dev.clone()));
    } else {
        body_map.insert("t1".into(), Value::from(0));
        body_map.insert("t2".into(), Value::from(0));
    }
    body_map.insert(
        "t3".into(),
        Value::String("MCwwLDAsMCwwLDAsMCwwLDA=".into()),
    );
    body_map.insert("pk".into(), Value::String(pk));
    body_map.insert("params".into(), Value::String(params_cipher));
    body_map.insert("userid".into(), Value::String(secret.userid.clone()));
    body_map.insert("clienttime_ms".into(), Value::from(now_ms));

    let body_text = serde_json::to_string(&Value::Object(body_map))
        .map_err(|error| AppError::Failed(format!("Encode Kugou login_by_token body: {error}")))?;
    let mut query = BTreeMap::from([
        ("appid".into(), secret.edition.appid().into()),
        ("clienttime".into(), now_s.to_string()),
        ("clientver".into(), secret.edition.clientver().into()),
        ("dfid".into(), secret.dfid.clone()),
        ("mid".into(), secret.mid.clone()),
        ("token".into(), secret.token.clone()),
        ("userid".into(), secret.userid.clone()),
        ("uuid".into(), "-".into()),
    ]);
    let signature = crypto::android_signature_for(secret.edition, &query, &body_text);
    query.insert("signature".into(), signature);

    let response = base_headers(client.post(endpoint), &secret.dfid, &secret.mid, now_s)
        .header("x-router", "login.user.kugou.com")
        .header("Content-Type", "application/json")
        .query(&query)
        .body(body_text)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou token refresh failed: {error}")))?;
    let text = http::decode_text(response, "Kugou token refresh").await?;
    let payload = decode_kg_envelope(&text)?;
    validate_business_status(&payload)?;
    let Some(data) = payload.get("data").filter(|value| value.is_object()) else {
        return Err(AppError::Upstream(
            "Kugou token refresh response is missing data".into(),
        ));
    };

    if let Some(secu) = data.get("secu_params").and_then(Value::as_str)
        && !secu.trim().is_empty()
        && let Ok(plain) = crypto::aes256_temp_decrypt_hex(secu, &temp_key)
    {
        if let Ok(obj) = serde_json::from_slice::<Value>(&plain) {
            if let Some(token) = obj
                .get("token")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
            {
                secret.token = token.to_owned();
            }
            if let Some(t1) = obj
                .get("t1")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
            {
                secret.t1 = Some(t1.to_owned());
            }
        } else if let Ok(text_token) = String::from_utf8(plain)
            && !text_token.trim().is_empty()
        {
            secret.token = text_token.trim().to_owned();
        }
    }

    if let Some(token) = data
        .get("token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        secret.token = token.to_owned();
    }
    if let Some(userid) = value_to_id(data.get("userid")) {
        secret.userid = userid;
    }
    if let Some(t1) = data
        .get("t1")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        secret.t1 = Some(t1.to_owned());
    }
    if let Some(vip_token) = data
        .get("vip_token")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        secret.vip_token = Some(vip_token.to_owned());
    }

    Ok(KugouProfile {
        nickname: data
            .get("nickname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        avatar_url: data
            .get("pic")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| value.starts_with("http"))
            .map(str::to_owned),
        vip_type: data.get("vip_type").and_then(Value::as_i64),
    })
}

/// Fetches the signed-in Kugou user's nickname, avatar, and VIP flag.
pub(crate) async fn fetch_user_detail(
    client: &Client,
    secret: &KugouAccountSecret,
) -> Result<KugouProfile, AppError> {
    let now_s = unix_secs()?;
    let pk_plain = serde_json::to_vec(&json!({
        "token": secret.token,
        "clienttime": now_s,
    }))
    .map_err(|error| AppError::Failed(format!("Encode Kugou user detail p: {error}")))?;
    let p = crypto::rsa_raw_encrypt_hex(secret.edition, &pk_plain)?.to_ascii_uppercase();
    let uid_num = secret.userid.parse::<u64>().unwrap_or(0);
    let body_text = serde_json::to_string(&json!({
        "visit_time": now_s,
        "usertype": 1,
        "p": p,
        "userid": uid_num,
    }))
    .map_err(|error| AppError::Failed(format!("Encode Kugou user detail body: {error}")))?;

    let mut query = BTreeMap::from([
        ("appid".into(), secret.edition.appid().into()),
        ("clienttime".into(), now_s.to_string()),
        ("clientver".into(), secret.edition.clientver().into()),
        ("dfid".into(), secret.dfid.clone()),
        ("mid".into(), secret.mid.clone()),
        ("plat".into(), "1".into()),
        ("token".into(), secret.token.clone()),
        ("userid".into(), secret.userid.clone()),
        ("uuid".into(), "-".into()),
    ]);
    let signature = crypto::android_signature_for(secret.edition, &query, &body_text);
    query.insert("signature".into(), signature);

    let response = base_headers(
        client.post(USER_DETAIL_ENDPOINT),
        &secret.dfid,
        &secret.mid,
        now_s,
    )
    .header("x-router", "usercenter.kugou.com")
    .header("Content-Type", "application/json")
    .query(&query)
    .body(body_text)
    .send()
    .await
    .map_err(|error| AppError::Upstream(format!("Kugou user detail request failed: {error}")))?;
    let text = http::decode_text(response, "Kugou user detail").await?;
    let payload = decode_kg_envelope(&text)?;
    validate_business_status(&payload)?;
    let data = payload
        .get("data")
        .filter(|value| value.is_object())
        .ok_or_else(|| AppError::Upstream("Kugou user detail response is missing data".into()))?;
    Ok(KugouProfile {
        nickname: data
            .get("nickname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        avatar_url: data
            .get("pic")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| value.starts_with("http"))
            .map(str::to_owned),
        vip_type: data
            .get("vip_type")
            .or_else(|| data.get("is_vip"))
            .and_then(Value::as_i64),
    })
}

/// Parses manually pasted Kugou credentials (Cookie string `token=...; userid=...; dfid=...`,
/// JSON object, or `userid:token`).
pub(crate) fn parse_manual_credentials(
    edition: KugouEdition,
    raw: &str,
) -> Result<KugouAccountSecret, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "Kugou credentials must not be empty".into(),
        ));
    }

    let mut device = KugouDevice::generate();
    let mut userid: Option<String> = None;
    let mut token: Option<String> = None;
    let mut t1: Option<String> = None;
    let mut vip_token: Option<String> = None;

    if trimmed.starts_with('{') {
        let value: Value = serde_json::from_str(trimmed)
            .map_err(|error| AppError::InvalidInput(format!("Invalid Kugou JSON: {error}")))?;
        userid = value_to_id(value.get("userid").or_else(|| value.get("uid")));
        token = value
            .get("token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        if let Some(dfid) = value
            .get("dfid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            device.dfid = dfid.to_owned();
        }
        if let Some(mid) = value
            .get("mid")
            .or_else(|| value.get("KUGOU_API_MID"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            device.mid = mid.to_owned();
        }
        if let Some(guid) = value
            .get("guid")
            .or_else(|| value.get("KUGOU_API_GUID"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            device.guid = guid.to_owned();
        }
        t1 = value
            .get("t1")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        vip_token = value
            .get("vip_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
    } else if trimmed.contains('=') {
        for part in trimmed.split([';', '\n', '&']) {
            let Some((key, val)) = part.trim().split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            if val.is_empty() {
                continue;
            }
            match key {
                "userid" | "uid" | "KuGooID" => userid = Some(val.to_owned()),
                "token" => token = Some(val.to_owned()),
                "dfid" | "kg_dfid" => device.dfid = val.to_owned(),
                "mid" | "kg_mid" | "KUGOU_API_MID" => device.mid = val.to_owned(),
                "guid" | "KUGOU_API_GUID" => device.guid = val.to_owned(),
                "dev" | "KUGOU_API_DEV" => device.dev = val.to_owned(),
                "t1" => t1 = Some(val.to_owned()),
                "vip_token" => vip_token = Some(val.to_owned()),
                _ => {}
            }
        }
    } else if let Some((u, t)) = trimmed.split_once(':') {
        let u = u.trim();
        let t = t.trim();
        if !u.is_empty() && !t.is_empty() {
            userid = Some(u.to_owned());
            token = Some(t.to_owned());
        }
    }

    let userid = userid
        .filter(|value| value.bytes().all(|b| b.is_ascii_digit()) && value != "0")
        .ok_or_else(|| {
            AppError::InvalidInput("Kugou credentials must include a numeric userid".into())
        })?;
    let token = token.filter(|value| !value.is_empty()).ok_or_else(|| {
        AppError::InvalidInput("Kugou credentials must include a non-empty token".into())
    })?;

    Ok(KugouAccountSecret {
        edition,
        userid,
        token,
        dfid: device.dfid,
        mid: device.mid,
        guid: device.guid,
        dev: device.dev,
        mac: device.mac,
        t1,
        vip_token,
    })
}

fn value_to_id(value: Option<&Value>) -> Option<String> {
    let value = value?;
    if let Some(num) = value.as_u64().filter(|num| *num > 0) {
        return Some(num.to_string());
    }
    if let Some(num) = value.as_i64().filter(|num| *num > 0) {
        return Some(num.to_string());
    }
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != "0")
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::test_support::serve_http_once;

    #[test]
    fn parses_cookie_json_and_colon_manual_credentials() {
        let from_cookie = parse_manual_credentials(
            KugouEdition::Lite,
            "userid=987654; token=abc123token; dfid=mydfid123; mid=1234567890",
        )
        .unwrap();
        assert_eq!(from_cookie.edition, KugouEdition::Lite);
        assert_eq!(from_cookie.userid, "987654");
        assert_eq!(from_cookie.token, "abc123token");
        assert_eq!(from_cookie.dfid, "mydfid123");
        assert_eq!(from_cookie.mid, "1234567890");

        let from_json = parse_manual_credentials(
            KugouEdition::Standard,
            r#"{"userid": 12345, "token": "tok999"}"#,
        )
        .unwrap();
        assert_eq!(from_json.userid, "12345");
        assert_eq!(from_json.token, "tok999");

        let from_pair = parse_manual_credentials(KugouEdition::Lite, "4242:secret_tok").unwrap();
        assert_eq!(from_pair.userid, "4242");
        assert_eq!(from_pair.token, "secret_tok");

        assert!(parse_manual_credentials(KugouEdition::Lite, "token=onlytoken").is_err());
        assert!(parse_manual_credentials(KugouEdition::Lite, "userid=0; token=abc").is_err());
    }

    #[tokio::test]
    async fn qr_begin_and_poll_handle_confirmed_payload() {
        let (create_url, create_server) = serve_http_once(
            200,
            r#"{"error_code":0,"status":1,"data":{"qrcode":"qr-key-123"}}"#,
        );
        let challenge = begin_qr_login_at(&Client::new(), KugouEdition::Lite, &create_url, false)
            .await
            .unwrap();
        assert_eq!(challenge.qrcode, "qr-key-123");
        assert!(challenge.login_url.contains("appid=3116"));
        assert!(challenge.login_url.contains("qrcode=qr-key-123"));
        let _ = create_server.join().unwrap();

        let (poll_url, poll_server) = serve_http_once(
            200,
            r#"{"error_code":0,"status":1,"data":{"status":4,"userid":778899,"token":"tok-ok","nickname":"Alice","pic":"https://img.example/a.png"}}"#,
        );
        let poll = poll_qr_login_at(&Client::new(), &challenge, &poll_url)
            .await
            .unwrap();
        let _ = poll_server.join().unwrap();
        assert!(matches!(
            poll,
            KugouQrPoll::Confirmed {
                userid,
                token,
                nickname: Some(nick),
                ..
            } if userid == "778899" && token == "tok-ok" && nick == "Alice"
        ));
    }
}

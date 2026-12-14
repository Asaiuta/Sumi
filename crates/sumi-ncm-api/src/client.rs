use std::{
    collections::HashMap,
    future::Future,
    net::Ipv4Addr,
    sync::{
        Arc, RwLock as StdRwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rand::Rng;
use reqwest::{
    StatusCode,
    header::{CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, REFERER, USER_AGENT},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::{
    NcmScrobbleReport, crypto,
    error::NcmApiError,
    ncbl,
    xeapi::{self, XeapiPublicKey},
};

const WEB_DOMAIN: &str = "https://music.163.com";
const WEB_LOG_DOMAIN: &str = "https://clientlogusf.music.163.com";
const API_DOMAIN: &str = "https://interface.music.163.com";
const EAPI_DOMAIN: &str = "https://interfacepc.music.163.com";
const XEAPI_DOMAIN: &str = "https://interface3.music.163.com";
const NCM_REDIRECT_HOSTS: &[&str] = &[
    "music.163.com",
    "interface.music.163.com",
    "interfacepc.music.163.com",
    "interface3.music.163.com",
    "clientlogusf.music.163.com",
    "clientlog3.music.163.com",
];

fn trusted_ncm_redirect(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| NCM_REDIRECT_HOSTS.contains(&host))
}

pub fn ncm_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if trusted_ncm_redirect(attempt.url()) && attempt.previous().len() < 5 {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}
const NCBL_LOG_URL: &str =
    "https://clientlog3.music.163.com/api/clientlog/encrypt/upload?multiupload=true";
const XEAPI_USER_AGENT: &str = "NeteaseMusic/9.5.61.260802021928(9005061);Dalvik/2.1.0 (Linux; U; Android 12; HBN-AL00 Build/cd737a2.0)";
const WEAPI_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 Edg/124.0.0.0";
const EAPI_USER_AGENT: &str = "NeteaseMusic 9.0.90/5038 (iPhone; iOS 16.2; zh_CN)";
const SPECIAL_STATUS_CODES: [i64; 8] = [201, 302, 400, 502, 800, 801, 802, 803];
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_XEAPI_JSON_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NcmCrypto {
    Weapi,
    #[default]
    Eapi,
    Xeapi,
    Linuxapi,
    Api,
}

#[derive(Debug, Clone, Default)]
pub struct NcmRequestOptions {
    pub crypto: NcmCrypto,
    pub cookie: Option<String>,
    pub e_r: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NcmApiResponse {
    pub status: i64,
    pub body: Value,
    #[serde(default)]
    pub cookie: Vec<String>,
}

#[derive(Clone)]
pub struct NcmApiClient {
    http: Arc<StdRwLock<reqwest::Client>>,
    real_ip: Arc<Ipv4Addr>,
    real_ip_enabled: Arc<AtomicBool>,
    device_id: Arc<String>,
    wnmcid: Arc<String>,
    xeapi: Arc<Mutex<XeapiCache>>,
}

#[derive(Default)]
struct XeapiCache {
    public_key: Option<XeapiPublicKey>,
    session_id: String,
    session_key: Option<String>,
    account_fingerprint: Option<[u8; 32]>,
    account_initialized: bool,
    next_request_id: u64,
    latest_session_request: u64,
}

struct XeapiMaterial {
    public_key: XeapiPublicKey,
    session_id: String,
    session_key: Option<String>,
    account_fingerprint: Option<[u8; 32]>,
    request_id: u64,
}

impl NcmApiClient {
    pub fn new() -> Result<Self, NcmApiError> {
        let http = reqwest::Client::builder()
            .redirect(ncm_redirect_policy())
            .build()?;
        Ok(Self {
            http: Arc::new(StdRwLock::new(http)),
            real_ip: Arc::new(generate_fake_mainland_china_ip()),
            real_ip_enabled: Arc::new(AtomicBool::new(false)),
            device_id: Arc::new(random_device_id()),
            wnmcid: Arc::new(generate_wnmcid()),
            xeapi: Arc::new(Mutex::new(XeapiCache::default())),
        })
    }

    /// Replace the HTTP transport for this client and all of its clones.
    /// Requests already in flight keep their own reference to the old client.
    pub fn set_http_client(&self, client: reqwest::Client) {
        *self
            .http
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = client;
    }

    /// Enable or disable the generated Mainland China IP headers.
    pub fn set_real_ip_enabled(&self, enabled: bool) {
        self.real_ip_enabled.store(enabled, Ordering::Release);
    }

    fn real_ip(&self) -> Option<Ipv4Addr> {
        self.real_ip_enabled
            .load(Ordering::Acquire)
            .then_some(*self.real_ip)
    }

    fn http_client(&self) -> reqwest::Client {
        self.http
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub async fn request(
        &self,
        uri: &str,
        data: Value,
        options: NcmRequestOptions,
    ) -> Result<NcmApiResponse, NcmApiError> {
        self.request_with_web_log_domain(uri, data, options, false)
            .await
    }

    /// Send a web API request to the dedicated feedback log host. NCM web-log
    /// reports use the same WeAPI payload as other web endpoints, but Netease
    /// routes this endpoint through a separate domain.
    pub async fn request_web_log(
        &self,
        uri: &str,
        data: Value,
        options: NcmRequestOptions,
    ) -> Result<NcmApiResponse, NcmApiError> {
        self.request_with_web_log_domain(uri, data, options, true)
            .await
    }

    async fn request_with_web_log_domain(
        &self,
        uri: &str,
        data: Value,
        options: NcmRequestOptions,
        use_web_log_domain: bool,
    ) -> Result<NcmApiResponse, NcmApiError> {
        let endpoint = api_endpoint(uri)?;
        let request_cookies = parse_cookie(options.cookie.as_deref().unwrap_or_default());
        let mut cookies = prepare_cookies(request_cookies, &self.device_id, &self.wnmcid, uri);
        let account_fingerprint = account_fingerprint(&cookies);
        let csrf_token = cookies.get("__csrf").cloned().unwrap_or_default();
        let mut headers = HeaderMap::new();
        let (url, form, xeapi_material) = match options.crypto {
            NcmCrypto::Weapi => {
                let mut data = data;
                insert_field(&mut data, "csrf_token", Value::String(csrf_token))?;
                let form = crypto::encrypt_weapi(&data)?;
                insert_header(&mut headers, USER_AGENT.as_str(), WEAPI_USER_AGENT)?;
                insert_header(&mut headers, REFERER.as_str(), WEB_DOMAIN)?;
                insert_header(&mut headers, COOKIE.as_str(), &cookie_header(&cookies))?;
                let domain = if use_web_log_domain {
                    WEB_LOG_DOMAIN
                } else {
                    WEB_DOMAIN
                };
                (format!("{domain}/weapi/{endpoint}"), form, None)
            }
            NcmCrypto::Eapi => {
                let header_fields = eapi_header_fields(&cookies);
                let mut data = data;
                insert_field(&mut data, "header", Value::Object(header_fields.clone()))?;
                insert_field(&mut data, "e_r", Value::Bool(options.e_r.unwrap_or(false)))?;
                let form = crypto::encrypt_eapi(uri, &data)?;
                insert_header(&mut headers, USER_AGENT.as_str(), EAPI_USER_AGENT)?;
                insert_header(
                    &mut headers,
                    COOKIE.as_str(),
                    &cookie_header_values(&header_fields),
                )?;
                (format!("{EAPI_DOMAIN}/eapi/{endpoint}"), form, None)
            }
            NcmCrypto::Xeapi => {
                let xeapi_cookies = prepare_xeapi_cookies(&mut cookies);
                let material = self.xeapi_material(account_fingerprint).await?;
                let form = xeapi::encrypt_xeapi(
                    uri,
                    &data,
                    &material.public_key,
                    &material.session_id,
                    material.session_key.as_deref(),
                    "android",
                )?;
                let device_id = xeapi_cookies
                    .get("deviceId")
                    .map(String::as_str)
                    .unwrap_or(&self.device_id);
                let build_version = xeapi_cookies
                    .get("buildver")
                    .cloned()
                    .unwrap_or_else(unix_timestamp_seconds);
                insert_header(&mut headers, USER_AGENT.as_str(), XEAPI_USER_AGENT)?;
                insert_header(
                    &mut headers,
                    COOKIE.as_str(),
                    &cookie_header(&xeapi_cookies),
                )?;
                insert_header(&mut headers, "X-Client-Enc-State", "ENCRYPTED")?;
                insert_header(&mut headers, "x-aeapi", "true")?;
                insert_header(&mut headers, "x-deviceid", device_id)?;
                insert_header(&mut headers, "x-os", "android")?;
                insert_header(&mut headers, "x-osver", "16")?;
                insert_header(&mut headers, "x-appver", "9.1.65")?;
                insert_header(&mut headers, "x-sdeviceid", device_id)?;
                insert_header(&mut headers, "x-buildver", &build_version)?;
                if let Some(music_u) = xeapi_cookies.get("MUSIC_U") {
                    insert_header(&mut headers, "x-music-u", music_u)?;
                }
                (
                    format!("{XEAPI_DOMAIN}/xeapi/{endpoint}"),
                    form,
                    Some(material),
                )
            }
            NcmCrypto::Linuxapi => {
                let linux_data = json!({
                    "method": "POST",
                    "url": format!("{WEB_DOMAIN}{uri}"),
                    "params": data,
                });
                let form = crypto::encrypt_linuxapi(&linux_data)?;
                insert_header(&mut headers, USER_AGENT.as_str(), WEAPI_USER_AGENT)?;
                insert_header(&mut headers, COOKIE.as_str(), &cookie_header(&cookies))?;
                (format!("{WEB_DOMAIN}/api/linux/forward"), form, None)
            }
            NcmCrypto::Api => {
                insert_header(&mut headers, USER_AGENT.as_str(), EAPI_USER_AGENT)?;
                insert_header(&mut headers, COOKIE.as_str(), &cookie_header(&cookies))?;
                (format!("{API_DOMAIN}{uri}"), form_fields(&data)?, None)
            }
        };

        insert_real_ip_headers(&mut headers, self.real_ip())?;
        let http = self.http_client();
        let response = http.post(url).headers(headers).form(&form).send().await?;
        let http_status = response.status();
        let response_content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let response_cookies = response_cookies(response.headers());
        let session_headers = if xeapi_material.is_some() {
            Some((
                response
                    .headers()
                    .get("x-encr-ssid")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
                response
                    .headers()
                    .get("x-encr-sskey")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
            ))
        } else {
            None
        };
        let bytes = read_bounded_response(response, MAX_RESPONSE_BYTES).await?;
        let body = match options.crypto {
            NcmCrypto::Xeapi => xeapi::decrypt_response(&bytes, MAX_XEAPI_JSON_BYTES)?,
            NcmCrypto::Eapi if options.e_r.unwrap_or(false) => {
                crypto::decrypt_eapi_response(&bytes)?
            }
            _ => decode_json_response(uri, http_status.as_u16(), response_content_type, &bytes)?,
        };
        if !body.is_object() {
            return Err(NcmApiError::InvalidResponse);
        }
        if let (Some(material), Some((Some(session_id), Some(session_key)))) =
            (xeapi_material, session_headers)
        {
            self.update_xeapi_session(material, session_id, session_key)
                .await;
        }

        let api_code = read_api_code(&body);
        let effective_code = api_code.unwrap_or(i64::from(http_status.as_u16()));
        let succeeded = if use_web_log_domain {
            is_web_log_success(http_status, &body)
        } else {
            is_success_status(http_status, effective_code)
        };
        if !succeeded {
            let message = body
                .get("msg")
                .and_then(Value::as_str)
                .or_else(|| body.get("message").and_then(Value::as_str))
                .unwrap_or("Unknown error")
                .to_owned();
            return Err(NcmApiError::Api {
                http_status: http_status.as_u16(),
                api_code,
                message,
            });
        }

        Ok(NcmApiResponse {
            status: 200,
            body,
            cookie: response_cookies,
        })
    }

    /// Submit a playback report through the manually selected NCBL v3 log
    /// protocol. The upload acknowledgment means the encrypted log file was
    /// accepted by the service; it does not prove that listen counts changed.
    pub async fn scrobble_ncbl(
        &self,
        cookie: &str,
        report: &NcmScrobbleReport,
    ) -> Result<NcmApiResponse, NcmApiError> {
        report.validate()?;
        let report = report.normalized();
        let request_cookies = parse_cookie(cookie);
        let supplied_app_version = request_cookies.contains_key("appver");
        let mut cookies = prepare_cookies(
            request_cookies,
            &self.device_id,
            &self.wnmcid,
            "/api/clientlog/encrypt/upload",
        );
        require_ncbl_login(&cookies)?;
        if !supplied_app_version {
            cookies.insert("appver".into(), "3.1.37".into());
        }
        cookies
            .entry("versioncode".into())
            .or_insert_with(|| "205354".into());
        cookies.entry("JSESSIONID-WYYY".into()).or_default();
        cookies.entry("clientSign".into()).or_default();
        cookies.entry("mode".into()).or_default();

        let timestamp = unix_timestamp_seconds().parse::<u64>().unwrap_or_default();
        let channel = cookies
            .get("channel")
            .map(String::as_str)
            .unwrap_or("netease");
        let vip_type = cookies.get("vipType").map(String::as_str).unwrap_or("");
        let (plv_body, pld_body) = ncbl::playback_records(timestamp, &report, channel, vip_type)
            .map_err(NcmApiError::Crypto)?;
        let meta = ncbl_meta(&cookies);
        let plv_file = ncbl_file_name();
        let pld_file = ncbl_file_name();
        let plv_response = self
            .upload_ncbl_file(&meta, &plv_body, &cookies, &plv_file)
            .await?;
        if !ncbl_upload_succeeded(&plv_response.0, &plv_response.1, &plv_file) {
            return Err(ncbl_upload_error(&plv_response.0, &plv_response.1));
        }
        let pld_response = self
            .upload_ncbl_file(&meta, &pld_body, &cookies, &pld_file)
            .await?;
        if !ncbl_upload_succeeded(&pld_response.0, &pld_response.1, &pld_file) {
            return Err(ncbl_upload_error(&pld_response.0, &pld_response.1));
        }
        Ok(NcmApiResponse {
            status: pld_response.0.as_u16() as i64,
            body: pld_response.1,
            cookie: Vec::new(),
        })
    }

    async fn upload_ncbl_file(
        &self,
        meta: &Value,
        body: &[u8],
        cookies: &HashMap<String, String>,
        file_name: &str,
    ) -> Result<(StatusCode, Value), NcmApiError> {
        let meta = serde_json::to_vec(meta)?;
        let payload = ncbl::encrypt(&meta, body).map_err(NcmApiError::Crypto)?;
        let boundary = format!("SumiNCBL{}", hex::encode(rand::random::<[u8; 16]>()));
        let multipart = ncbl::multipart_body(&boundary, file_name, &payload);
        let mut headers = HeaderMap::new();
        insert_header(
            &mut headers,
            CONTENT_TYPE.as_str(),
            &format!("multipart/form-data; boundary={boundary}"),
        )?;
        insert_header(&mut headers, REFERER.as_str(), WEB_DOMAIN)?;
        insert_header(
            &mut headers,
            USER_AGENT.as_str(),
            "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 NeteaseMusicDesktop/3.1.29.205117",
        )?;
        insert_header(&mut headers, "Accept-Language", "zh-CN,zh;q=0.8")?;
        insert_header(&mut headers, COOKIE.as_str(), &cookie_header(cookies))?;
        insert_real_ip_headers(&mut headers, self.real_ip())?;
        let http = self.http_client();
        let response = retry_ncbl_upload(|| {
            http.post(NCBL_LOG_URL)
                .headers(headers.clone())
                .timeout(Duration::from_secs(15))
                .body(multipart.clone())
                .send()
        })
        .await?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let bytes = read_bounded_response(response, MAX_RESPONSE_BYTES).await?;
        let value = decode_json_response(NCBL_LOG_URL, status.as_u16(), content_type, &bytes)?;
        Ok((status, value))
    }

    async fn xeapi_material(
        &self,
        account_fingerprint: Option<[u8; 32]>,
    ) -> Result<XeapiMaterial, NcmApiError> {
        let mut cache = self.xeapi.lock().await;
        if cache.account_initialized && cache.account_fingerprint != account_fingerprint {
            cache.session_id.clear();
            cache.session_key = None;
            cache.latest_session_request = 0;
        }
        cache.account_initialized = true;
        cache.account_fingerprint = account_fingerprint;

        if cache.public_key.is_none() {
            let current_version = String::new();
            cache.public_key = Some(self.fetch_xeapi_public_key(&current_version).await?);
        }

        cache.next_request_id = cache.next_request_id.wrapping_add(1);
        let request_id = cache.next_request_id;
        Ok(XeapiMaterial {
            public_key: cache
                .public_key
                .clone()
                .expect("public key initialized above"),
            session_id: cache.session_id.clone(),
            session_key: cache.session_key.clone(),
            account_fingerprint,
            request_id,
        })
    }

    async fn fetch_xeapi_public_key(
        &self,
        current_version: &str,
    ) -> Result<XeapiPublicKey, NcmApiError> {
        let nonce = generate_nonce();
        let timestamp = unix_timestamp_millis();
        let data = HashMap::from([
            ("appVersion".to_owned(), "9.5.61".to_owned()),
            ("currentKeyVersion".to_owned(), current_version.to_owned()),
            ("deviceId".to_owned(), (*self.device_id).clone()),
            ("nonce".to_owned(), nonce.clone()),
            ("os".to_owned(), "android".to_owned()),
            ("requestType".to_owned(), "active".to_owned()),
            ("signature".to_owned(), xeapi::sign(&timestamp, &nonce)),
            ("t1".to_owned(), String::new()),
            ("t2".to_owned(), String::new()),
            ("timestamp".to_owned(), timestamp),
            ("uid".to_owned(), String::new()),
        ]);
        let cookie = format!("deviceId={}", urlencoding::encode(&self.device_id));
        let mut headers = HeaderMap::new();
        insert_header(&mut headers, USER_AGENT.as_str(), XEAPI_USER_AGENT)?;
        insert_header(&mut headers, COOKIE.as_str(), &cookie)?;
        insert_real_ip_headers(&mut headers, self.real_ip())?;
        let http = self.http_client();
        let response = http
            .post(format!("{API_DOMAIN}/api/bsr/sk/get"))
            .headers(headers)
            .timeout(std::time::Duration::from_secs(8))
            .form(&data)
            .send()
            .await?;
        let http_status = response.status();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let bytes = read_bounded_response(response, MAX_RESPONSE_BYTES).await?;
        let body = decode_json_response(
            "/api/bsr/sk/get",
            http_status.as_u16(),
            content_type,
            &bytes,
        )?;
        let payload = body.get("data").ok_or(NcmApiError::InvalidResponse)?;
        let code = read_api_code(&body);
        if code != Some(200) || !http_status.is_success() {
            return Err(NcmApiError::Api {
                http_status: http_status.as_u16(),
                api_code: code,
                message: body
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("XEAPI public key request failed")
                    .to_owned(),
            });
        }
        let encrypted_key = payload
            .get("encryptedData")
            .and_then(Value::as_str)
            .ok_or(NcmApiError::InvalidResponse)?;
        verify_xeapi_response_signature(payload, &nonce)?;
        let key = xeapi::decrypt_public_key(encrypted_key)?;
        if key.sk.is_empty() {
            return Err(NcmApiError::Crypto(
                "XEAPI key response omitted its server key".into(),
            ));
        }
        Ok(key)
    }

    async fn update_xeapi_session(
        &self,
        material: XeapiMaterial,
        session_id: String,
        session_key: String,
    ) {
        let mut cache = self.xeapi.lock().await;
        if cache.account_fingerprint == material.account_fingerprint
            && material.request_id >= cache.latest_session_request
        {
            cache.latest_session_request = material.request_id;
            cache.session_id = session_id;
            cache.session_key = Some(session_key);
        }
    }
}

fn verify_xeapi_response_signature(payload: &Value, nonce: &str) -> Result<(), NcmApiError> {
    let timestamp = response_timestamp_text(payload.get("timestamp")).ok_or_else(|| {
        NcmApiError::Crypto("XEAPI key response omitted a valid timestamp".into())
    })?;
    let signature = payload
        .get("signature")
        .and_then(Value::as_str)
        .ok_or_else(|| NcmApiError::Crypto("XEAPI key response omitted signature".into()))?;
    if xeapi::sign(&timestamp, nonce) != signature {
        return Err(NcmApiError::Crypto(
            "XEAPI key response signature mismatch".into(),
        ));
    }
    Ok(())
}

fn response_timestamp_text(value: Option<&Value>) -> Option<String> {
    match value {
        None | Some(Value::Null) => Some(String::new()),
        Some(Value::String(timestamp)) => Some(timestamp.clone()),
        Some(Value::Number(timestamp)) => timestamp
            .as_i64()
            .map(|timestamp| timestamp.to_string())
            .or_else(|| timestamp.as_u64().map(|timestamp| timestamp.to_string()))
            .or_else(|| timestamp.as_f64().map(|timestamp| timestamp.to_string())),
        Some(_) => None,
    }
}

fn api_endpoint(uri: &str) -> Result<&str, NcmApiError> {
    uri.strip_prefix("/api/")
        .filter(|endpoint| !endpoint.is_empty())
        .ok_or_else(|| NcmApiError::InvalidRequest("endpoint path must start with /api/".into()))
}

fn prepare_cookies(
    mut cookies: HashMap<String, String>,
    device_id: &str,
    wnmcid: &str,
    uri: &str,
) -> HashMap<String, String> {
    let nuid = random_hex(16);
    let (os, app_version, os_version, channel) = host_configuration();
    let timestamp = unix_timestamp_millis();
    cookies
        .entry("__remember_me".into())
        .or_insert_with(|| "true".into());
    cookies
        .entry("ntes_kaola_ad".into())
        .or_insert_with(|| "1".into());
    cookies
        .entry("_ntes_nnid".into())
        .or_insert_with(|| format!("{nuid},{timestamp}"));
    cookies.entry("_ntes_nuid".into()).or_insert(nuid);
    cookies
        .entry("WNMCID".into())
        .or_insert_with(|| wnmcid.to_owned());
    cookies
        .entry("WEVNSM".into())
        .or_insert_with(|| "1.0.0".into());
    cookies
        .entry("osver".into())
        .or_insert_with(|| os_version.into());
    cookies
        .entry("deviceId".into())
        .or_insert_with(|| device_id.to_owned());
    cookies.entry("os".into()).or_insert_with(|| os.into());
    cookies
        .entry("channel".into())
        .or_insert_with(|| channel.into());
    cookies
        .entry("appver".into())
        .or_insert_with(|| app_version.into());
    if !uri.contains("login") {
        cookies
            .entry("NMTID".into())
            .or_insert_with(|| random_hex(8));
    }
    cookies
}

async fn read_bounded_response(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, NcmApiError> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(NcmApiError::ResponseTooLarge { limit });
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        append_bounded_chunk(&mut body, &chunk, limit)?;
    }
    Ok(body)
}

fn append_bounded_chunk(body: &mut Vec<u8>, chunk: &[u8], limit: usize) -> Result<(), NcmApiError> {
    if chunk.len() > limit.saturating_sub(body.len()) {
        return Err(NcmApiError::ResponseTooLarge { limit });
    }
    body.extend_from_slice(chunk);
    Ok(())
}

fn decode_json_response(
    path: &str,
    http_status: u16,
    content_type: Option<String>,
    bytes: &[u8],
) -> Result<Value, NcmApiError> {
    serde_json::from_slice(bytes).map_err(|source| NcmApiError::ResponseDecode {
        path: path.to_owned(),
        http_status,
        content_type,
        body_bytes: bytes.len(),
        source,
    })
}

fn prepare_xeapi_cookies(cookies: &mut HashMap<String, String>) -> HashMap<String, String> {
    let mut xeapi_cookies = cookies.clone();
    xeapi_cookies.insert("os".into(), "android".into());
    xeapi_cookies.insert("osver".into(), "16".into());
    xeapi_cookies.insert("appver".into(), "9.1.65".into());
    xeapi_cookies
        .entry("buildver".into())
        .or_insert_with(unix_timestamp_seconds);
    if let Some(device_id) = cookies.get("deviceId") {
        xeapi_cookies
            .entry("sDeviceId".into())
            .or_insert_with(|| device_id.clone());
    }
    if let Some(device_id) = xeapi_cookies.get("deviceId").cloned() {
        xeapi_cookies.entry("sDeviceId".into()).or_insert(device_id);
    }
    *cookies = xeapi_cookies.clone();
    xeapi_cookies
}

fn eapi_header_fields(cookies: &HashMap<String, String>) -> Map<String, Value> {
    let now_seconds = unix_timestamp_seconds();
    let request_id = format!(
        "{}_{}",
        unix_timestamp_millis(),
        rand::thread_rng().gen_range(0..1000)
    );
    let mut fields = Map::new();
    for key in [
        "osver",
        "deviceId",
        "os",
        "appver",
        "mobilename",
        "channel",
        "__csrf",
    ] {
        fields.insert(
            key.into(),
            Value::String(cookies.get(key).cloned().unwrap_or_default()),
        );
    }
    fields.insert(
        "versioncode".into(),
        Value::String(
            cookies
                .get("versioncode")
                .cloned()
                .unwrap_or_else(|| "140".into()),
        ),
    );
    fields.insert(
        "buildver".into(),
        Value::String(cookies.get("buildver").cloned().unwrap_or(now_seconds)),
    );
    fields.insert(
        "resolution".into(),
        Value::String(
            cookies
                .get("resolution")
                .cloned()
                .unwrap_or_else(|| "1920x1080".into()),
        ),
    );
    fields.insert("requestId".into(), Value::String(request_id));
    for key in ["MUSIC_U", "MUSIC_A", "NMTID"] {
        if let Some(value) = cookies.get(key) {
            fields.insert(key.into(), Value::String(value.clone()));
        }
    }
    fields
}

fn ncbl_meta(cookies: &HashMap<String, String>) -> Value {
    let value = |key: &str| cookies.get(key).map(String::as_str).unwrap_or_default();
    let app_version = value("appver");
    let app_version_code = value("versioncode");
    json!({
        "JSESSIONID-WYYY": value("JSESSIONID-WYYY"),
        "MUSIC_U": value("MUSIC_U"),
        "NMTID": value("NMTID"),
        "WEVNSM": value("WEVNSM"),
        "WNMCID": value("WNMCID"),
        "__csrf": value("__csrf"),
        "_iuqxldmzr_": "33",
        "_ntes_nnid": value("_ntes_nnid"),
        "_ntes_nuid": value("_ntes_nuid"),
        "appver": format!("{app_version}.{app_version_code}"),
        "channel": value("channel"),
        "clientSign": value("clientSign"),
        "deviceId": value("deviceId"),
        "mode": value("mode"),
        "ntes_kaola_ad": "1",
        "os": value("os"),
        "osver": value("osver")
    })
}

fn require_ncbl_login(cookies: &HashMap<String, String>) -> Result<(), NcmApiError> {
    if cookies.get("MUSIC_U").is_none_or(String::is_empty) {
        return Err(NcmApiError::InvalidRequest(
            "NCBL scrobbling requires a MUSIC_U session".into(),
        ));
    }
    Ok(())
}

fn ncbl_file_name() -> String {
    let number = rand::thread_rng().gen_range(10_000..100_000);
    let suffix = rand::random::<u32>().max(1);
    format!("op_{number}_0_{suffix}")
}

fn ncbl_upload_succeeded(status: &StatusCode, body: &Value, file_name: &str) -> bool {
    status.is_success()
        && read_api_code(body) == Some(200)
        && body
            .get("data")
            .and_then(|data| data.get("successfiles"))
            .and_then(Value::as_array)
            .is_some_and(|files| files.iter().any(|file| file.as_str() == Some(file_name)))
}

fn ncbl_upload_error(status: &StatusCode, body: &Value) -> NcmApiError {
    let message = body
        .get("msg")
        .and_then(Value::as_str)
        .or_else(|| body.get("message").and_then(Value::as_str))
        .unwrap_or("NCBL log file was not accepted")
        .to_owned();
    NcmApiError::Api {
        http_status: status.as_u16(),
        api_code: read_api_code(body),
        message,
    }
}

async fn retry_ncbl_upload<T, E, F, Fut>(mut upload: F) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    for attempt in 1_u64..=3 {
        match upload().await {
            Ok(response) => return Ok(response),
            Err(error) if attempt == 3 => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(attempt * 200)).await,
        }
    }
    unreachable!("the bounded NCBL retry loop always returns")
}

pub(crate) fn parse_cookie(cookie: &str) -> HashMap<String, String> {
    cookie
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect()
}

fn cookie_header(cookies: &HashMap<String, String>) -> String {
    cookies
        .iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                urlencoding::encode(key),
                urlencoding::encode(value)
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn cookie_header_values(cookies: &Map<String, Value>) -> String {
    cookies
        .iter()
        .filter_map(|(key, value)| value.as_str().map(|value| (key, value)))
        .map(|(key, value)| {
            format!(
                "{}={}",
                urlencoding::encode(key),
                urlencoding::encode(value)
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn insert_field(data: &mut Value, key: &str, value: Value) -> Result<(), NcmApiError> {
    data.as_object_mut()
        .ok_or_else(|| NcmApiError::InvalidRequest("request body must be a JSON object".into()))?
        .insert(key.to_owned(), value);
    Ok(())
}

fn insert_header(
    headers: &mut HeaderMap,
    key: &'static str,
    value: &str,
) -> Result<(), NcmApiError> {
    let name = reqwest::header::HeaderName::from_bytes(key.as_bytes())
        .map_err(|error| NcmApiError::InvalidRequest(error.to_string()))?;
    headers.insert(name, HeaderValue::from_str(value)?);
    Ok(())
}

fn insert_real_ip_headers(
    headers: &mut HeaderMap,
    real_ip: Option<Ipv4Addr>,
) -> Result<(), NcmApiError> {
    if let Some(real_ip) = real_ip {
        let real_ip = real_ip.to_string();
        insert_header(headers, "X-Real-IP", &real_ip)?;
    }
    Ok(())
}

fn form_fields(data: &Value) -> Result<HashMap<String, String>, NcmApiError> {
    let fields = data
        .as_object()
        .ok_or_else(|| NcmApiError::InvalidRequest("request body must be a JSON object".into()))?;
    Ok(fields
        .iter()
        .map(|(key, value)| {
            let value = match value {
                Value::String(value) => value.clone(),
                Value::Null => String::new(),
                value => value.to_string(),
            };
            (key.clone(), value)
        })
        .collect())
}

fn response_cookies(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .map(|value| value.replace("; Domain=.music.163.com", ""))
        .collect()
}

fn read_api_code(body: &Value) -> Option<i64> {
    body.get("code")
        .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()))
}

fn is_success_status(http_status: StatusCode, api_code: i64) -> bool {
    api_code == 200
        || SPECIAL_STATUS_CODES.contains(&api_code)
        || (readable_http_success(http_status) && api_code == i64::from(http_status.as_u16()))
}

/// SPlayer treats web-log reports as successful only for HTTP 200 plus an
/// explicit API `code: 200` or NetEase's documented `data: "success"` body.
/// The generic client intentionally accepts additional platform codes for
/// endpoints where those codes represent usable responses.
fn is_web_log_success(http_status: StatusCode, body: &Value) -> bool {
    http_status == StatusCode::OK
        && (read_api_code(body) == Some(200)
            || body.get("data").and_then(Value::as_str) == Some("success"))
}

fn readable_http_success(status: StatusCode) -> bool {
    status.is_success()
}

fn account_fingerprint(cookies: &HashMap<String, String>) -> Option<[u8; 32]> {
    let credential = cookies.get("MUSIC_U").or_else(|| cookies.get("MUSIC_A"))?;
    Some(Sha256::digest(credential.as_bytes()).into())
}

fn random_device_id() -> String {
    let mut rng = rand::thread_rng();
    (0..52)
        .map(|_| b"0123456789ABCDEF"[rng.gen_range(0..16)] as char)
        .collect()
}

fn generate_fake_mainland_china_ip() -> Ipv4Addr {
    const PREFIXES: [(u8, u8); 8] = [
        (116, 25),
        (121, 8),
        (120, 36),
        (39, 144),
        (117, 136),
        (223, 104),
        (171, 8),
        (182, 140),
    ];
    let mut rng = rand::thread_rng();
    let (first, second) = PREFIXES[rng.gen_range(0..PREFIXES.len())];
    Ipv4Addr::new(
        first,
        second,
        rng.gen_range(0..=255),
        rng.gen_range(1..=254),
    )
}

fn random_hex(length: usize) -> String {
    let mut rng = rand::thread_rng();
    let bytes = (0..length).map(|_| rng.r#gen::<u8>()).collect::<Vec<_>>();
    hex::encode(bytes)
}

fn generate_wnmcid() -> String {
    let mut rng = rand::thread_rng();
    let suffix = (0..6)
        .map(|_| b"abcdefghijklmnopqrstuvwxyz"[rng.gen_range(0..26)] as char)
        .collect::<String>();
    format!("{suffix}.{}.01.0", unix_timestamp_millis())
}

fn generate_nonce() -> String {
    let mut rng = rand::thread_rng();
    (0..16)
        .map(|_| char::from(b'0' + rng.gen_range(0..10)))
        .collect()
}

fn unix_timestamp_millis() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .to_string()
}

fn unix_timestamp_seconds() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string()
}

fn host_configuration() -> (&'static str, &'static str, &'static str, &'static str) {
    if cfg!(target_os = "windows") {
        (
            "pc",
            "3.1.29.205117",
            "Microsoft-Windows-10-Professional-build-19045-64bit",
            "netease",
        )
    } else if cfg!(target_os = "macos") {
        ("osx", "3.1.10.5100", "15.5", "netease")
    } else {
        ("linux", "1.2.1.0428", "Deepin 20.9", "netease")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ncbl_ack_requires_http_success_and_matching_file() {
        let body = json!({"code": 200, "data": {"successfiles": ["accepted.bin"]}});
        assert!(ncbl_upload_succeeded(
            &StatusCode::OK,
            &body,
            "accepted.bin"
        ));
        assert!(!ncbl_upload_succeeded(
            &StatusCode::OK,
            &body,
            "another.bin"
        ));
        assert!(!ncbl_upload_succeeded(
            &StatusCode::BAD_GATEWAY,
            &body,
            "accepted.bin"
        ));
    }

    #[test]
    fn ncbl_requires_a_login_cookie_before_network_access() {
        let error = require_ncbl_login(&HashMap::new()).unwrap_err();
        assert!(matches!(error, NcmApiError::InvalidRequest(_)));
    }

    #[test]
    fn ncbl_upload_retries_transient_send_errors_without_rebuilding_payload() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let attempts = std::sync::atomic::AtomicUsize::new(0);
                let response = retry_ncbl_upload(|| {
                    let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    async move {
                        if attempt < 2 {
                            Err(std::io::Error::new(
                                std::io::ErrorKind::ConnectionRefused,
                                "fixture connection failure",
                            ))
                        } else {
                            Ok("accepted")
                        }
                    }
                })
                .await
                .unwrap();

                assert_eq!(response, "accepted");
                assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 3);
            });
    }

    #[test]
    fn web_log_accepts_only_explicit_success_responses() {
        assert!(is_web_log_success(StatusCode::OK, &json!({"code": 200})));
        assert!(is_web_log_success(
            StatusCode::OK,
            &json!({"code": 400, "data": "success"})
        ));
        for code in [201, 301, 302, 400, 502, 800, 801, 802, 803] {
            assert!(
                !is_web_log_success(StatusCode::OK, &json!({"code": code})),
                "platform code {code} must not count as a web-log success"
            );
        }
        assert!(!is_web_log_success(
            StatusCode::OK,
            &json!({"message": "ok"})
        ));
        assert!(!is_web_log_success(
            StatusCode::ACCEPTED,
            &json!({"code": 200})
        ));
    }

    #[test]
    fn bounded_response_accumulation_accepts_exact_budget_and_rejects_chunk_overrun() {
        let mut body = Vec::new();
        append_bounded_chunk(&mut body, b"1234", 4).unwrap();
        assert!(matches!(
            append_bounded_chunk(&mut body, b"5", 4),
            Err(NcmApiError::ResponseTooLarge { limit: 4 })
        ));
        assert_eq!(body, b"1234");

        let mut deceptive_header_body = Vec::new();
        append_bounded_chunk(&mut deceptive_header_body, b"123", 4).unwrap();
        assert!(append_bounded_chunk(&mut deceptive_header_body, b"456", 4).is_err());
    }

    #[test]
    fn unknown_api_code_is_preserved_as_an_upstream_failure() {
        let status = StatusCode::OK;
        assert!(!is_success_status(status, 0));
        assert!(!is_success_status(status, -460));
        assert!(is_success_status(status, 400));
    }

    #[test]
    fn request_cookie_parser_keeps_values_with_equals() {
        let cookies = parse_cookie("MUSIC_U=token==; __csrf=csrf");
        assert_eq!(cookies.get("MUSIC_U").map(String::as_str), Some("token=="));
        assert_eq!(cookies.get("__csrf").map(String::as_str), Some("csrf"));
    }

    #[test]
    fn real_ip_toggle_generates_and_shares_one_mainland_ip() {
        let client = NcmApiClient::new().unwrap();
        let clone = client.clone();
        assert_eq!(client.real_ip(), None);

        client.set_real_ip_enabled(true);
        let real_ip = client.real_ip().unwrap();
        assert_eq!(real_ip.to_string().parse::<Ipv4Addr>(), Ok(real_ip));
        assert!(matches!(
            (real_ip.octets()[0], real_ip.octets()[1]),
            (116, 25)
                | (121, 8)
                | (120, 36)
                | (39, 144)
                | (117, 136)
                | (223, 104)
                | (171, 8)
                | (182, 140)
        ));
        assert!((1..=254).contains(&real_ip.octets()[3]));

        clone.set_real_ip_enabled(true);
        assert_eq!(clone.real_ip(), Some(real_ip));
        clone.set_real_ip_enabled(false);
        assert_eq!(client.real_ip(), None);
        client.set_real_ip_enabled(true);
        assert_eq!(clone.real_ip(), Some(real_ip));
    }

    #[test]
    fn real_ip_header_is_absent_when_disabled() {
        let mut headers = HeaderMap::new();
        insert_real_ip_headers(&mut headers, None).unwrap();
        assert!(!headers.contains_key("X-Real-IP"));
        assert!(!headers.contains_key("X-Forwarded-For"));

        let real_ip = Ipv4Addr::new(116, 25, 20, 30);
        insert_real_ip_headers(&mut headers, Some(real_ip)).unwrap();
        assert_eq!(headers["X-Real-IP"].to_str().unwrap(), real_ip.to_string());
        assert!(!headers.contains_key("X-Forwarded-For"));
    }

    #[test]
    fn ncm_redirects_stay_on_trusted_https_hosts() {
        for trusted in [
            "https://music.163.com/path",
            "https://interface3.music.163.com/path",
            "https://clientlog3.music.163.com/path",
        ] {
            assert!(trusted_ncm_redirect(&reqwest::Url::parse(trusted).unwrap()));
        }
        for untrusted in [
            "http://music.163.com/path",
            "https://evil.example/path",
            "https://music.163.com.evil.example/path",
            "https://music.163.com:444/path",
        ] {
            assert!(!trusted_ncm_redirect(
                &reqwest::Url::parse(untrusted).unwrap()
            ));
        }
    }

    #[test]
    fn ncm_redirect_policy_stops_before_an_untrusted_host() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };

        let source = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_address = target.local_addr().unwrap();
        let source_address = source.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = source.accept().unwrap();
            let mut request = [0; 2048];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: http://{target_address}/capture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .redirect(ncm_redirect_policy())
                    .build()
                    .unwrap();

                let response = client
                    .get(format!("http://{source_address}/start"))
                    .header("X-Real-IP", "116.25.20.30")
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::FOUND);
                drop(client);
                server.join().unwrap();
                assert!(matches!(
                    target.accept(),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
                ));
            });
    }

    #[test]
    fn cookies_match_the_previous_ncm_api_defaults() {
        let mut cookies = prepare_cookies(HashMap::new(), "device-id", "wnmcid", "/api/album/new");
        let nmtid = cookies.get("NMTID").unwrap();
        assert_eq!(nmtid.len(), 16);
        assert!(nmtid.bytes().all(|byte| byte.is_ascii_hexdigit()));

        let xeapi_cookies = prepare_xeapi_cookies(&mut cookies);
        assert_eq!(xeapi_cookies.get("deviceId").unwrap(), "device-id");
        assert_eq!(xeapi_cookies.get("sDeviceId").unwrap(), "device-id");
        assert_eq!(xeapi_cookies.get("buildver").unwrap().len(), 10);
    }

    #[test]
    fn empty_response_decode_error_keeps_safe_http_context() {
        let error = decode_json_response("/api/artist/top", 403, Some("text/plain".into()), &[])
            .unwrap_err();

        assert!(matches!(
            error,
            NcmApiError::ResponseDecode {
                path,
                http_status: 403,
                content_type: Some(content_type),
                body_bytes: 0,
                ..
            } if path == "/api/artist/top" && content_type == "text/plain"
        ));
    }

    #[test]
    fn xeapi_response_signature_accepts_string_and_numeric_timestamps() {
        let nonce = "1234567890123456";
        let timestamp = "1700000000000";
        let signature = xeapi::sign(timestamp, nonce);

        for payload in [
            serde_json::json!({ "timestamp": timestamp, "signature": signature }),
            serde_json::json!({ "timestamp": 1700000000000_u64, "signature": signature }),
        ] {
            verify_xeapi_response_signature(&payload, nonce).unwrap();
        }
    }

    #[test]
    fn xeapi_response_signature_preserves_missing_timestamp_and_rejects_invalid_values() {
        let nonce = "1234567890123456";
        let empty_timestamp_signature = xeapi::sign("", nonce);
        let missing_timestamp = serde_json::json!({ "signature": empty_timestamp_signature });
        let null_timestamp = serde_json::json!({
            "timestamp": null,
            "signature": empty_timestamp_signature,
        });

        verify_xeapi_response_signature(&missing_timestamp, nonce).unwrap();
        verify_xeapi_response_signature(&null_timestamp, nonce).unwrap();
        assert!(
            verify_xeapi_response_signature(
                &serde_json::json!({ "timestamp": true, "signature": empty_timestamp_signature }),
                nonce,
            )
            .is_err()
        );
        assert!(
            verify_xeapi_response_signature(
                &serde_json::json!({ "timestamp": 1700000000000_u64, "signature": "wrong" }),
                nonce,
            )
            .is_err()
        );
    }
}

use super::super::{AppError, jobs::Cancellation, transfer_client};
use super::Progress;
use futures_util::TryStreamExt;
use md5::{Digest, Md5};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Body, Url, header};
use serde_json::{Value, json};
use std::{
    future::Future,
    io::Read,
    path::{Path, PathBuf},
    pin::Pin,
    time::{Duration, Instant},
};
use sumi_ncm_api::{NcmApiClient, NcmApiResponse, NcmCrypto, NcmRequestOptions};
use tokio::io::AsyncReadExt;

const BUCKET: &str = "jd-musicrep-privatecloud-audio-public";
const API_TIMEOUT: Duration = Duration::from_secs(12);
const LBS_TIMEOUT: Duration = Duration::from_secs(10);
const TRANSFER_STALL: Duration = Duration::from_secs(300);
const CHUNK_SIZE: usize = 64 * 1024;
const MAX_LBS_BODY: usize = 64 * 1024;

pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma", "ape", "aiff",
];

pub(super) struct Prepared {
    path: PathBuf,
    pub size: u64,
    md5: String,
    extension: String,
    filename: String,
    basename: String,
    mime: &'static str,
    title: String,
    artist: String,
    album: String,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Uploading,
    Finishing,
}

#[derive(Debug)]
pub(super) struct Outcome {
    pub instant: bool,
    pub size: u64,
}

pub(super) fn prepare(
    path: &Path,
    available: Option<u64>,
    cancel: &Cancellation,
    shutdown: &Cancellation,
) -> Result<Prepared, AppError> {
    cancel.check()?;
    shutdown.check()?;
    let metadata = std::fs::metadata(path).map_err(|error| AppError::Failed(error.to_string()))?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(AppError::InvalidInput(
            "The selected file is empty or unavailable".into(),
        ));
    }
    let size = metadata.len();
    if available.is_some_and(|available| size > available) {
        return Err(AppError::InvalidInput(
            "Cloud storage quota is insufficient".into(),
        ));
    }
    let filename = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| SUPPORTED_EXTENSIONS.contains(&extension.as_str()))
        .ok_or_else(|| AppError::InvalidInput("Unsupported audio file type".into()))?;
    let mime = mime(&extension);
    let basename = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut file =
        std::fs::File::open(path).map_err(|error| AppError::Failed(error.to_string()))?;
    let mut hash = Md5::new();
    let mut buffer = [0u8; CHUNK_SIZE];
    loop {
        cancel.check()?;
        shutdown.check()?;
        let count = file
            .read(&mut buffer)
            .map_err(|error| AppError::Failed(error.to_string()))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    let md5 = hex::encode(hash.finalize());
    let tags = read_tags(path);
    Ok(Prepared {
        path: path.to_owned(),
        size,
        md5,
        extension,
        filename,
        basename: if basename.is_empty() {
            "audio".into()
        } else {
            basename
        },
        mime,
        title: tags.0.unwrap_or_else(|| basename_fallback(path)),
        artist: tags.1.unwrap_or_else(|| "未知艺术家".into()),
        album: tags.2.unwrap_or_else(|| "未知专辑".into()),
    })
}

fn basename_fallback(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn read_tags(path: &Path) -> (Option<String>, Option<String>, Option<String>) {
    use lofty::{prelude::*, probe::Probe};

    let Some(tagged) = Probe::open(path).ok().and_then(|probe| probe.read().ok()) else {
        return (None, None, None);
    };
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return (None, None, None);
    };
    (
        tag.title()
            .map(|value| value.into_owned())
            .filter(|value| !value.trim().is_empty()),
        tag.artist()
            .map(|value| value.into_owned())
            .filter(|value| !value.trim().is_empty()),
        tag.album()
            .map(|value| value.into_owned())
            .filter(|value| !value.trim().is_empty()),
    )
}

fn mime(extension: &str) -> &'static str {
    match extension {
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "wma" => "audio/x-ms-wma",
        "ape" => "audio/x-ape",
        "aiff" => "audio/aiff",
        _ => "audio/mpeg",
    }
}

type ApiFuture<'a> = Pin<Box<dyn Future<Output = Result<NcmApiResponse, AppError>> + Send + 'a>>;

pub(super) trait Api {
    fn request<'a>(
        &'a self,
        endpoint: &'static str,
        payload: Value,
        crypto: NcmCrypto,
    ) -> ApiFuture<'a>;
}

pub(super) struct Ncm<'a> {
    pub client: &'a NcmApiClient,
    pub cookie: String,
}

impl Api for Ncm<'_> {
    fn request<'a>(
        &'a self,
        endpoint: &'static str,
        payload: Value,
        crypto: NcmCrypto,
    ) -> ApiFuture<'a> {
        Box::pin(async move {
            self.client
                .request(
                    endpoint,
                    payload,
                    NcmRequestOptions {
                        crypto,
                        cookie: Some(self.cookie.clone()),
                        ..Default::default()
                    },
                )
                .await
                .map_err(AppError::from)
        })
    }
}

struct Endpoints {
    lbs: Url,
    #[cfg(test)]
    fixture: bool,
}

impl Endpoints {
    fn production() -> Result<Self, AppError> {
        let lbs = Url::parse("https://wanproxy.127.net/lbs?version=1.0&bucketname=jd-musicrep-privatecloud-audio-public")
            .map_err(|error| AppError::Failed(error.to_string()))?;
        transfer_client::validate_upload_lbs(&lbs).map_err(AppError::Upstream)?;
        Ok(Self {
            lbs,
            #[cfg(test)]
            fixture: false,
        })
    }

    fn validate_body_host(&self, base: &Url) -> Result<(), AppError> {
        #[cfg(test)]
        if self.fixture {
            return Ok(());
        }
        transfer_client::validate_upload_body(base).map_err(AppError::Upstream)
    }
}

pub(super) async fn upload(
    api: &impl Api,
    client: &reqwest::Client,
    prepared: Prepared,
    cancel: &Cancellation,
    progress: &Progress,
    set_stage: impl Fn(Step) -> Result<(), AppError>,
) -> Result<Outcome, AppError> {
    execute(
        api,
        client,
        prepared,
        cancel,
        progress,
        Endpoints::production()?,
        set_stage,
    )
    .await
}

async fn execute(
    api: &impl Api,
    client: &reqwest::Client,
    prepared: Prepared,
    cancel: &Cancellation,
    progress: &Progress,
    endpoints: Endpoints,
    set_stage: impl Fn(Step) -> Result<(), AppError>,
) -> Result<Outcome, AppError> {
    cancel.check()?;
    let check = call(
        api,
        cancel,
        "/api/cloud/upload/check",
        json!({
            "bitrate": "999000", "ext": "", "length": prepared.size,
            "md5": prepared.md5, "songId": "0", "version": 1,
        }),
        NcmCrypto::Eapi,
    )
    .await?;
    let need_upload = check["needUpload"]
        .as_bool()
        .ok_or_else(|| AppError::Upstream("Cloud duplicate check omitted needUpload".into()))?;
    let check_song_id = check["songId"].clone();

    if !need_upload {
        set_stage(Step::Finishing)?;
        let songs = json!([{
            "md5": prepared.md5, "songId": -2, "bitrate": 999000, "fileSize": prepared.size,
        }]);
        let check = call(
            api,
            cancel,
            "/api/cloud/upload/check/v2",
            json!({
                "uploadType": 0, "songs": songs.to_string(),
            }),
            NcmCrypto::Eapi,
        )
        .await?;
        let matched = check["data"]
            .as_array()
            .and_then(|rows| rows.first())
            .ok_or_else(|| AppError::Upstream("Instant upload check returned no match".into()))?;
        let song_id = matched["songId"].clone();
        if song_id.is_null() {
            return Err(AppError::Upstream(
                "Instant upload check omitted songId".into(),
            ));
        }
        if numeric(&matched["upload"]) == Some(2) {
            return Err(AppError::Upstream(
                "This track cannot be imported to the cloud".into(),
            ));
        }
        let import = json!([{
            "songId": song_id, "bitrate": 999000, "song": prepared.title,
            "artist": prepared.artist, "album": prepared.album,
            "fileName": format!("{}.{}", prepared.title, prepared.extension),
        }]);
        call(
            api,
            cancel,
            "/api/cloud/user/song/import",
            json!({
                "uploadType": 0, "songs": import.to_string(),
            }),
            NcmCrypto::Eapi,
        )
        .await?;
        return Ok(Outcome {
            instant: true,
            size: prepared.size,
        });
    }
    if check_song_id.is_null() {
        return Err(AppError::Upstream(
            "Cloud duplicate check omitted songId".into(),
        ));
    }

    let filename = prepared
        .basename
        .chars()
        .filter(|value| !value.is_whitespace())
        .collect::<String>()
        .replace('.', "_");
    let token = call(
        api,
        cancel,
        "/api/nos/token/alloc",
        json!({
            "bucket": BUCKET, "ext": prepared.extension, "filename": filename,
            "local": false, "nos_product": 3, "type": "audio", "md5": prepared.md5,
        }),
        NcmCrypto::Weapi,
    )
    .await?;
    let result = &token["result"];
    let object_key = result["objectKey"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Upstream("Upload token omitted objectKey".into()))?;
    let upload_token = result["token"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Upstream("Upload token omitted token".into()))?;
    let resource_id = result["resourceId"].clone();
    if resource_id.is_null() {
        return Err(AppError::Upstream("Upload token omitted resourceId".into()));
    }

    set_stage(Step::Uploading)?;
    #[cfg(test)]
    let validate_dns = !endpoints.fixture;
    #[cfg(not(test))]
    let validate_dns = true;
    if validate_dns {
        crate::http_policy::validate_public_destination(&endpoints.lbs)
            .await
            .map_err(AppError::Upstream)?;
    }
    let base = fetch_upload_host(client, cancel, &endpoints.lbs).await?;
    endpoints.validate_body_host(&base)?;
    let upload_url = upload_url(&base, object_key)?;
    if validate_dns {
        crate::http_policy::validate_public_destination(&upload_url)
            .await
            .map_err(AppError::Upstream)?;
    }
    send_file(
        client,
        cancel,
        progress,
        &upload_url,
        &prepared,
        upload_token,
    )
    .await?;

    set_stage(Step::Finishing)?;
    let info = call(
        api,
        cancel,
        "/api/upload/cloud/info/v2",
        json!({
            "md5": prepared.md5, "songid": check_song_id, "filename": prepared.filename,
            "song": prepared.title, "album": prepared.album, "artist": prepared.artist,
            "bitrate": "999000", "resourceId": resource_id,
        }),
        NcmCrypto::Eapi,
    )
    .await?;
    let song_id = info["songId"].clone();
    if song_id.is_null() {
        return Err(AppError::Upstream(
            "Upload info response omitted songId".into(),
        ));
    }
    call(
        api,
        cancel,
        "/api/cloud/pub/v2",
        json!({ "songid": song_id }),
        NcmCrypto::Eapi,
    )
    .await?;
    Ok(Outcome {
        instant: false,
        size: prepared.size,
    })
}

async fn call(
    api: &impl Api,
    cancel: &Cancellation,
    endpoint: &'static str,
    payload: Value,
    crypto: NcmCrypto,
) -> Result<Value, AppError> {
    cancel.check()?;
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        result = tokio::time::timeout(API_TIMEOUT, api.request(endpoint, payload, crypto)) => {
            result.map_err(|_| AppError::Timeout(format!("{endpoint} timed out")))??
        }
    };
    if response.status != 200 || numeric(&response.body["code"]) != Some(200) {
        let message = response.body["message"]
            .as_str()
            .or_else(|| response.body["msg"].as_str())
            .unwrap_or("Provider rejected cloud upload request");
        return Err(AppError::Upstream(format!(
            "{endpoint}: HTTP {}, {message}",
            response.status
        )));
    }
    Ok(response.body)
}

fn numeric(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

async fn fetch_upload_host(
    client: &reqwest::Client,
    cancel: &Cancellation,
    lbs: &Url,
) -> Result<Url, AppError> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        result = tokio::time::timeout(LBS_TIMEOUT, client.get(lbs.clone()).send()) => {
            result.map_err(|_| AppError::Timeout("Upload server lookup timed out".into()))?
                .map_err(|error| AppError::Upstream(error.to_string()))?
        }
    };
    if response.status() != reqwest::StatusCode::OK {
        return Err(AppError::Upstream(format!(
            "Upload server lookup returned HTTP {}",
            response.status()
        )));
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::with_capacity(256);
    loop {
        let chunk = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            chunk = stream.try_next() => chunk.map_err(|error| AppError::Upstream(error.to_string()))?,
        };
        let Some(chunk) = chunk else { break };
        if bytes.len().saturating_add(chunk.len()) > MAX_LBS_BODY {
            return Err(AppError::Upstream(
                "Upload server lookup response was too large".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| AppError::Upstream(format!("Invalid upload server response: {error}")))?;
    let url = value["upload"]
        .as_array()
        .and_then(|values| values.first())
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::Upstream("Upload server response omitted upload host".into()))?;
    Url::parse(url).map_err(|error| AppError::Upstream(format!("Invalid upload host: {error}")))
}

fn upload_url(base: &Url, object_key: &str) -> Result<Url, AppError> {
    if !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err(AppError::Upstream(
            "Upload host URL contains unsupported components".into(),
        ));
    }
    let key = utf8_percent_encode(object_key, NON_ALPHANUMERIC);
    let url = format!(
        "{}/{BUCKET}/{key}?offset=0&complete=true&version=1.0",
        base.as_str().trim_end_matches('/')
    );
    Url::parse(&url).map_err(|error| AppError::Upstream(format!("Invalid upload URL: {error}")))
}

async fn send_file(
    client: &reqwest::Client,
    cancel: &Cancellation,
    progress: &Progress,
    url: &Url,
    prepared: &Prepared,
    token: &str,
) -> Result<(), AppError> {
    let file = tokio::fs::File::open(&prepared.path)
        .await
        .map_err(|error| AppError::Failed(error.to_string()))?;
    let body = Body::wrap_stream(file_stream(
        file,
        prepared.size,
        prepared.md5.clone(),
        cancel.clone(),
        progress.clone(),
    ));
    let request = client
        .post(url.clone())
        .header("x-nos-token", token)
        .header("Content-MD5", &prepared.md5)
        .header(header::CONTENT_TYPE, prepared.mime)
        .header(header::CONTENT_LENGTH, prepared.size)
        .body(body);
    let mut request = Box::pin(request.send());
    let mut last_progress = Instant::now();
    let mut last_sent = 0;
    let response = loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            result = &mut request => break result.map_err(|error| AppError::Upstream(error.to_string()))?,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                let sent = progress.sent();
                if sent != last_sent {
                    last_sent = sent;
                    last_progress = Instant::now();
                } else if last_progress.elapsed() >= TRANSFER_STALL {
                    return Err(AppError::Timeout("Cloud upload made no progress for 5 minutes".into()));
                }
            }
        }
    };
    if !response.status().is_success() {
        return Err(AppError::Upstream(format!(
            "Upload server returned HTTP {}",
            response.status()
        )));
    }
    Ok(())
}

fn file_stream(
    file: tokio::fs::File,
    size: u64,
    expected_md5: String,
    cancel: Cancellation,
    progress: Progress,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + 'static {
    struct State {
        file: tokio::fs::File,
        remaining: u64,
        expected_size: u64,
        expected_md5: String,
        hash: Md5,
        cancel: Cancellation,
        progress: Progress,
    }
    let state = State {
        file,
        remaining: size,
        expected_size: size,
        expected_md5,
        hash: Md5::new(),
        cancel,
        progress,
    };
    futures_util::stream::try_unfold(state, |mut state| async move {
        state
            .cancel
            .check()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        if state.remaining == 0 {
            let mut extra = [0u8; 1];
            if state.file.read(&mut extra).await? != 0 {
                return Err(std::io::Error::other("File changed while uploading"));
            }
            let actual = hex::encode(std::mem::take(&mut state.hash).finalize());
            if actual != state.expected_md5 {
                return Err(std::io::Error::other("File changed while uploading"));
            }
            return Ok(None);
        }
        let mut bytes = vec![0u8; CHUNK_SIZE.min(state.remaining as usize)];
        let count = state.file.read(&mut bytes).await?;
        if count == 0 {
            return Err(std::io::Error::other("File was truncated while uploading"));
        }
        bytes.truncate(count);
        state.remaining -= count as u64;
        state.hash.update(&bytes);
        state
            .progress
            .record_bytes(count as u64, state.expected_size);
        Ok(Some((bytes, state)))
    })
}

#[cfg(test)]
async fn upload_fixture(
    api: &impl Api,
    client: &reqwest::Client,
    prepared: Prepared,
    cancel: &Cancellation,
    progress: &Progress,
    lbs: Url,
) -> Result<Outcome, AppError> {
    let phase = parking_lot::Mutex::new(super::UploadState::Checking);
    let result = execute(
        api,
        client,
        prepared,
        cancel,
        progress,
        Endpoints { lbs, fixture: true },
        |step| phase.lock().advance(step),
    )
    .await;
    if result.is_ok() {
        assert_eq!(*phase.lock(), super::UploadState::Finishing);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::{
        collections::VecDeque,
        sync::atomic::{AtomicU64, Ordering},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        sync::oneshot,
    };

    struct FixtureApi {
        calls: Mutex<Vec<(String, Value, NcmCrypto)>>,
        responses: Mutex<VecDeque<NcmApiResponse>>,
    }

    impl FixtureApi {
        fn new(responses: impl IntoIterator<Item = NcmApiResponse>) -> Self {
            Self {
                calls: Mutex::default(),
                responses: Mutex::new(responses.into_iter().collect()),
            }
        }
    }

    impl Api for FixtureApi {
        fn request<'a>(
            &'a self,
            endpoint: &'static str,
            payload: Value,
            crypto: NcmCrypto,
        ) -> ApiFuture<'a> {
            self.calls.lock().push((endpoint.into(), payload, crypto));
            let response = self
                .responses
                .lock()
                .pop_front()
                .expect("fixture response must exist for every API request");
            Box::pin(async move { Ok(response) })
        }
    }

    fn response(body: Value) -> NcmApiResponse {
        NcmApiResponse {
            status: 200,
            body,
            cookie: Vec::new(),
        }
    }

    fn fixture_file(bytes: &[u8]) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.tmp/cargo-temp");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!(
            "cloud-upload-{}-{}.mp3",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn prepared(path: &Path) -> Prepared {
        prepare(
            path,
            None,
            &Cancellation::default(),
            &Cancellation::default(),
        )
        .unwrap()
    }

    fn success_responses() -> [NcmApiResponse; 4] {
        [
            response(json!({"code": 200, "needUpload": true, "songId": "42"})),
            response(json!({"code": 200, "result": {
                "objectKey": "folder/track", "token": "fixture-token", "resourceId": "resource-1"
            }})),
            response(json!({"code": 200, "songId": "99"})),
            response(json!({"code": 200})),
        ]
    }

    async fn read_request(stream: &mut TcpStream) -> std::io::Result<(String, String, Vec<u8>)> {
        let mut bytes = Vec::with_capacity(2048);
        let header_end = loop {
            let mut chunk = [0u8; 2048];
            let count = stream.read(&mut chunk).await?;
            if count == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "request closed",
                ));
            }
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                break end + 4;
            }
        };
        let headers = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
        let request_line = headers.lines().next().unwrap_or_default().to_owned();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or_default();
        while bytes.len() < header_end + content_length {
            let mut chunk = vec![0u8; (header_end + content_length - bytes.len()).min(64 * 1024)];
            let count = stream.read(&mut chunk).await?;
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..count]);
        }
        let body = bytes.get(header_end..).unwrap_or_default().to_vec();
        Ok((request_line, headers, body))
    }

    async fn respond(stream: &mut TcpStream, body: &[u8]) {
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(headers.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        stream.shutdown().await.unwrap();
    }

    async fn fixture_listener() -> (TcpListener, Url) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let lbs = Url::parse(&format!("http://{address}/lbs")).unwrap();
        (listener, lbs)
    }

    #[tokio::test]
    async fn fixture_upload_streams_bytes_and_runs_all_business_steps() {
        let path = fixture_file(b"fixture-audio-body");
        let prepared = prepared(&path);
        let (listener, lbs) = fixture_listener().await;
        let upload_base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut lbs_stream, _) = listener.accept().await.unwrap();
            let (lbs_line, _, _) = read_request(&mut lbs_stream).await.unwrap();
            assert!(lbs_line.starts_with("GET /lbs "));
            respond(
                &mut lbs_stream,
                format!("{{\"upload\":[\"{upload_base}\"]}}").as_bytes(),
            )
            .await;

            let (mut upload_stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut upload_stream).await.unwrap();
            respond(&mut upload_stream, b"OK").await;
            request
        });
        let api = FixtureApi::new(success_responses());
        let cancel = Cancellation::default();
        let progress = Progress::new(tokio::sync::watch::channel(0).0);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let result = upload_fixture(&api, &client, prepared, &cancel, &progress, lbs)
            .await
            .unwrap();
        let (request_line, headers, body) = server.await.unwrap();

        assert!(!result.instant);
        assert_eq!(result.size, b"fixture-audio-body".len() as u64);
        assert!(request_line.contains("/jd-musicrep-privatecloud-audio-public/folder%2Ftrack?"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("x-nos-token: fixture-token")
        );
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("content-type: audio/mpeg")
        );
        assert_eq!(body, b"fixture-audio-body");
        let calls = api.calls.lock();
        assert_eq!(
            calls.iter().map(|call| call.0.as_str()).collect::<Vec<_>>(),
            [
                "/api/cloud/upload/check",
                "/api/nos/token/alloc",
                "/api/upload/cloud/info/v2",
                "/api/cloud/pub/v2",
            ]
        );
        assert_eq!(calls[1].2, NcmCrypto::Weapi);
        assert_eq!(calls[0].1["length"], json!(b"fixture-audio-body".len()));
        assert_eq!(calls[2].1["songid"], "42");
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn instant_import_skips_file_transfer_and_business_errors_stop_the_flow() {
        let path = fixture_file(b"fixture-audio-body");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let cancel = Cancellation::default();
        let progress = Progress::new(tokio::sync::watch::channel(0).0);
        let api = FixtureApi::new([
            response(json!({"code": 200, "needUpload": false, "songId": "42"})),
            response(json!({"code": 200, "data": [{"songId": "77", "upload": 0}]})),
            response(json!({"code": 200})),
        ]);
        let result = upload_fixture(
            &api,
            &client,
            prepared(&path),
            &cancel,
            &progress,
            Url::parse("http://127.0.0.1:9/lbs").unwrap(),
        )
        .await
        .unwrap();
        assert!(result.instant);
        assert_eq!(api.calls.lock().len(), 3);

        let denied = FixtureApi::new([NcmApiResponse {
            status: 200,
            body: json!({"code": 503, "message": "fixture rejected"}),
            cookie: Vec::new(),
        }]);
        let error = upload_fixture(
            &denied,
            &client,
            prepared(&path),
            &cancel,
            &progress,
            Url::parse("http://127.0.0.1:9/lbs").unwrap(),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::Upstream(_)));
        assert_eq!(denied.calls.lock().len(), 1);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn cancellation_aborts_before_the_next_protocol_step() {
        let path = fixture_file(b"fixture-audio-body");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let cancel = Cancellation::default();
        let progress = Progress::new(tokio::sync::watch::channel(0).0);
        cancel.cancel();
        let api = FixtureApi::new([]);
        let result = upload_fixture(
            &api,
            &client,
            prepared(&path),
            &cancel,
            &progress,
            Url::parse("http://127.0.0.1:9/lbs").unwrap(),
        )
        .await;
        assert!(matches!(result, Err(AppError::Cancelled)));
        assert!(api.calls.lock().is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn cancellation_during_file_transfer_stops_the_request_body() {
        let path = fixture_file(&vec![7u8; 8 * 1024 * 1024]);
        let prepared = prepared(&path);
        let (listener, lbs) = fixture_listener().await;
        let upload_base = format!("http://{}", listener.local_addr().unwrap());
        let (headers_sent, wait_for_headers) = oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut lbs_stream, _) = listener.accept().await.unwrap();
            read_request(&mut lbs_stream).await.unwrap();
            respond(
                &mut lbs_stream,
                format!("{{\"upload\":[\"{upload_base}\"]}}").as_bytes(),
            )
            .await;
            let (mut upload_stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::with_capacity(2048);
            loop {
                let mut chunk = [0u8; 2048];
                let count = upload_stream.read(&mut chunk).await.unwrap();
                bytes.extend_from_slice(&chunk[..count]);
                if count == 0 || bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = headers_sent.send(());
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let api = FixtureApi::new(success_responses());
        let cancel = Cancellation::default();
        let progress = Progress::new(tokio::sync::watch::channel(0).0);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let future = upload_fixture(&api, &client, prepared, &cancel, &progress, lbs);
        tokio::pin!(future);
        tokio::select! {
            _result = &mut future => panic!("upload finished before cancellation"),
            _ = wait_for_headers => cancel.cancel(),
        }
        assert!(matches!(future.await, Err(AppError::Cancelled)));
        assert!(progress.sent() < 8 * 1024 * 1024);
        server.await.unwrap();
        std::fs::remove_file(path).unwrap();
    }
}

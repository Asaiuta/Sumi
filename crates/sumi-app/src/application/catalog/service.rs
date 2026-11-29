use super::{
    CatalogCollectionPage, CatalogError, CatalogKind, CatalogPage, CatalogPageRequest,
    CatalogPosition, CatalogQuery, CollectionContinuation, CollectionQuery, Continuation, Provider,
    ProviderTrackMetadata, ResolvedCatalogStream,
};
use crate::application::{
    jobs::{Cancellation, Ticket},
    ncm::{comments::providers, http},
    AppError, AppServices,
};
use reqwest::Client;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) const QQ_SEARCH_ENDPOINT: &str = "https://u.y.qq.com/cgi-bin/musics.fcg";
const KUGOU_MOBILE_SEARCH_ENDPOINT: &str = "http://mobilecdn.kugou.com/api/v3/search/song";
const KUGOU_LEGACY_SEARCH_ENDPOINT: &str = "https://songsearch.kugou.com/song_search_v2";
pub(super) const KUGOU_GATEWAY_ENDPOINT: &str = "https://gateway.kugou.com";
const REQUEST_DEADLINE: Duration = Duration::from_secs(12);

#[derive(Clone)]
pub struct CatalogService(AppServices);

#[derive(Clone)]
struct Endpoints {
    qq_search: String,
    kugou_mobile_search: String,
    kugou_legacy_search: String,
    kugou_gateway: String,
}

impl Endpoints {
    fn production() -> Self {
        Self {
            qq_search: QQ_SEARCH_ENDPOINT.into(),
            kugou_mobile_search: KUGOU_MOBILE_SEARCH_ENDPOINT.into(),
            kugou_legacy_search: KUGOU_LEGACY_SEARCH_ENDPOINT.into(),
            kugou_gateway: KUGOU_GATEWAY_ENDPOINT.into(),
        }
    }
}

impl CatalogService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    /// Search one provider page. The continuation remains bound to the complete
    /// query identity and is rejected before any network work if it is stale.
    pub fn search_page(
        &self,
        query: CatalogQuery,
        continuation: Option<Continuation>,
        cancel: Cancellation,
    ) -> Result<Ticket<CatalogPage>, AppError> {
        let request = query.page_from(continuation).map_err(catalog_error)?;
        if query.provider() == Provider::Ncm {
            return self.0.ncm().search_catalog_page(request, cancel);
        }
        if query.account_revision().is_some() {
            return Err(AppError::InvalidInput(
                "QQ and Kugou catalog search is anonymous until account support is available"
                    .into(),
            ));
        }

        self.search_provider_page(request, cancel, Endpoints::production())
    }

    pub fn collection_page(
        &self,
        query: CollectionQuery,
        continuation: Option<CollectionContinuation>,
        cancel: Cancellation,
    ) -> Result<Ticket<CatalogCollectionPage>, AppError> {
        let request = query.page_from(continuation).map_err(catalog_error)?;
        if query.collection().provider() == Provider::Ncm {
            return Err(AppError::InvalidInput(
                "NCM collection details must use the NCM application adapter".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        let client = http::http_client().clone();
        state.online.jobs.spawn_drain(async move {
            let result = run_catalog_fetch(
                &owned.closing,
                &cancel,
                deadline,
                super::collection_service::fetch_page(&client, request),
            )
            .await;
            let commit_state = Arc::clone(&owned);
            owned
                .control
                .submit_wait(move || {
                    commit_state.closing.check()?;
                    cancel.check()?;
                    if std::time::Instant::now() >= deadline {
                        return Err(AppError::Timeout("Catalog request timed out".into()));
                    }
                    result
                })
                .await?
                .result()
                .await
        })
    }

    /// Resolve a public QQ or Kugou stream URL without account credentials.
    pub fn resolve_stream(
        &self,
        track_id: crate::TrackId,
        metadata: Option<ProviderTrackMetadata>,
        requested_level: Option<String>,
        cancel: Cancellation,
    ) -> Result<Ticket<ResolvedCatalogStream>, AppError> {
        if track_id.ncm().is_some() {
            return Err(AppError::InvalidInput(
                "NCM streams must use the NCM playback resolver".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        let client = http::http_client().clone();
        state.online.jobs.spawn_drain(async move {
            run_catalog_fetch(&owned.closing, &cancel, deadline, async {
                match track_id {
                    crate::TrackId::Qq(_) => {
                        super::stream::qq::resolve(
                            &client,
                            track_id,
                            metadata,
                            requested_level.as_deref(),
                        )
                        .await
                    }
                    crate::TrackId::Kugou(_) => {
                        super::stream::kugou::resolve(
                            &client,
                            track_id,
                            metadata,
                            requested_level.as_deref(),
                        )
                        .await
                    }
                    crate::TrackId::Ncm(_) => unreachable!("NCM streams are rejected above"),
                }
            })
            .await
        })
    }

    pub fn lyrics(
        &self,
        track_id: crate::TrackId,
        metadata: Option<ProviderTrackMetadata>,
        title: String,
        artist: Option<String>,
        duration_secs: Option<f64>,
        cancel: Cancellation,
    ) -> Result<Ticket<Vec<crate::application::lyrics::LyricLine>>, AppError> {
        if track_id.ncm().is_some() {
            return Err(AppError::InvalidInput(
                "NCM lyrics must use the NCM lyrics service".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        let client = http::http_client().clone();
        state.online.jobs.spawn_drain(async move {
            run_catalog_fetch(
                &owned.closing,
                &cancel,
                deadline,
                super::stream::lyrics::resolve(
                    &client,
                    track_id,
                    metadata,
                    &title,
                    artist.as_deref(),
                    duration_secs,
                ),
            )
            .await
        })
    }

    fn search_provider_page(
        &self,
        request: CatalogPageRequest,
        cancel: Cancellation,
        endpoints: Endpoints,
    ) -> Result<Ticket<CatalogPage>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        let client = http::http_client().clone();
        let query = request.query().clone();
        state.online.jobs.spawn_drain(async move {
            let result = run_catalog_fetch(
                &owned.closing,
                &cancel,
                deadline,
                fetch_page(&client, request, &endpoints),
            )
            .await;

            let submit_state = Arc::clone(&owned);
            let commit_state = Arc::clone(&owned);
            submit_state
                .control
                .submit_wait(move || {
                    commit_state.closing.check()?;
                    cancel.check()?;
                    if std::time::Instant::now() >= deadline {
                        return Err(AppError::Timeout("Catalog request timed out".into()));
                    }
                    if query.account_revision().is_some() {
                        return Err(AppError::Conflict(
                            "Provider account state changed during catalog request".into(),
                        ));
                    }
                    result
                })
                .await?
                .result()
                .await
        })
    }
}

async fn run_catalog_fetch<T>(
    closing: &Cancellation,
    cancel: &Cancellation,
    deadline: std::time::Instant,
    request: impl std::future::Future<Output = Result<T, AppError>>,
) -> Result<T, AppError> {
    tokio::select! {
        biased;
        _ = closing.cancelled() => Err(AppError::Cancelled),
        _ = cancel.cancelled() => Err(AppError::Cancelled),
        result = tokio::time::timeout_at(deadline.into(), request) => {
            result.map_err(|_| AppError::Timeout("Catalog request timed out".into()))?
        }
    }
}

async fn fetch_page(
    client: &Client,
    request: CatalogPageRequest,
    endpoints: &Endpoints,
) -> Result<CatalogPage, AppError> {
    match request.query().provider() {
        Provider::Ncm => Err(AppError::InvalidInput(
            "NCM search must use the NCM application adapter".into(),
        )),
        Provider::Qq => fetch_qq_page(client, request, &endpoints.qq_search).await,
        Provider::Kugou => fetch_kugou_page(client, request, endpoints).await,
    }
}

async fn fetch_qq_page(
    client: &Client,
    request: CatalogPageRequest,
    endpoint: &str,
) -> Result<CatalogPage, AppError> {
    let CatalogPosition::Page(page) = request.position() else {
        return Err(AppError::InvalidInput(
            "QQ catalog continuation must use page numbers".into(),
        ));
    };
    let query = request.query();
    let body = json!({
        "comm": {
            "ct": 11,
            "cv": "1003006",
            "v": "1003006",
            "chid": "10003505",
            "os_ver": "15",
            "phonetype": "24122RKC7C",
            "tmeAppID": "qqmusiclight",
            "nettype": "NETWORK_WIFI",
            "udid": "0",
            "OpenUDID": "0",
            "QIMEI36": "0",
            "uin": "0"
        },
        "request": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicLite",
            "param": {
                "search_id": qq_search_id(),
                "remoteplace": "search.android.keyboard",
                "query": query.keywords(),
                "page_num": page,
                "num_per_page": query.page_size(),
                "search_type": qq_search_type(query.kind()),
                "highlight": 0,
                "nqc_flag": 0,
                "page_id": 1,
                "grp": 1
            }
        }
    });
    let body = serde_json::to_vec(&body).map_err(|error| {
        AppError::Failed(format!("Could not encode QQ search request: {error}"))
    })?;
    let signature = providers::qq_sign(&body);
    let response = client
        .post(endpoint)
        .query(&[("sign", signature)])
        .header("Content-Type", "application/json")
        .header("Cookie", "tmeLoginType=-1;")
        .header("Referer", "https://y.qq.com")
        .header("User-Agent", "QQMusic 14090008(android 15)")
        .body(body)
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("QQ Music search failed: {error}")))?;
    let response: Value = http::decode_json(response, "QQ Music search").await?;
    let data = qq_business_data(&response)?;
    super::parse_qq_page(request, data).map_err(catalog_error)
}

fn qq_business_data(response: &Value) -> Result<&Value, AppError> {
    let outer_code = response
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    let inner_code = response
        .pointer("/request/code")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    if outer_code != 0 || inner_code != 0 {
        return Err(AppError::Upstream(format!(
            "QQ Music search business error outer={outer_code} inner={inner_code}"
        )));
    }
    response
        .pointer("/request/data")
        .or_else(|| response.get("data"))
        .ok_or_else(|| AppError::Upstream("QQ Music search response is missing data".into()))
}

fn qq_search_type(kind: CatalogKind) -> u8 {
    match kind {
        CatalogKind::Track => 0,
        CatalogKind::Album => 2,
        CatalogKind::Artist => 1,
        CatalogKind::Playlist => 3,
    }
}

fn qq_search_id() -> String {
    let day_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        % 86_400_000;
    let group = rand::random::<u64>() % 20 + 1;
    let random = u64::from(rand::random::<u32>()) % 4_194_305;
    let id = (group << 54) + (random << 32) + day_ms as u64;
    id.to_string()
}

async fn fetch_kugou_page(
    client: &Client,
    request: CatalogPageRequest,
    endpoints: &Endpoints,
) -> Result<CatalogPage, AppError> {
    let CatalogPosition::Page(page) = request.position() else {
        return Err(AppError::InvalidInput(
            "Kugou catalog continuation must use page numbers".into(),
        ));
    };
    let query = request.query();
    if query.kind() != CatalogKind::Track {
        return fetch_kugou_collection_search(client, request, page, &endpoints.kugou_gateway)
            .await;
    }

    match fetch_kugou_mobile_page(client, &request, &endpoints.kugou_mobile_search, page).await {
        Ok(page) => Ok(page),
        Err(MobileSearchError::Fatal(error)) => Err(error),
        Err(MobileSearchError::Fallback) => {
            fetch_kugou_legacy_page(client, request, &endpoints.kugou_legacy_search, page).await
        }
    }
}

enum MobileSearchError {
    Fatal(AppError),
    Fallback,
}

async fn fetch_kugou_mobile_page(
    client: &Client,
    request: &CatalogPageRequest,
    endpoint: &str,
    page: u32,
) -> Result<CatalogPage, MobileSearchError> {
    let page = page.to_string();
    let page_size = request.query().page_size().to_string();
    let response = client
        .get(endpoint)
        .query(&[
            ("keyword", request.query().keywords()),
            ("page", page.as_str()),
            ("pagesize", page_size.as_str()),
            ("format", "json"),
            ("showtype", "1"),
        ])
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|_| MobileSearchError::Fallback)?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND || status.is_server_error() {
        return Err(MobileSearchError::Fallback);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(MobileSearchError::Fatal(AppError::Unauthorized(format!(
            "Kugou returned HTTP {status}"
        ))));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(MobileSearchError::Fatal(AppError::RateLimited(
            "Kugou returned HTTP 429".into(),
        )));
    }
    if !status.is_success() {
        return Err(MobileSearchError::Fatal(AppError::Upstream(format!(
            "Kugou returned HTTP {status}"
        ))));
    }

    let payload: Value = http::decode_json(response, "Kugou mobile search")
        .await
        .map_err(MobileSearchError::Fatal)?;
    validate_kugou_business_status(&payload).map_err(MobileSearchError::Fatal)?;
    super::parse_kugou_page(request.clone(), &payload).map_err(|error| match error {
        CatalogError::UnexpectedResponseShape => MobileSearchError::Fallback,
        other => MobileSearchError::Fatal(catalog_error(other)),
    })
}

async fn fetch_kugou_legacy_page(
    client: &Client,
    request: CatalogPageRequest,
    endpoint: &str,
    page: u32,
) -> Result<CatalogPage, AppError> {
    let page = page.to_string();
    let page_size = request.query().page_size().to_string();
    let response = client
        .get(endpoint)
        .query(&[
            ("keyword", request.query().keywords()),
            ("page", page.as_str()),
            ("pagesize", page_size.as_str()),
            ("userid", "0"),
            ("clientver", ""),
            ("platform", "WebFilter"),
            ("filter", "2"),
            ("iscorrection", "1"),
            ("privilege_filter", "0"),
            ("area_code", "1"),
        ])
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou legacy search failed: {error}")))?;
    let payload: Value = http::decode_json(response, "Kugou legacy search").await?;
    validate_kugou_business_status(&payload)?;
    super::parse_kugou_page(request, &payload).map_err(catalog_error)
}

async fn fetch_kugou_collection_search(
    client: &Client,
    request: CatalogPageRequest,
    page: u32,
    gateway: &str,
) -> Result<CatalogPage, AppError> {
    let (path, router) = match request.query().kind() {
        CatalogKind::Album => ("/v1/search/album", "complexsearch.kugou.com"),
        CatalogKind::Artist => ("/v1/search/author", "complexsearch.kugou.com"),
        CatalogKind::Playlist => ("/v1/search/special", "complexsearch.kugou.com"),
        CatalogKind::Track => unreachable!("track search uses mobilecdn"),
    };
    let mut params = gateway_defaults();
    params.insert("keyword".into(), request.query().keywords().to_owned());
    params.insert("page".into(), page.to_string());
    params.insert("pagesize".into(), request.query().page_size().to_string());
    params.insert("platform".into(), "AndroidFilter".into());
    params.insert("iscorrection".into(), "1".into());
    match request.query().kind() {
        CatalogKind::Album => {
            params.insert("albumhide".into(), "0".into());
            params.insert("nocollect".into(), "0".into());
        }
        CatalogKind::Track | CatalogKind::Artist | CatalogKind::Playlist => {}
    }
    let signature = providers::kugou_android_signature(&params, "");
    params.insert("signature".into(), signature);
    let response = client
        .get(format!("{}{path}", gateway.trim_end_matches('/')))
        .query(&params)
        .header("x-router", router)
        .header(
            "User-Agent",
            "Android15-1070-11083-46-0-DiscoveryDRADProtocol-wifi",
        )
        .header("kg-rc", "1")
        .header("kg-thash", "5d816a0")
        .header("kg-rec", "1")
        .header("kg-rf", "B9EDA08A64250DEFFBCADDEE00F8F25F")
        .send()
        .await
        .map_err(|error| AppError::Upstream(format!("Kugou catalog search failed: {error}")))?;
    let text = http::decode_text(response, "Kugou catalog search").await?;
    let payload = parse_kugou_json(&text)?;
    validate_kugou_business_status(&payload)?;
    super::parse_kugou_page(request, &payload).map_err(catalog_error)
}

pub(super) fn gateway_defaults() -> BTreeMap<String, String> {
    static MID: OnceLock<String> = OnceLock::new();
    let mid = MID
        .get_or_init(|| rand::random::<u128>().max(1).to_string())
        .clone();
    let client_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .to_string();
    BTreeMap::from([
        ("appid".into(), "1005".into()),
        ("clientver".into(), "20489".into()),
        ("clienttime".into(), client_time),
        ("dfid".into(), "-".into()),
        ("mid".into(), mid),
        ("uuid".into(), "-".into()),
    ])
}

pub(super) fn parse_kugou_json(text: &str) -> Result<Value, AppError> {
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

pub(super) fn validate_kugou_business_status(payload: &Value) -> Result<(), AppError> {
    let code = ["error_code", "errcode", "err_code"]
        .iter()
        .find_map(|field| payload.get(field).and_then(Value::as_i64))
        .unwrap_or_default();
    if code != 0 && code != 200 {
        return Err(AppError::Upstream(format!(
            "Kugou catalog request returned error code {code}"
        )));
    }
    Ok(())
}

fn catalog_error(error: CatalogError) -> AppError {
    let message = error.to_string();
    match error {
        CatalogError::EmptyKeywords | CatalogError::InvalidPageSize => {
            AppError::InvalidInput(message)
        }
        CatalogError::ContinuationMismatch => AppError::Conflict(message),
        _ => AppError::Upstream(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::jobs::Cancellation;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    #[tokio::test]
    async fn qq_search_uses_signed_anonymous_gateway_contract() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut content_length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        content_length = value.trim().parse::<usize>().unwrap();
                    }
                }
                request.push_str(&line);
            }
            let mut body = vec![0; content_length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(std::str::from_utf8(&body).unwrap());
            let response_body = r#"{"code":0,"request":{"code":0,"data":{"meta":{"sum":0},"body":{"item_song":[]}}}}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            )
            .unwrap();
            request
        });
        let query =
            CatalogQuery::new(Provider::Qq, CatalogKind::Track, "周杰伦", 50, 1, None).unwrap();
        let page = fetch_qq_page(http::http_client(), query.first_page(), &endpoint)
            .await
            .unwrap();
        let request = server.join().unwrap();

        assert!(page.entries.is_empty());
        let request_line = request.lines().next().unwrap();
        assert!(request_line.starts_with("POST /?sign=zzc"));
        assert!(request
            .to_ascii_lowercase()
            .contains("cookie: tmelogintype=-1;"));
        assert!(request.contains("\"DoSearchForQQMusicLite\""));
        assert!(request.contains("\"num_per_page\":50"));
    }

    #[tokio::test]
    async fn kugou_mobile_empty_page_does_not_call_legacy_fallback() {
        let (endpoint, server) = serve_one("{\"data\":{\"total\":0,\"info\":[]}}", "200 OK");
        let endpoints = Endpoints {
            qq_search: String::new(),
            kugou_mobile_search: endpoint,
            kugou_legacy_search: String::new(),
            kugou_gateway: String::new(),
        };
        let query =
            CatalogQuery::new(Provider::Kugou, CatalogKind::Track, "empty", 20, 1, None).unwrap();
        let page = fetch_page(http::http_client(), query.first_page(), &endpoints)
            .await
            .unwrap();
        server.join().unwrap();
        assert!(page.entries.is_empty());
        assert!(page.continuation.is_none());
    }

    #[tokio::test]
    async fn kugou_mobile_service_failure_uses_exactly_one_legacy_fallback() {
        let (mobile_endpoint, mobile_server) = serve_one("", "503 Service Unavailable");
        let (legacy_endpoint, legacy_server) = serve_one(
            "{\"data\":{\"total\":1,\"lists\":[{\"FileHash\":\"ABCDEF0123456789ABCDEF0123456789\",\"SongName\":\"Song\",\"Duration\":20}]}}",
            "200 OK",
        );
        let endpoints = Endpoints {
            qq_search: String::new(),
            kugou_mobile_search: mobile_endpoint,
            kugou_legacy_search: legacy_endpoint,
            kugou_gateway: String::new(),
        };
        let query =
            CatalogQuery::new(Provider::Kugou, CatalogKind::Track, "song", 20, 1, None).unwrap();
        let page = fetch_page(http::http_client(), query.first_page(), &endpoints)
            .await
            .unwrap();
        mobile_server.join().unwrap();
        legacy_server.join().unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.raw_item_count, 1);
    }

    #[tokio::test]
    async fn kugou_mobile_rate_limit_does_not_use_legacy_fallback() {
        let (endpoint, server) = serve_one("", "429 Too Many Requests");
        let endpoints = Endpoints {
            qq_search: String::new(),
            kugou_mobile_search: endpoint,
            kugou_legacy_search: String::new(),
            kugou_gateway: String::new(),
        };
        let query =
            CatalogQuery::new(Provider::Kugou, CatalogKind::Track, "song", 20, 1, None).unwrap();
        assert!(matches!(
            fetch_page(http::http_client(), query.first_page(), &endpoints).await,
            Err(AppError::RateLimited(_))
        ));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn catalog_fetch_is_cancelled_when_the_caller_cancels() {
        let closing = Cancellation::default();
        let cancel = Cancellation::default();
        cancel.cancel();

        let result = run_catalog_fetch(
            &closing,
            &cancel,
            std::time::Instant::now() + Duration::from_secs(1),
            std::future::pending::<Result<(), AppError>>(),
        )
        .await;

        assert!(matches!(result, Err(AppError::Cancelled)));
    }

    #[tokio::test]
    async fn catalog_fetch_is_cancelled_when_the_runtime_closes() {
        let closing = Cancellation::default();
        let cancel = Cancellation::default();
        closing.cancel();

        let result = run_catalog_fetch(
            &closing,
            &cancel,
            std::time::Instant::now() + Duration::from_secs(1),
            std::future::pending::<Result<(), AppError>>(),
        )
        .await;

        assert!(matches!(result, Err(AppError::Cancelled)));
    }

    #[tokio::test]
    async fn catalog_fetch_uses_one_deadline_for_the_whole_operation() {
        let closing = Cancellation::default();
        let cancel = Cancellation::default();

        let result = run_catalog_fetch(
            &closing,
            &cancel,
            std::time::Instant::now() + Duration::from_millis(5),
            std::future::pending::<Result<(), AppError>>(),
        )
        .await;

        assert!(matches!(result, Err(AppError::Timeout(_))));
    }

    #[tokio::test]
    async fn qq_search_classifies_http_auth_and_rate_limit_statuses() {
        let query =
            CatalogQuery::new(Provider::Qq, CatalogKind::Track, "song", 20, 1, None).unwrap();
        for (status, unauthorized) in [
            ("401 Unauthorized", true),
            ("403 Forbidden", true),
            ("429 Too Many Requests", false),
        ] {
            let (endpoint, server) = serve_one("", status);
            let result = fetch_qq_page(http::http_client(), query.first_page(), &endpoint).await;
            server.join().unwrap();
            if unauthorized {
                assert!(matches!(result, Err(AppError::Unauthorized(_))));
            } else {
                assert!(matches!(result, Err(AppError::RateLimited(_))));
            }
        }
    }

    fn serve_one(body: &str, status: &str) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let response_body = body.to_owned();
        let status = status.to_owned();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).unwrap();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        (endpoint, server)
    }
}

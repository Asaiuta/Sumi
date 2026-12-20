use super::{
    CatalogError, CatalogKind, CatalogPage, CatalogPageRequest, CatalogPosition, CatalogQuery,
    Continuation, Provider, catalog_error,
};
use crate::application::{
    AppError, AppServices,
    jobs::{Cancellation, Ticket},
};
use reqwest::Client;
use std::{sync::Arc, time::Duration};
use sumi_kugou_api::catalog as kugou;
use sumi_qq_api as qq;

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
            qq_search: qq::LITE_ENDPOINT.into(),
            kugou_mobile_search: kugou::MOBILE_SEARCH_ENDPOINT.into(),
            kugou_legacy_search: kugou::LEGACY_SEARCH_ENDPOINT.into(),
            kugou_gateway: kugou::GATEWAY_ENDPOINT.into(),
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
            return self.0.ncm_catalog().search_catalog_page(request, cancel);
        }
        if query.account_revision().is_some() {
            return Err(AppError::InvalidInput(
                "QQ and Kugou catalog search is anonymous until account support is available"
                    .into(),
            ));
        }

        let client = self.0.state()?.network.clients.load_full().provider.clone();
        self.search_provider_page(request, cancel, Endpoints::production(), client)
    }

    fn search_provider_page(
        &self,
        request: CatalogPageRequest,
        cancel: Cancellation,
        endpoints: Endpoints,
        client: Client,
    ) -> Result<Ticket<CatalogPage>, AppError> {
        let state = self.0.state()?;
        let owned = Arc::clone(&state);
        let deadline = std::time::Instant::now() + REQUEST_DEADLINE;
        state.online.jobs.spawn_drain(async move {
            run_catalog_fetch(
                &owned.closing,
                &cancel,
                deadline,
                fetch_page(&client, request, &endpoints),
            )
            .await
        })
    }
}

pub(super) async fn run_catalog_fetch<T>(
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
            closing.check()?;
            cancel.check()?;
            if std::time::Instant::now() >= deadline {
                return Err(AppError::Timeout("Catalog request timed out".into()));
            }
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
    let kind = match query.kind() {
        CatalogKind::Track => qq::SearchKind::Track,
        CatalogKind::Artist => qq::SearchKind::Artist,
        CatalogKind::Album => qq::SearchKind::Album,
        CatalogKind::Playlist => qq::SearchKind::Playlist,
    };
    let data = qq::search(
        client,
        endpoint,
        query.keywords(),
        kind,
        page,
        query.page_size(),
    )
    .await?;
    super::parsers::parse_qq_page(request, &data).map_err(catalog_error)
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
    let keywords = query.keywords();
    let page_size = query.page_size();
    let kind = match query.kind() {
        CatalogKind::Album => kugou::CollectionKind::Album,
        CatalogKind::Artist => kugou::CollectionKind::Artist,
        CatalogKind::Playlist => kugou::CollectionKind::Playlist,
        CatalogKind::Track => {
            if let Some(payload) = kugou::search_mobile(
                client,
                &endpoints.kugou_mobile_search,
                keywords,
                page,
                page_size,
            )
            .await?
            {
                match super::parsers::parse_kugou_page(request.clone(), &payload) {
                    Err(CatalogError::UnexpectedResponseShape) => {}
                    result => return result.map_err(catalog_error),
                }
            }
            let payload = kugou::search_legacy(
                client,
                &endpoints.kugou_legacy_search,
                keywords,
                page,
                page_size,
            )
            .await?;
            return super::parsers::parse_kugou_page(request, &payload).map_err(catalog_error);
        }
    };
    let payload = kugou::search_collection(
        client,
        &endpoints.kugou_gateway,
        keywords,
        kind,
        page,
        page_size,
    )
    .await?;
    super::parsers::parse_kugou_page(request, &payload).map_err(catalog_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::jobs::Cancellation;
    use serde_json::Value;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    #[tokio::test]
    async fn qq_search_uses_signed_anonymous_gateway_contract() {
        let response_body =
            r#"{"code":0,"request":{"code":0,"data":{"meta":{"sum":0},"body":{"item_song":[]}}}}"#;
        let (endpoint, server) =
            crate::application::test_support::serve_http_once(200, response_body);
        let query =
            CatalogQuery::new(Provider::Qq, CatalogKind::Track, "周杰伦", 50, 1, None).unwrap();
        let page = fetch_qq_page(
            &Client::builder().no_proxy().build().unwrap(),
            query.first_page(),
            &endpoint,
        )
        .await
        .unwrap();
        let request = String::from_utf8(server.join().unwrap()).unwrap();
        let (headers, body) = request.split_once("\r\n\r\n").unwrap();

        assert!(page.entries.is_empty());
        assert!(
            headers
                .lines()
                .next()
                .unwrap()
                .contains(&format!("sign={}", qq::sign(body.as_bytes())))
        );
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("cookie: tmelogintype=-1;")
        );
        let payload: Value = serde_json::from_str(body).unwrap();
        assert_eq!(payload["comm"]["cv"], "1003006");
        assert_eq!(payload["comm"]["tmeAppID"], "qqmusiclight");
        assert_eq!(payload["request"]["method"], "DoSearchForQQMusicLite");
        assert_eq!(payload["request"]["param"]["query"], "周杰伦");
        assert_eq!(payload["request"]["param"]["num_per_page"], 50);
        assert_eq!(payload["request"]["param"]["search_type"], 0);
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
        let page = fetch_page(
            &Client::builder().no_proxy().build().unwrap(),
            query.first_page(),
            &endpoints,
        )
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
        let page = fetch_page(
            &Client::builder().no_proxy().build().unwrap(),
            query.first_page(),
            &endpoints,
        )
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
            fetch_page(
                &Client::builder().no_proxy().build().unwrap(),
                query.first_page(),
                &endpoints
            )
            .await,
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
            let result = fetch_qq_page(
                &Client::builder().no_proxy().build().unwrap(),
                query.first_page(),
                &endpoint,
            )
            .await;
            server.join().unwrap();
            if unauthorized {
                assert!(matches!(result, Err(AppError::Unauthorized(_))));
            } else {
                assert!(matches!(result, Err(AppError::RateLimited(_))));
            }
        }
    }

    #[tokio::test]
    async fn ready_fetch_still_observes_cancellation_and_deadline() {
        let closing = Cancellation::default();
        let cancel = Cancellation::default();
        let result = run_catalog_fetch(
            &closing,
            &cancel,
            std::time::Instant::now() + Duration::from_secs(1),
            async {
                cancel.cancel();
                Ok(())
            },
        )
        .await;
        assert!(matches!(result, Err(AppError::Cancelled)));
        let result = run_catalog_fetch(
            &closing,
            &Cancellation::default(),
            std::time::Instant::now(),
            async { Ok(()) },
        )
        .await;
        assert!(matches!(result, Err(AppError::Timeout(_))));
    }

    #[test]
    fn anonymous_search_finishes_while_control_lane_is_occupied() {
        use crate::application::{AppOptions, AppRuntime};
        let root =
            std::env::temp_dir().join(format!("sumi-catalog-control-{}", rand::random::<u64>()));
        let (owner, app) = AppRuntime::start(AppOptions::in_directory(&root)).unwrap();
        let state = app.state().unwrap();
        let (release, proceed) = std::sync::mpsc::channel();
        let held = state
            .control
            .submit(move || {
                proceed.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            })
            .unwrap();
        let (endpoint, server) = serve_one("{\"data\":{\"total\":0,\"info\":[]}}", "200 OK");
        let endpoints = Endpoints {
            qq_search: String::new(),
            kugou_mobile_search: endpoint,
            kugou_legacy_search: String::new(),
            kugou_gateway: String::new(),
        };
        let query =
            CatalogQuery::new(Provider::Kugou, CatalogKind::Track, "empty", 20, 1, None).unwrap();
        let ticket = CatalogService::new(app.clone())
            .search_provider_page(
                query.first_page(),
                Cancellation::default(),
                endpoints,
                Client::builder().no_proxy().build().unwrap(),
            )
            .unwrap();
        let (done, result) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || done.send(ticket.blocking_result()).unwrap());
        let completed = result.recv_timeout(Duration::from_secs(3));
        release.send(()).unwrap();
        assert!(completed.unwrap().unwrap().entries.is_empty());
        waiter.join().unwrap();
        held.blocking_result().unwrap();
        server.join().unwrap();
        drop(state);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(root).unwrap();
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

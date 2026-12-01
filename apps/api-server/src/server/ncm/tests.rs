use super::proxy;
use super::proxy::{
    apply_query_overrides, build_error_response, build_success_response, extract_merged_query,
    join_cookie_pairs, normalize_domain_override, normalize_route, route_to_method,
};
use super::routes;
use actix_web::{
    http::{header, header::HeaderMap, header::HeaderValue, Method, StatusCode},
    test as actix_test, App,
};
use ncm_api_rs::{ApiResponse, CryptoType, NcmError, Query};
use serde_json::{json, Value};
use std::collections::HashSet;

fn header_map_with_cookie(cookie: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, HeaderValue::from_str(cookie).unwrap());
    headers
}

#[test]
fn route_to_method_replaces_slashes() {
    assert_eq!(normalize_route("/login/qr/key/"), "login/qr/key");
    assert_eq!(route_to_method("login/qr/key"), "login_qr_key");
}

#[test]
fn qr_login_payloads_match_upstream_rust_sdk() {
    assert_eq!(proxy::login_qr_key_payload(), json!({ "type": 3 }));

    let query = Query::new().param("key", "abc123");
    assert_eq!(
        proxy::login_qr_check_payload(&query),
        json!({ "key": "abc123", "type": 3 })
    );
}

#[actix_web::test]
async fn domain_ncm_routes_remain_stable_after_handler_split() {
    let app = actix_test::init_service(App::new().configure(super::configure_routes)).await;

    for (method, path) in routes::domain_route_contracts() {
        let concrete_path = path.replace("{user_id}", "42");
        let expected_method = Method::from_bytes(method.as_bytes()).expect("valid route method");

        let request = actix_test::TestRequest::default()
            .method(expected_method)
            .uri(&concrete_path)
            .to_request();
        let response = actix_test::call_service(&app, request).await;
        assert_ne!(
            response.status(),
            StatusCode::NOT_FOUND,
            "expected route {} {} to stay registered after handler split",
            method,
            path
        );
        assert_ne!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "expected route {} {} to keep accepting its configured method after handler split",
            method,
            path
        );
    }
}

#[test]
fn phase9_identity_routes_resolve_to_dispatch_keys() {
    // Every Phase 9 route below MUST land on a dispatch arm in `dispatch()`.
    // The mapping is `path → snake_case method name`. If you rename a
    // dispatch arm you must update both sides.
    let cases = [
        ("/user/account", "user_account"),
        ("/user/detail", "user_detail"),
        ("/user/subcount", "user_subcount"),
        ("/user/level", "user_level"),
        ("/album/sub", "album_sub"),
        ("/album/sublist", "album_sublist"),
        ("/artist/sub", "artist_sub"),
        ("/artist/sublist", "artist_sublist"),
        ("/mv/sublist", "mv_sublist"),
        ("/dj/sublist", "dj_sublist"),
        ("/likelist", "likelist"),
        ("/daily_signin", "daily_signin"),
        ("/scrobble", "scrobble"),
    ];
    for (path, expected) in cases {
        let normalized = normalize_route(path);
        let method = route_to_method(&normalized);
        assert_eq!(
            method, expected,
            "route {} should resolve to method {}",
            path, expected
        );
    }
}

#[test]
fn home_feed_routes_resolve_to_dispatch_keys() {
    // Routes that power the Apple-Music-style recommend home feed. Each
    // pair must land on a dispatch arm in `dispatch()`.
    let cases = [
        ("/personalized", "personalized"),
        ("/personalized/newsong", "personalized_newsong"),
        ("/personalized/mv", "personalized_mv"),
        ("/personalized/djprogram", "personalized_djprogram"),
        ("/recommend/resource", "recommend_resource"),
        ("/recommend/songs", "recommend_songs"),
        ("/recommend/songs/dislike", "recommend_songs_dislike"),
        ("/fm_trash", "fm_trash"),
        ("/personal_fm", "personal_fm"),
        ("/top/artists", "top_artists"),
        ("/album/newest", "album_newest"),
        ("/dj/personalize/recommend", "dj_personalize_recommend"),
        ("/dj/catelist", "dj_catelist"),
        ("/dj/category/recommend", "dj_category_recommend"),
        ("/dj/detail", "dj_detail"),
        ("/dj/program", "dj_program"),
        ("/dj/program/detail", "dj_program_detail"),
        ("/dj/radio/hot", "dj_radio_hot"),
        ("/dj/recommend", "dj_recommend"),
        ("/dj/recommend/type", "dj_recommend_type"),
        ("/dj/sub", "dj_sub"),
        ("/dj/toplist", "dj_toplist"),
        ("/mv/first", "mv_first"),
        ("/mv/all", "mv_all"),
        ("/mv/detail", "mv_detail"),
        ("/mv/detail/info", "mv_detail_info"),
        ("/mv/url", "mv_url"),
        ("/video/detail", "video_detail"),
        ("/video/detail/info", "video_detail_info"),
        ("/video/url", "video_url"),
        ("/comment/music", "comment_music"),
        ("/comment/new", "comment_new"),
        ("/comment/hot", "comment_hot"),
        ("/comment/like", "comment_like"),
        ("/hug/comment", "hug_comment"),
        ("/comment/hug/list", "comment_hug_list"),
    ];
    for (path, expected) in cases {
        let normalized = normalize_route(path);
        let method = route_to_method(&normalized);
        assert_eq!(
            method, expected,
            "route {} should resolve to method {}",
            path, expected
        );
    }
}

#[test]
fn splayer_discover_routes_resolve_to_dispatch_keys() {
    // SPlayer Discover tabs call these NCM endpoints:
    // playlists, toplists, artists, and newest music.
    let cases = [
        ("/top/playlist", "top_playlist"),
        ("/top/playlist/highquality", "top_playlist_highquality"),
        ("/toplist/detail", "toplist_detail"),
        ("/artist/list", "artist_list"),
        ("/artist/album", "artist_album"),
        ("/artist/mv", "artist_mv"),
        ("/album/detail/dynamic", "album_detail_dynamic"),
        ("/album/new", "album_new"),
        ("/artist/songs", "artist_songs"),
        ("/top/song", "top_song"),
    ];
    for (path, expected) in cases {
        let normalized = normalize_route(path);
        let method = route_to_method(&normalized);
        assert_eq!(
            method, expected,
            "route {} should resolve to method {}",
            path, expected
        );
    }
}

#[test]
fn raw_proxy_method_registry_is_unique_and_resolves_known_routes() {
    let mut seen = HashSet::new();
    for &(group, methods) in proxy::proxy_method_registry() {
        assert!(
            !methods.is_empty(),
            "proxy route group {:?} must register at least one method",
            group
        );
        for &method in methods {
            assert!(
                seen.insert(method),
                "proxy method {} is registered more than once",
                method
            );
            assert_eq!(
                proxy::proxy_route_group_for_method(method),
                Some(group),
                "proxy method {} should resolve back to its registered group",
                method
            );
        }
    }

    for (route, expected_group) in [
        ("login/qr/key", proxy::ProxyRouteGroup::Auth),
        ("search/hot/detail", proxy::ProxyRouteGroup::Search),
        ("song/url/v1", proxy::ProxyRouteGroup::Catalog),
        ("top/playlist/highquality", proxy::ProxyRouteGroup::Playlist),
        ("user/cloud/del", proxy::ProxyRouteGroup::User),
        ("user/cloud/detail", proxy::ProxyRouteGroup::User),
        ("cloud/match", proxy::ProxyRouteGroup::Cloud),
        ("cloud/import", proxy::ProxyRouteGroup::Cloud),
        ("cloud/upload/token/alloc", proxy::ProxyRouteGroup::Cloud),
        ("cloud/upload/complete/pub", proxy::ProxyRouteGroup::Cloud),
        ("recommend/songs", proxy::ProxyRouteGroup::Recommend),
        ("dj/category/recommend", proxy::ProxyRouteGroup::Dj),
        ("mv/first", proxy::ProxyRouteGroup::Mv),
        ("video/detail", proxy::ProxyRouteGroup::Mv),
        ("comment/like", proxy::ProxyRouteGroup::Comment),
    ] {
        let method = route_to_method(&normalize_route(route));
        assert_eq!(
            proxy::proxy_route_group_for_method(&method),
            Some(expected_group),
            "route {} should resolve through the raw proxy registry",
            route
        );
    }

    assert_eq!(proxy::proxy_route_group_for_method("missing_method"), None);
}

#[test]
fn raw_proxy_method_registry_matches_handler_table() {
    let registry_methods: HashSet<&str> = proxy::proxy_method_registry()
        .iter()
        .flat_map(|(_, methods)| methods.iter().copied())
        .collect();
    let handler_methods: HashSet<&str> = proxy::proxy_handler_method_names().into_iter().collect();

    assert_eq!(
        registry_methods, handler_methods,
        "proxy method registry and handler table must stay in sync"
    );
}

#[test]
fn merged_query_prefers_body_then_cookie_param() {
    let headers = header_map_with_cookie("foo=header; other=1");
    let body = br#"{"foo":"body","cookie":"foo=param; traced=1","ua":"pc","proxy":"http://127.0.0.1:9000"}"#;
    let query = extract_merged_query(
        &headers,
        Some("foo=query&realIP=1.2.3.4"),
        body,
        Some("application/json"),
    )
    .expect("query should parse");

    assert_eq!(query.cookie.as_deref(), Some("foo=param; traced=1"));
    assert_eq!(query.real_ip.as_deref(), Some("1.2.3.4"));
    assert_eq!(query.ua.as_deref(), Some("pc"));
    assert_eq!(query.proxy, None);
    assert_eq!(query.params.get("foo").map(String::as_str), Some("body"));
}

#[test]
fn apply_query_overrides_extracts_known_fields() {
    let mut query = Query::new()
        .param("randomCNIP", "true")
        .param("proxy", "http://127.0.0.1:9000")
        .param("realIP", " 192.0.2.1 ")
        .param("ua", " AudioPlayer/2.0 ")
        .param("e_r", "1")
        .param("domain", "https://music.163.com");

    apply_query_overrides(&mut query).expect("overrides should parse");

    assert!(query.random_cn_ip);
    assert_eq!(query.proxy, None);
    assert_eq!(query.real_ip.as_deref(), Some("192.0.2.1"));
    assert_eq!(query.ua.as_deref(), Some("AudioPlayer/2.0"));
    assert_eq!(query.e_r, Some(true));
    assert_eq!(query.domain.as_deref(), Some("https://music.163.com"));
    assert!(query.params.is_empty());
}

#[test]
fn query_overrides_reject_invalid_real_ip_and_user_agent() {
    for real_ip in ["localhost", "2001:db8::1", "999.1.1.1"] {
        let mut query = Query::new().param("realIP", real_ip);
        assert!(
            apply_query_overrides(&mut query).is_err(),
            "expected realIP {real_ip:?} to be rejected"
        );
    }

    for ua in [
        "line\nbreak".to_string(),
        "non-ascii-\u{7528}\u{6237}".to_string(),
        "a".repeat(513),
    ] {
        let mut query = Query::new().param("ua", &ua);
        assert!(
            apply_query_overrides(&mut query).is_err(),
            "expected ua override to be rejected"
        );
    }
}

#[test]
fn request_option_never_forwards_proxy_override() {
    let mut query = Query::new();
    query.proxy = Some("http://127.0.0.1:9000".to_string());
    query.cookie = Some("MUSIC_U=session".to_string());

    let option = proxy::request_option_from_query(&query, CryptoType::Weapi);

    assert_eq!(option.proxy, None);
    assert_eq!(option.cookie.as_deref(), Some("MUSIC_U=session"));
}

#[test]
fn domain_override_requires_https_and_allowlist() {
    let http_err =
        normalize_domain_override("http://music.163.com").expect_err("http should be rejected");
    assert!(http_err.contains("https"));

    let host_err = normalize_domain_override("https://example.com")
        .expect_err("non-allowlisted host should be rejected");
    assert!(host_err.contains("not allowed"));
}

async fn read_json_body(response: actix_web::HttpResponse) -> Value {
    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .expect("body should serialize");
    serde_json::from_slice(&body).expect("body should be JSON")
}

#[actix_web::test]
async fn raw_success_response_preserves_upstream_body_code() {
    let response = build_success_response(ApiResponse {
        status: 200,
        body: json!({
            "code": 803,
            "message": "authorized",
            "cookie": "from_upstream=1",
        }),
        cookie: Vec::new(),
    });

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        read_json_body(response).await,
        json!({
            "code": 803,
            "message": "authorized",
            "cookie": "from_upstream=1",
        }),
        "raw /api/ncm responses must keep upstream body fields verbatim"
    );
}

#[actix_web::test]
async fn success_response_forwards_set_cookie_headers() {
    let response = build_success_response(ApiResponse {
        status: 200,
        body: json!({ "code": 200 }),
        cookie: vec!["foo=bar; Path=/; HttpOnly".to_string()],
    });

    assert_eq!(response.status(), StatusCode::OK);
    let cookies: Vec<_> = response.headers().get_all(header::SET_COOKIE).collect();
    assert_eq!(cookies.len(), 1);
    assert_eq!(cookies[0].to_str().ok(), Some("foo=bar; Path=/; HttpOnly"));
}

#[actix_web::test]
async fn success_response_injects_joined_cookie_into_body() {
    let response = build_success_response(ApiResponse {
        status: 200,
        body: json!({ "code": 200 }),
        cookie: vec![
            "MUSIC_U=abc123; Path=/; HttpOnly".to_string(),
            "MUSIC_A_T=def456; Path=/; HttpOnly".to_string(),
        ],
    });

    let bytes = actix_web::body::to_bytes(response.into_body())
        .await
        .expect("body should serialize");
    let parsed: Value = serde_json::from_slice(&bytes).expect("body is JSON");
    assert_eq!(
        parsed.get("cookie").and_then(Value::as_str),
        Some("MUSIC_U=abc123; MUSIC_A_T=def456"),
        "joined cookie pairs (without attributes) should appear in body"
    );
}

#[actix_web::test]
async fn success_response_preserves_upstream_cookie_field() {
    // /login/qr/check populates `cookie` itself; we must not clobber it.
    let response = build_success_response(ApiResponse {
        status: 200,
        body: json!({ "code": 803, "cookie": "from_upstream=1" }),
        cookie: vec!["from_set_cookie=2; Path=/".to_string()],
    });

    let bytes = actix_web::body::to_bytes(response.into_body())
        .await
        .expect("body should serialize");
    let parsed: Value = serde_json::from_slice(&bytes).expect("body is JSON");
    assert_eq!(
        parsed.get("cookie").and_then(Value::as_str),
        Some("from_upstream=1"),
        "upstream-provided cookie field must take precedence"
    );
}

#[test]
fn join_cookie_pairs_strips_attributes() {
    let cookies = vec![
        "MUSIC_U=abc; Path=/; HttpOnly; SameSite=Lax".to_string(),
        "MUSIC_A_T=def; Domain=.music.163.com; Secure".to_string(),
        "  ".to_string(),                        // whitespace -> dropped
        "garbage_no_equals; Path=/".to_string(), // no `=` -> dropped
    ];
    assert_eq!(join_cookie_pairs(&cookies), "MUSIC_U=abc; MUSIC_A_T=def");
}

#[actix_web::test]
async fn error_response_normalizes_invalid_param() {
    let response = build_error_response(NcmError::InvalidParam("bad input".to_string()));
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .expect("body should serialize");
    assert_eq!(body, br#"{"code":400,"msg":"bad input"}"#.as_slice());
}

#[actix_web::test]
async fn raw_rate_limit_error_keeps_http_status_and_upstream_code_distinct() {
    let response = build_error_response(NcmError::RateLimited("slow down".to_string()));

    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        read_json_body(response).await,
        json!({"code": 503, "msg": "slow down"}),
        "raw /api/ncm errors expose the upstream-compatible body code"
    );
}

#[actix_web::test]
async fn raw_api_error_keeps_upstream_406_message() {
    let response = build_error_response(NcmError::Api {
        code: 406,
        msg: "request risk blocked".to_string(),
    });

    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    assert_eq!(
        read_json_body(response).await,
        json!({"code": 406, "msg": "request risk blocked"}),
        "raw /api/ncm errors should leave upstream code/msg readable by the frontend"
    );
}

async fn read_canonical_error_body(response: actix_web::HttpResponse) -> Value {
    read_json_body(response).await
}

#[actix_web::test]
async fn upstream_error_maps_auth_required_to_canonical_envelope() {
    let response =
        ncm_upstream_error_response(NcmError::AuthRequired("login required".to_string()));
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_canonical_error_body(response).await,
        json!({"status": "error", "message": "login required"})
    );
}

#[actix_web::test]
async fn upstream_error_maps_invalid_param_to_canonical_envelope() {
    let response = ncm_upstream_error_response(NcmError::InvalidParam("missing id".to_string()));
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        read_canonical_error_body(response).await,
        json!({"status": "error", "message": "missing id"})
    );
}

#[actix_web::test]
async fn upstream_error_maps_rate_limited_to_canonical_envelope() {
    let response = ncm_upstream_error_response(NcmError::RateLimited("slow down".to_string()));
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        read_canonical_error_body(response).await,
        json!({"status": "error", "message": "slow down"})
    );
}

#[actix_web::test]
async fn upstream_error_maps_timeout_to_canonical_envelope() {
    let response = ncm_upstream_error_response(NcmError::Timeout("upstream slow".to_string()));
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(
        read_canonical_error_body(response).await,
        json!({"status": "error", "message": "upstream slow"})
    );
}

#[actix_web::test]
async fn upstream_error_maps_api_to_bad_gateway() {
    let response = ncm_upstream_error_response(NcmError::Api {
        code: 512,
        msg: "VIP only".to_string(),
    });
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        read_canonical_error_body(response).await,
        json!({"status": "error", "message": "VIP only"})
    );
}

#[actix_web::test]
async fn upstream_error_maps_unknown_variant_to_bad_gateway() {
    let response = ncm_upstream_error_response(NcmError::Unknown("unhandled upstream".to_string()));
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = read_canonical_error_body(response).await;
    assert_eq!(body["status"], "error");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|msg| msg.contains("unhandled upstream")),
        "expected upstream message to flow through to canonical body, got {body}"
    );
}

#[test]
fn domain_handlers_never_use_raw_proxy_error_helper() {
    const HANDLER_SOURCES: &[(&str, &str)] = &[
        ("accounts.rs", include_str!("accounts.rs")),
        ("cloud.rs", include_str!("cloud.rs")),
        ("discover.rs", include_str!("discover.rs")),
        ("playback_actions.rs", include_str!("playback_actions.rs")),
        ("playlists.rs", include_str!("playlists.rs")),
        ("search.rs", include_str!("search.rs")),
        ("tracks.rs", include_str!("tracks.rs")),
    ];

    let offenders: Vec<&str> = HANDLER_SOURCES
        .iter()
        .filter_map(|(name, content)| content.contains("build_error_response").then_some(*name))
        .collect();

    assert!(
            offenders.is_empty(),
            "build_error_response leaked into {:?}; /domain/ncm/* handlers must call \
             ncm_upstream_error_response (raw {{code, msg}} body is reserved for /api/ncm/* in proxy.rs)",
            offenders
        );
}

fn ncm_upstream_error_response(error: NcmError) -> actix_web::HttpResponse {
    crate::server::http_responses::application_error_response(error.into())
}

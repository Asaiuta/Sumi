//! HTTP route inventory generated from the declarations used by Actix.
//!
//! Export as JSON with `cargo run --example http_route_inventory`.

use actix_web::{http::Method, web, HttpRequest, HttpResponse};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct HttpRouteContract {
    pub method: &'static str,
    pub path: &'static str,
}

macro_rules! define_http_routes {
    ($($method:ident $path:literal => $handler:path),+ $(,)?) => {
        pub(crate) const HTTP_ROUTES: &[$crate::server::http_contracts::HttpRouteContract] = &[
            $($crate::server::http_contracts::HttpRouteContract {
                method: stringify!($method),
                path: $path,
            }),+
        ];

        pub(crate) fn configure_routes(cfg: &mut actix_web::web::ServiceConfig) {
            $(cfg.route($path, actix_web::web::route()
                .method(actix_web::http::Method::$method).to($handler));)+
        }
    };
}

pub(crate) use define_http_routes;

mod control {
    super::define_http_routes! {
        POST "/shutdown" => crate::server::shutdown_server,
    }
}

struct RouteGroup {
    routes: &'static [HttpRouteContract],
    configure: fn(&mut web::ServiceConfig),
}

macro_rules! route_groups {
    ($($domain:ident),+ $(,)?) => {
        &[$(RouteGroup { routes: $domain::HTTP_ROUTES, configure: $domain::configure_routes }),+]
    };
}

use super::{
    analysis, assets, diagnostics, effects, library, listening, local_playlists, ncm,
    online_settings, playback, settings_handlers, webdav_handlers, ws_handlers,
};

const GROUPS: &[RouteGroup] = route_groups![
    control,
    playback,
    analysis,
    assets,
    library,
    listening,
    local_playlists,
    effects,
    settings_handlers,
    online_settings,
    webdav_handlers,
    diagnostics,
    ncm,
    ws_handlers,
];

#[derive(Debug, Serialize)]
pub struct HttpContractInventory {
    pub routes: Vec<HttpRouteContract>,
    pub fallback_routes: Vec<HttpRouteContract>,
}

pub fn inventory() -> HttpContractInventory {
    HttpContractInventory {
        routes: GROUPS
            .iter()
            .flat_map(|group| group.routes.iter().copied())
            .collect(),
        fallback_routes: vec![HttpRouteContract {
            method: "OPTIONS",
            path: "*",
        }],
    }
}

pub(crate) fn configure_routes(cfg: &mut web::ServiceConfig) {
    // Actix does not evaluate Route guards when a Route is the default service.
    cfg.default_service(web::to(unmatched_route));
    for group in GROUPS {
        (group.configure)(cfg);
    }
}

async fn unmatched_route(request: HttpRequest) -> HttpResponse {
    if request.method() == Method::OPTIONS {
        HttpResponse::Ok().finish()
    } else {
        super::http_responses::not_found_response("Route not found")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{http::StatusCode, test as actix_test, App};
    use std::collections::BTreeSet;

    #[test]
    fn inventory_covers_all_domains_and_method_specific_routes() {
        let inventory = inventory();
        let pairs: BTreeSet<_> = inventory
            .routes
            .iter()
            .map(|route| (route.method, route.path))
            .collect();
        assert_eq!(
            pairs.len(),
            inventory.routes.len(),
            "duplicate HTTP method/path"
        );
        assert_eq!(
            pairs.len(),
            137,
            "review inventory changes across all domains"
        );
        for route in [
            ("GET", "/domain/playback/state"),
            ("GET", "/domain/playback_history/tracks"),
            ("GET", "/domain/listening/activity"),
            ("GET", "/domain/library/likes"),
            ("POST", "/domain/library/likes"),
            ("POST", "/domain/playback_history/clear"),
            ("GET", "/audio_settings"),
            ("POST", "/audio_settings/commit"),
            ("POST", "/audio_settings/preview"),
            ("POST", "/domain/dsp/saturation/transient"),
            ("GET", "/domain/webdav/sources"),
            ("POST", "/domain/webdav/sources"),
            ("GET", "/domain/online_settings"),
            ("POST", "/domain/online_settings"),
            ("GET", "/diagnostics/runtime"),
            ("GET", "/api/ncm/{tail:.*}"),
            ("POST", "/api/ncm/{tail:.*}"),
            ("GET", "/ws"),
            ("POST", "/shutdown"),
        ] {
            assert!(pairs.contains(&route), "missing {route:?}");
        }
        assert!(!pairs
            .iter()
            .any(|(_, path)| *path == "/state" || *path == "/load"));
        assert_eq!(
            inventory.fallback_routes,
            vec![HttpRouteContract {
                method: "OPTIONS",
                path: "*"
            }]
        );
        assert!(serde_json::to_value(inventory).is_ok());
    }

    #[actix_web::test]
    async fn queue_mutation_envelopes_return_committed_entries_and_preserve_failures() {
        let root =
            std::env::temp_dir().join(format!("sumi-queue-contract-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("queue.wav");
        std::fs::write(&path, b"").unwrap();
        let (owner, readiness) = sumi_application::application::AppRuntime::launch(
            sumi_application::application::AppOptions::in_directory(&root),
        )
        .unwrap();
        let state = readiness.await.unwrap().unwrap();
        let app = actix_test::init_service(
            App::new()
                .app_data(web::Data::new(state.clone()))
                .configure(configure_routes),
        )
        .await;
        for (uri, payload, count) in [
            ("/domain/queue", serde_json::json!({"paths":[path]}), 1),
            ("/domain/queue/enqueue", serde_json::json!({"path":path}), 2),
            (
                "/domain/queue/enqueue_many",
                serde_json::json!({"entries":[{"path":path}]}),
                3,
            ),
        ] {
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::post()
                    .uri(uri)
                    .set_json(payload)
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            let body: serde_json::Value = actix_test::read_body_json(response).await;
            assert_eq!(body["status"], "success");
            assert!(body.get("queue").is_none());
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::get()
                    .uri("/domain/queue")
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            let body: serde_json::Value = actix_test::read_body_json(response).await;
            assert_eq!(body["queue"].as_array().unwrap().len(), count);
        }
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::post()
                .uri("/domain/queue/enqueue_many")
                .set_json(serde_json::json!({"paths":[path], "entries":[{"path":path}]}))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let entries = state.queue().entries().unwrap().result().await.unwrap();
        assert_eq!(entries.len(), 3);

        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::post()
                .uri("/domain/queue/enqueue")
                .set_json(serde_json::json!({"path":"https://127.0.0.1/blocked.wav"}))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let entries = state.queue().entries().unwrap().result().await.unwrap();
        assert_eq!(entries.len(), 3);

        assert_ne!(entries[0].entry_id, entries[1].entry_id);
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::delete()
                .uri(&format!("/domain/queue/{}", entries[0].entry_id))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["status"], "success");
        assert!(body.get("queue").is_none());
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/queue")
                .to_request(),
        )
        .await;
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["queue"].as_array().unwrap().len(), 2);
        assert_eq!(body["queue"][0]["entry_id"], entries[1].entry_id);
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::post()
                .uri("/domain/queue/clear")
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["status"], "success");
        assert!(body.get("queue").is_none());
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/queue")
                .to_request(),
        )
        .await;
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["queue"], serde_json::json!([]));
        drop(app);
        drop(state);
        tokio::task::spawn_blocking(move || owner.shutdown())
            .await
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[actix_web::test]
    async fn history_tracks_and_clear_round_trip_preserves_media() {
        let root =
            std::env::temp_dir().join(format!("sumi-history-contract-{}", rand::random::<u64>()));
        let options = sumi_application::application::AppOptions::in_directory(&root);
        options.paths.ensure().unwrap();
        let database =
            sumi_application::app_database::AppDatabase::open(&options.paths.app_db_path).unwrap();
        let path = "D:/Music/history-contract.flac";
        let media_id = database.record_media_stub(path).unwrap();
        database
            .append_playback_history(None, path, "play", Some(0.0), None)
            .unwrap();
        drop(database);
        let (owner, readiness) =
            sumi_application::application::AppRuntime::launch(options).unwrap();
        let state = readiness.await.unwrap().unwrap();
        let app = actix_test::init_service(
            App::new()
                .app_data(web::Data::new(state.clone()))
                .configure(configure_routes),
        )
        .await;
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/playback_history/tracks?limit=1")
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(body["tracks"][0]["media_id"], media_id);
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::post()
                .uri("/domain/playback_history/clear")
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["removed"], 1);
        assert!(state
            .library()
            .recent_tracks(1)
            .unwrap()
            .result()
            .await
            .unwrap()
            .is_empty());
        drop(app);
        drop(state);
        tokio::task::spawn_blocking(move || owner.shutdown())
            .await
            .unwrap()
            .unwrap();
        let database = sumi_application::app_database::AppDatabase::open(
            sumi_application::runtime::RuntimePaths::in_directory(&root).app_db_path,
        )
        .unwrap();
        assert!(database
            .list_media_items()
            .unwrap()
            .iter()
            .any(|item| item.media_id == media_id));
        drop(database);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[actix_web::test]
    async fn listening_routes_return_measured_summary_and_ranked_tracks() {
        let root =
            std::env::temp_dir().join(format!("sumi-listening-contract-{}", rand::random::<u64>()));
        let options = sumi_application::application::AppOptions::in_directory(&root);
        options.paths.ensure().unwrap();
        let database =
            sumi_application::app_database::AppDatabase::open(&options.paths.app_db_path).unwrap();
        let snapshot = sumi_application::app_database::PlaybackRuntimeSnapshot {
            position_secs: Some(300.),
            duration_secs: Some(400.),
            volume: Some(0.),
            device_id: None,
            exclusive_mode: false,
        };
        let session = database
            .start_playback_session("D:/Music/listening.flac", "playing", &snapshot)
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let listening = database.begin_listening_session(session, now).unwrap();
        database
            .checkpoint_listening(listening, 6500, true)
            .unwrap();
        drop(database);
        let (owner, readiness) =
            sumi_application::application::AppRuntime::launch(options).unwrap();
        let state = readiness.await.unwrap().unwrap();
        let app = actix_test::init_service(
            App::new()
                .app_data(web::Data::new(state.clone()))
                .configure(configure_routes),
        )
        .await;
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/listening/summary")
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["status"], "success");
        assert_eq!(body["summary"]["week_listened_ms"], 6500);
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/listening/top_tracks?limit=6")
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["tracks"][0]["play_count"], 1);
        assert_eq!(body["tracks"][0]["listened_ms"], 6500);
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/listening/activity")
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["status"], "success");
        assert_eq!(body["activity"]["daily"][0]["play_count"], 1);
        assert_eq!(body["activity"]["hourly"][0]["play_count"], 1);
        drop(app);
        drop(state);
        tokio::task::spawn_blocking(move || owner.shutdown())
            .await
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[actix_web::test]
    async fn local_likes_validate_identity_and_publish_only_after_success() {
        let root = std::env::temp_dir().join(format!("sumi-likes-{}", rand::random::<u64>()));
        let options = sumi_application::application::AppOptions::in_directory(&root);
        options.paths.ensure().unwrap();
        let database =
            sumi_application::app_database::AppDatabase::open(&options.paths.app_db_path).unwrap();
        let media_id = database.record_media_stub("D:/Music/liked.wav").unwrap();
        drop(database);
        let (owner, readiness) =
            sumi_application::application::AppRuntime::launch(options).unwrap();
        let state = readiness.await.unwrap().unwrap();
        let mut events = state.playback().events().unwrap();
        let app = actix_test::init_service(
            App::new()
                .app_data(web::Data::new(state.clone()))
                .configure(configure_routes),
        )
        .await;
        for (id, status) in [
            ("", StatusCode::BAD_REQUEST),
            ("missing", StatusCode::NOT_FOUND),
            (media_id.as_str(), StatusCode::OK),
        ] {
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::post()
                    .uri("/domain/library/likes")
                    .set_json(serde_json::json!({"media_id":id,"liked":true}))
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), status);
            if status != StatusCode::OK {
                assert!(events.try_recv().is_err());
            }
        }
        assert_eq!(
            crate::server::ws_events::from_application(&events.try_recv().unwrap()).unwrap()
                ["type"],
            "local_likes_updated"
        );
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/library/likes")
                .to_request(),
        )
        .await;
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["media_ids"], serde_json::json!([media_id]));
        drop(app);
        drop(state);
        tokio::task::spawn_blocking(move || owner.shutdown())
            .await
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[actix_web::test]
    async fn authenticated_sidecar_readiness_reaches_playback_state() {
        use std::sync::Arc;
        let root = std::env::temp_dir().join(format!("sumi-readiness-{}", rand::random::<u64>()));
        let options = sumi_application::application::AppOptions::in_directory(&root);
        options.paths.ensure().unwrap();
        let database =
            sumi_application::app_database::AppDatabase::open(&options.paths.app_db_path).unwrap();
        let token = Arc::new("readiness-contract-test".to_string());
        drop(database);
        let (owner, readiness) =
            sumi_application::application::AppRuntime::launch(options).unwrap();
        let state = readiness.await.unwrap().unwrap();
        let app = actix_test::init_service(
            App::new()
                .app_data(web::Data::new(state.clone()))
                .wrap(crate::server::auth::BearerAuth::new(Arc::clone(&token)))
                .configure(configure_routes),
        )
        .await;
        let unauthorized = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/playback/state")
                .to_request(),
        )
        .await;
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::get()
                .uri("/domain/playback/state")
                .insert_header(("Authorization", format!("Bearer {token}")))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = actix_test::read_body_json(response).await;
        assert_eq!(body["status"], "success");
        assert!(body["state"].is_object());
        drop(app);
        drop(state);
        tokio::task::spawn_blocking(move || owner.shutdown())
            .await
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[actix_web::test]
    async fn every_inventory_method_and_path_is_registered() {
        // No AppState: extractors reject requests before any handler can mutate
        // playback, access files, or call an upstream service.
        let app = actix_test::init_service(App::new().configure(configure_routes)).await;
        for route in inventory().routes {
            let path = route
                .path
                .split('/')
                .map(|segment| {
                    if segment.starts_with('{') {
                        "42"
                    } else {
                        segment
                    }
                })
                .collect::<Vec<_>>()
                .join("/");
            let request = actix_test::TestRequest::default()
                .method(Method::from_bytes(route.method.as_bytes()).unwrap())
                .uri(&path)
                .to_request();
            let response = actix_test::call_service(&app, request).await;
            assert_ne!(
                response.status(),
                StatusCode::NOT_FOUND,
                "missing {route:?}"
            );
            assert_ne!(
                response.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "wrong method {route:?}"
            );
        }
        let response = actix_test::call_service(
            &app,
            actix_test::TestRequest::default()
                .method(Method::OPTIONS)
                .uri("/unlisted-preflight")
                .to_request(),
        )
        .await;
        assert!(response.status().is_success());
        for (method, path) in [
            (Method::GET, "/state"),
            (Method::POST, "/unregistered"),
            (Method::PUT, "/domain/playback/state"),
            (Method::POST, "/domain/dsp/eq"),
            (Method::POST, "/domain/dsp/eq_type"),
            (Method::POST, "/domain/output/optimizations"),
            (Method::POST, "/domain/dsp/crossfeed"),
            (Method::POST, "/domain/dsp/saturation"),
            (Method::POST, "/domain/dsp/dynamic_loudness"),
            (Method::POST, "/domain/dsp/noise_shaper_curve"),
            (Method::POST, "/domain/output/bits"),
        ] {
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::default()
                    .method(method)
                    .uri(path)
                    .to_request(),
            )
            .await;
            assert_eq!(
                response.status(),
                StatusCode::NOT_FOUND,
                "fallback accepted {path}"
            );
        }
    }
}

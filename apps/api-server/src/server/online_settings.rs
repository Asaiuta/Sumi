//! Optional HTTP envelopes for online settings.
use super::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::{online::OnlineSettings, AppServices};

crate::server::http_contracts::define_http_routes! {
    GET "/domain/online_settings" => get_online_settings,
    POST "/domain/online_settings" => save_online_settings,
}

async fn get_online_settings(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.online().settings()).await {
        Ok(settings) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "settings":settings}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn save_online_settings(
    data: web::Data<AppServices>,
    body: web::Json<OnlineSettings>,
) -> HttpResponse {
    match complete(data.online().save_settings(body.into_inner())).await {
        Ok(settings) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "settings":settings}))
        }
        Err(error) => application_error_response(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[actix_web::test]
    async fn failed_save_returns_500_and_get_keeps_previous_settings() {
        use actix_web::{test, App};
        let root = std::env::temp_dir().join(format!(
            "sumi-online-http-failure-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (owner, readiness) = sumi_application::application::AppRuntime::launch(
            sumi_application::application::AppOptions::in_directory(&root),
        )
        .unwrap();
        let state = readiness.await.unwrap().unwrap();
        std::fs::create_dir(root.join(audio_runtime_paths::FILE_ONLINE_SETTINGS)).unwrap();
        let before = state.online().settings().unwrap().result().await.unwrap();
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(state.clone()))
                .configure(configure_routes),
        )
        .await;
        let response = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/domain/online_settings")
                .set_json(OnlineSettings {
                    cache_enabled: false,
                    ..before.clone()
                })
                .to_request(),
        )
        .await;
        assert_eq!(
            response.status(),
            actix_web::http::StatusCode::INTERNAL_SERVER_ERROR
        );
        let body: serde_json::Value = test::call_and_read_body_json(
            &app,
            test::TestRequest::get()
                .uri("/domain/online_settings")
                .to_request(),
        )
        .await;
        assert_eq!(body["settings"], serde_json::to_value(before).unwrap());
        drop(app);
        drop(state);
        tokio::task::spawn_blocking(move || owner.shutdown())
            .await
            .unwrap()
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}

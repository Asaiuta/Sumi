use super::http_requests::{WebDavBrowseRequest, WebDavDefaultRequest, WebDavSourceUpsertRequest};
use crate::server::http_responses::{application_error_response, complete, success_response};
use actix_web::{web, HttpResponse};
use sumi_application::application::{webdav::SaveSource, AppServices};

#[derive(serde::Deserialize)]
struct WebDavSourcePath {
    source_key: String,
}

crate::server::http_contracts::define_http_routes! {
    POST "/domain/webdav/sources" => upsert_webdav_source,
    GET "/domain/webdav/sources" => list_webdav_sources,
    POST "/domain/webdav/sources/default" => set_default_webdav_source,
    GET "/domain/webdav/sources/{source_key}" => get_webdav_source,
    DELETE "/domain/webdav/sources/{source_key}" => delete_webdav_source,
    GET "/domain/webdav/browse" => webdav_browse,
}

async fn webdav_browse(
    data: web::Data<AppServices>,
    query: web::Query<WebDavBrowseRequest>,
) -> HttpResponse {
    match complete(data.webdav().browse(query.path.clone())).await {
        Ok(result) => HttpResponse::Ok().json(
            serde_json::json!({"status":"success", "path":result.path, "entries":result.entries}),
        ),
        Err(error) => application_error_response(error),
    }
}

async fn list_webdav_sources(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.webdav().sources()).await {
        Ok(sources) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "sources":sources}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_webdav_source(
    data: web::Data<AppServices>,
    path: web::Path<WebDavSourcePath>,
) -> HttpResponse {
    match complete(data.webdav().source(path.source_key.clone())).await {
        Ok(source) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "source":source}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn upsert_webdav_source(
    data: web::Data<AppServices>,
    body: web::Json<WebDavSourceUpsertRequest>,
) -> HttpResponse {
    match complete(data.webdav().save(SaveSource {
        source_key: body.source_key.clone(),
        display_name: body.display_name.clone(),
        base_url: body.base_url.clone(),
        username: body.username.clone(),
        password: body.password.clone(),
        make_default: body.is_default.unwrap_or(false),
    }))
    .await
    {
        Ok(source) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "source":source}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn set_default_webdav_source(
    data: web::Data<AppServices>,
    body: web::Json<WebDavDefaultRequest>,
) -> HttpResponse {
    match complete(data.webdav().set_default(body.source_key.clone())).await {
        Ok(source) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "source":source}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn delete_webdav_source(
    data: web::Data<AppServices>,
    path: web::Path<WebDavSourcePath>,
) -> HttpResponse {
    match complete(data.webdav().delete(path.source_key.clone())).await {
        Ok(()) => success_response("WebDAV source deleted"),
        Err(error) => application_error_response(error),
    }
}

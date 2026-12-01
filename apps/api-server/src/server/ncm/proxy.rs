use super::types::NeteasePath;
use crate::server::http_responses::{application_error_response, complete};
use actix_web::http::header;
use actix_web::{web, HttpRequest, HttpResponse};
use sumi_application::application::AppServices;

mod registry;
mod request;
mod response;

use registry::{dispatch, DispatchError};
#[cfg(test)]
pub(super) use registry::{
    login_qr_check_payload, login_qr_key_payload, proxy_handler_method_names,
    proxy_method_registry, proxy_route_group_for_method, request_option_from_query,
    ProxyRouteGroup,
};
#[cfg(test)]
pub(super) use request::{apply_query_overrides, normalize_domain_override};
pub(super) use request::{extract_merged_query, normalize_route, route_to_method};
#[cfg(test)]
pub(super) use response::join_cookie_pairs;
use response::json_error;
pub(super) use response::{build_error_response, build_success_response};

pub(super) async fn handle_request(
    data: web::Data<AppServices>,
    req: HttpRequest,
    body: web::Bytes,
    path: web::Path<NeteasePath>,
) -> HttpResponse {
    let route = normalize_route(&path.tail);
    if route.is_empty() {
        return json_error(
            actix_web::http::StatusCode::BAD_REQUEST,
            400,
            "Missing NCM route",
        );
    }

    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());

    let query = match extract_merged_query(req.headers(), req.uri().query(), &body, content_type) {
        Ok(query) => query,
        Err(err) => return json_error(actix_web::http::StatusCode::BAD_REQUEST, 400, &err),
    };
    let start = std::time::Instant::now();
    let method = route_to_method(&route);
    let result = match complete(
        data.ncm()
            .forward_raw(query, move |client, query| async move {
                dispatch(&client, &method, &query).await
            }),
    )
    .await
    {
        Ok(result) => result,
        Err(error) => return application_error_response(error),
    };

    match result {
        Ok(response) => {
            log::info!(
                "NCM {} -> {} ({:.1?})",
                route,
                response.status,
                start.elapsed()
            );
            build_success_response(response)
        }
        Err(DispatchError::UnsupportedRoute) => json_error(
            actix_web::http::StatusCode::NOT_FOUND,
            404,
            &format!("Unsupported NCM route: {}", route),
        ),
        Err(DispatchError::RegistryDrift { method, group }) => {
            log::error!(
                "NCM proxy registry drift: method {} is registered in {:?} but has no handler",
                method,
                group
            );
            json_error(
                actix_web::http::StatusCode::INTERNAL_SERVER_ERROR,
                500,
                &format!(
                    "NCM proxy route is registered without a handler: {}",
                    method
                ),
            )
        }
        Err(DispatchError::Ncm(err)) => {
            log::warn!("NCM {} -> ERROR: {} ({:.1?})", route, err, start.elapsed());
            build_error_response(err)
        }
    }
}

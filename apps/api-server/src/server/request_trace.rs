use actix_web::{
    dev::{Service, ServiceRequest, ServiceResponse, Transform},
    http::header::{HeaderName, HeaderValue},
    Error, HttpMessage, HttpRequest,
};
use std::{
    future::{ready, Future, Ready},
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    task::{Context, Poll},
};

const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

#[derive(Clone)]
pub(crate) struct RequestTrace {
    process_id: u32,
    sequence: Arc<AtomicU64>,
}

impl RequestTrace {
    pub(crate) fn new() -> Self {
        Self::with_sequence(std::process::id(), 1)
    }

    fn with_sequence(process_id: u32, first: u64) -> Self {
        Self {
            process_id,
            sequence: Arc::new(AtomicU64::new(first)),
        }
    }

    fn next(&self) -> RequestId {
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        RequestId(Arc::from(format!("{:x}-{sequence:016x}", self.process_id)))
    }
}

#[derive(Clone)]
struct RequestId(Arc<str>);

pub(crate) fn request_id(request: &HttpRequest) -> Option<String> {
    request
        .extensions()
        .get::<RequestId>()
        .map(|request_id| request_id.0.to_string())
}

impl<S, B> Transform<S, ServiceRequest> for RequestTrace
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type InitError = ();
    type Transform = RequestTraceService<S>;
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(RequestTraceService {
            service,
            trace: self.clone(),
        }))
    }
}

pub(crate) struct RequestTraceService<S> {
    service: S,
    trace: RequestTrace,
}

impl<S, B> Service<ServiceRequest> for RequestTraceService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>>>>;

    fn poll_ready(&self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.service.poll_ready(context)
    }

    fn call(&self, request: ServiceRequest) -> Self::Future {
        let request_id = self.trace.next();
        request.extensions_mut().insert(request_id.clone());
        let response_id = Arc::clone(&request_id.0);
        let future = self.service.call(request);

        Box::pin(async move {
            let mut response = future.await?;
            let value = HeaderValue::from_bytes(response_id.as_bytes())
                .expect("generated request IDs are valid header values");
            response
                .response_mut()
                .headers_mut()
                .insert(REQUEST_ID_HEADER, value);
            Ok(response)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{http::StatusCode, test as actix_test, web, App, HttpResponse};
    use std::sync::Mutex;

    async fn raw_proxy_response(
        request: HttpRequest,
        observed: web::Data<Mutex<Vec<String>>>,
    ) -> HttpResponse {
        observed
            .lock()
            .expect("observed IDs lock")
            .push(request_id(&request).expect("request trace middleware ran"));
        HttpResponse::BadGateway().json(serde_json::json!({
            "code": 502,
            "msg": "upstream failure"
        }))
    }

    #[actix_web::test]
    async fn request_id_matches_response_header_and_preserves_raw_proxy_body() {
        let observed = web::Data::new(Mutex::new(Vec::<String>::new()));
        let app = actix_test::init_service(
            App::new()
                .app_data(observed.clone())
                .wrap(RequestTrace::with_sequence(17, 42))
                .route("/api/ncm/proxy", web::get().to(raw_proxy_response)),
        )
        .await;

        for suffix in ["000000000000002a", "000000000000002b"] {
            let expected = format!("11-{suffix}");
            let response = actix_test::call_service(
                &app,
                actix_test::TestRequest::get()
                    .uri("/api/ncm/proxy?token=secret")
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            assert_eq!(
                response
                    .headers()
                    .get("x-request-id")
                    .unwrap()
                    .to_str()
                    .unwrap(),
                expected.as_str()
            );
            let body: serde_json::Value = actix_test::read_body_json(response).await;
            assert_eq!(
                body,
                serde_json::json!({
                    "code": 502,
                    "msg": "upstream failure"
                })
            );
        }

        assert_eq!(
            *observed.lock().expect("observed IDs lock"),
            vec![
                "11-000000000000002a".to_owned(),
                "11-000000000000002b".to_owned(),
            ]
        );
    }
}

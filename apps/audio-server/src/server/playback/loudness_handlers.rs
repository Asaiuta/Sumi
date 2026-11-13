use super::types::ScanTaskPath;
use crate::server::request_types::{
    application_error_response, complete, LoadRequest, ScanBackgroundRequest,
};
use actix_web::{web, HttpResponse};
use lyne_app::application::{
    analysis::tasks::{CancelResult, TaskKind},
    jobs::Cancellation,
    queue::QueueSource,
    AppServices,
};

pub(super) async fn get_loudness_info(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.analysis().loudness()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "loudness":value}))
        }
        Err(error) => analysis_error_response(error),
    }
}
pub(super) async fn scan_track_loudness(
    data: web::Data<AppServices>,
    body: web::Json<LoadRequest>,
) -> HttpResponse {
    match complete(data.analysis().scan_loudness(QueueSource { path: body.path.clone(), source_key: body.source_key.clone() }, Cancellation::default())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "source":value.source, "track_loudness":value.track_loudness})),
        Err(error) => analysis_error_response(error),
    }
}
pub(super) async fn scan_loudness_background(
    data: web::Data<AppServices>,
    body: web::Json<ScanBackgroundRequest>,
) -> HttpResponse {
    match complete(data.analysis().start_loudness(
        QueueSource {
            path: body.path.clone(),
            source_key: body.source_key.clone(),
        },
        body.store.unwrap_or(true),
    ))
    .await
    {
        Ok(value) => HttpResponse::Accepted().json(
            serde_json::json!({"status":"success", "task_id":value.task_id, "path":value.path}),
        ),
        Err(error) => analysis_error_response(error),
    }
}
pub(super) async fn get_scan_loudness_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    match complete(data.analysis().task(path.task_id, TaskKind::ScanLoudness)).await {
        Ok(value) => HttpResponse::Ok()
            .json(serde_json::json!({"status":"success", "task_id":path.task_id, "task":value})),
        Err(error) => analysis_error_response(error),
    }
}
pub(super) async fn cancel_scan_loudness_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    match complete(data.analysis().cancel(path.task_id, TaskKind::ScanLoudness)).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "task_id":path.task_id, "message":match value { CancelResult::Canceled => "Scan task canceled", CancelResult::AlreadyFinished => "Task already finished" }})),
        Err(error) => analysis_error_response(error),
    }
}

pub(super) fn analysis_error_response(error: lyne_app::application::AppError) -> HttpResponse {
    match error {
        lyne_app::application::AppError::Busy => {
            crate::server::request_types::too_many_requests_response(
                "Too many analysis jobs in progress, please retry later",
            )
        }
        other => application_error_response(other),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn analysis_errors_preserve_timeout_and_overload_status() {
        assert_eq!(
            analysis_error_response(lyne_app::application::AppError::Busy).status(),
            429
        );
        assert_eq!(
            analysis_error_response(lyne_app::application::AppError::Timeout(
                "operation timed out".into()
            ))
            .status(),
            504
        );
    }
}

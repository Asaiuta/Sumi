//! Analysis admission, task queries and cancellation HTTP contracts.
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use serde::Deserialize;
use sumi_application::application::AppServices;

use crate::server::http_requests::{LoadRequest, ScanBackgroundRequest};
use sumi_application::application::{
    analysis::{
        automix::AutomixRequest,
        tasks::{CancelResult, TaskKind},
    },
    jobs::Cancellation,
    queue::QueueSource,
};

#[derive(Deserialize)]
struct TasksQuery {
    limit: Option<usize>,
    task_type: Option<String>,
}

#[derive(Deserialize)]
struct ScanTaskPath {
    task_id: u64,
}

async fn get_recent_analysis_tasks(
    data: web::Data<AppServices>,
    query: web::Query<TasksQuery>,
) -> HttpResponse {
    use sumi_application::application::analysis::tasks::TaskKind;
    let kind = match query.task_type.as_deref() {
        None => None,
        Some("scan_loudness") => Some(TaskKind::ScanLoudness),
        Some("library_scan") => Some(TaskKind::LibraryScan),
        Some(_) => {
            return HttpResponse::Ok().json(serde_json::json!({"status": "success", "tasks": []}));
        }
    };
    match complete(data.analysis().tasks(kind, query.limit.unwrap_or(50))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "tasks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_library_scan_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    match complete(data.analysis().task(
        path.task_id,
        sumi_application::application::analysis::tasks::TaskKind::LibraryScan,
    ))
    .await
    {
        Ok(value) => HttpResponse::Ok()
            .json(serde_json::json!({"status":"success", "task_id":path.task_id, "task":value})),
        Err(error) => analysis_error_response(error),
    }
}

async fn cancel_library_scan_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    use sumi_application::application::analysis::tasks::{CancelResult, TaskKind};
    match complete(data.analysis().cancel(path.task_id, TaskKind::LibraryScan)).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "task_id":path.task_id, "message":match value { CancelResult::Canceled => "Library scan task canceled", CancelResult::AlreadyFinished => "Task already finished" }})),
        Err(error) => analysis_error_response(error),
    }
}

async fn scan_library_root(
    data: web::Data<AppServices>,
    body: web::Json<sumi_application::application::analysis::LibraryScanRequest>,
) -> HttpResponse {
    match complete(data.analysis().scan_library(body.into_inner())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "task_id":value.task_id, "root_id":value.root_id, "scanned_files":0, "indexed_files":0})),
        Err(error) => analysis_error_response(error),
    }
}

async fn get_loudness_info(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.analysis().loudness()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "loudness":value}))
        }
        Err(error) => analysis_error_response(error),
    }
}
async fn scan_track_loudness(
    data: web::Data<AppServices>,
    body: web::Json<LoadRequest>,
) -> HttpResponse {
    match complete(data.analysis().scan_loudness(QueueSource { path: body.path.clone(), source_key: body.source_key.clone() }, Cancellation::default())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "source":value.source, "track_loudness":value.track_loudness})),
        Err(error) => analysis_error_response(error),
    }
}
async fn scan_loudness_background(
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
async fn get_scan_loudness_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    match complete(data.analysis().task(path.task_id, TaskKind::ScanLoudness)).await {
        Ok(value) => HttpResponse::Ok()
            .json(serde_json::json!({"status":"success", "task_id":path.task_id, "task":value})),
        Err(error) => analysis_error_response(error),
    }
}
async fn cancel_scan_loudness_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    match complete(data.analysis().cancel(path.task_id, TaskKind::ScanLoudness)).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "task_id":path.task_id, "message":match value { CancelResult::Canceled => "Scan task canceled", CancelResult::AlreadyFinished => "Task already finished" }})),
        Err(error) => analysis_error_response(error),
    }
}

fn analysis_error_response(error: sumi_application::application::AppError) -> HttpResponse {
    match error {
        sumi_application::application::AppError::Busy => {
            crate::server::http_responses::too_many_requests_response(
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
            analysis_error_response(sumi_application::application::AppError::Busy).status(),
            429
        );
        assert_eq!(
            analysis_error_response(sumi_application::application::AppError::Timeout(
                "operation timed out".into()
            ))
            .status(),
            504
        );
    }
}

async fn analyze_automix_track(
    data: web::Data<AppServices>,
    body: web::Json<AutomixRequest>,
) -> HttpResponse {
    match complete(data.analysis().automix(body.into_inner(), Cancellation::default())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "source":value.source, "analysis":value.analysis})),
        Err(error) => analysis_error_response(error),
    }
}

crate::server::http_contracts::define_http_routes! {
    GET "/domain/analysis_tasks" => get_recent_analysis_tasks,
    GET "/domain/library/scan_tasks/{task_id}" => get_library_scan_task,
    POST "/domain/library/scan_tasks/{task_id}/cancel" => cancel_library_scan_task,
    POST "/domain/library/scan" => scan_library_root,
    GET "/domain/loudness/info" => get_loudness_info,
    POST "/domain/loudness/scan_track" => scan_track_loudness,
    POST "/domain/loudness/scan_background" => scan_loudness_background,
    GET "/domain/loudness/tasks/{task_id}" => get_scan_loudness_task,
    POST "/domain/loudness/tasks/{task_id}/cancel" => cancel_scan_loudness_task,
    POST "/domain/automix/analyze" => analyze_automix_track,
}

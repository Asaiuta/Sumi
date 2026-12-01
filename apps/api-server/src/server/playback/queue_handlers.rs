//! HTTP parsing and envelopes for the application queue service.
use super::types::{
    LibraryQueueMediaIdsRequest, PlayQueueRequest, QueueEnqueueManyRequest, QueueEnqueueRequest,
    QueueEntryPath, QueueReplaceRequest, QueueSourceInput,
};
use crate::server::http_requests::QueueNextRequest;
use crate::server::http_responses::{application_error_response, complete, ApiResponse};
use actix_web::{web, HttpResponse};
use sumi_application::app_database::QueueEntryRecord;
use sumi_application::application::{jobs::Ticket, queue::QueueSource, AppError, AppServices};

fn sources(
    paths: Vec<String>,
    entries: Vec<QueueSourceInput>,
) -> Result<Vec<QueueSource>, AppError> {
    if !paths.is_empty() && !entries.is_empty() {
        return Err(AppError::InvalidInput(
            "provide either paths or entries, not both".into(),
        ));
    }
    Ok(if entries.is_empty() {
        paths
            .into_iter()
            .map(|path| QueueSource {
                path,
                source_key: None,
            })
            .collect()
    } else {
        entries
            .into_iter()
            .map(|entry| QueueSource {
                path: entry.path,
                source_key: entry.source_key,
            })
            .collect()
    })
}

async fn entries_response(ticket: Result<Ticket<Vec<QueueEntryRecord>>, AppError>) -> HttpResponse {
    match complete(ticket).await {
        Ok(queue) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "queue": queue}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn queue_mutation_response(
    mutation: Result<Ticket<()>, AppError>,
) -> HttpResponse {
    match complete(mutation).await {
        Ok(()) => HttpResponse::Ok().json(ApiResponse::success("Queue updated")),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn queue_next(
    data: web::Data<AppServices>,
    body: web::Json<QueueNextRequest>,
) -> HttpResponse {
    match complete(data.queue().preload(
        QueueSource {
            path: body.path.clone(),
            source_key: body.source_key.clone(),
        },
        body.entry_id,
    ))
    .await
    {
        Ok(()) => HttpResponse::Ok().json(ApiResponse::success("Queued for gapless playback")),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn play_from_persistent_queue(
    data: web::Data<AppServices>,
    body: web::Json<PlayQueueRequest>,
) -> HttpResponse {
    match complete(data.queue().play(body.entry_id, body.source_path.clone())).await {
        Ok(snapshot) => HttpResponse::Ok().json(ApiResponse::success_with_state(
            "Queue playback started",
            snapshot,
        )),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn play_next_queue_entry(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.queue().next()).await {
        Ok(result) => HttpResponse::Ok().json(ApiResponse::success_with_state(
            if result.from_preload {
                "Next queue entry started from preload"
            } else {
                "Next queue entry started"
            },
            result.snapshot,
        )),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn play_previous_queue_entry(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.queue().previous()).await {
        Ok(snapshot) => HttpResponse::Ok().json(ApiResponse::success_with_state(
            "Previous queue entry started",
            snapshot,
        )),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_queue_adjacent_entries(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.queue().adjacent()).await {
        Ok(adjacent) => HttpResponse::Ok().json(serde_json::json!({"status": "success", "previous_entry_id": adjacent.previous_entry_id, "next_entry_id": adjacent.next_entry_id})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn cancel_preload(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.queue().cancel_preload()).await {
        Ok(()) => HttpResponse::Ok().json(ApiResponse::success("Preload cancelled")),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_queue_snapshot_domain(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.queue().snapshot()).await {
        Ok(snapshot) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "queue_snapshot": snapshot})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_persistent_queue(data: web::Data<AppServices>) -> HttpResponse {
    entries_response(data.queue().entries()).await
}

pub(super) async fn replace_persistent_queue(
    data: web::Data<AppServices>,
    body: web::Json<QueueReplaceRequest>,
) -> HttpResponse {
    let body = body.into_inner();
    let request =
        sources(body.paths, body.entries).and_then(|sources| data.queue().replace(sources));
    queue_mutation_response(request).await
}

pub(super) async fn enqueue_persistent_queue(
    data: web::Data<AppServices>,
    body: web::Json<QueueEnqueueRequest>,
) -> HttpResponse {
    let body = body.into_inner();
    queue_mutation_response(data.queue().enqueue(vec![QueueSource {
        path: body.path,
        source_key: body.source_key,
    }]))
    .await
}

pub(super) async fn enqueue_persistent_queue_many(
    data: web::Data<AppServices>,
    body: web::Json<QueueEnqueueManyRequest>,
) -> HttpResponse {
    let body = body.into_inner();
    let request =
        sources(body.paths, body.entries).and_then(|sources| data.queue().enqueue(sources));
    queue_mutation_response(request).await
}

pub(super) async fn remove_persistent_queue_entry(
    data: web::Data<AppServices>,
    path: web::Path<QueueEntryPath>,
) -> HttpResponse {
    queue_mutation_response(data.queue().remove(path.entry_id)).await
}

pub(super) async fn clear_persistent_queue(data: web::Data<AppServices>) -> HttpResponse {
    queue_mutation_response(data.queue().clear()).await
}

pub(super) async fn replace_queue_from_media_ids(
    data: web::Data<AppServices>,
    body: web::Json<LibraryQueueMediaIdsRequest>,
) -> HttpResponse {
    match complete(data.queue().replace_from_media(body.media_ids.clone(), body.start_media_id.clone())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "state":value.state, "queued_count":value.queued_count})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn enqueue_queue_from_media_ids(
    data: web::Data<AppServices>,
    body: web::Json<LibraryQueueMediaIdsRequest>,
) -> HttpResponse {
    queue_mutation_response(data.queue().enqueue_media(body.media_ids.clone())).await
}

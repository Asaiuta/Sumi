//! Local catalog, roots and metadata HTTP contracts.
use crate::server::http_responses::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use sumi_application::application::AppServices;

use sumi_application::application::library::ExternalMetadata;
use sumi_application::library_catalog::{
    LibraryTrackGroupKind, LibraryTrackGroupsQuery, LibraryTrackViewQuery, LibraryTrackViewRange,
    LibraryTrackViewSort, LibraryTrackViewSortField, LibraryTrackViewSortOrder,
};
mod requests;
use requests::*;

use serde::Deserialize;

#[derive(Deserialize)]
struct LocalLikeRequest {
    media_id: String,
    liked: bool,
}

async fn get_local_likes(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().likes()).await {
        Ok(ids) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "media_ids":ids}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn set_local_like(
    data: web::Data<AppServices>,
    body: web::Json<LocalLikeRequest>,
) -> HttpResponse {
    match complete(data.library().set_liked(body.media_id.clone(), body.liked)).await {
        Ok(ids) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "media_ids":ids}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_media_items(
    data: web::Data<AppServices>,
    query: web::Query<LibraryItemsQuery>,
) -> HttpResponse {
    match complete(data.library().media(if query.all.unwrap_or(false) {
        None
    } else {
        Some(query.limit.unwrap_or(100))
    }))
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "media_items": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_library_track_summaries(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().catalog()).await {
        Ok(catalog) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success", "revision": catalog.stats.revision,
            "total_count": catalog.stats.total_count, "total_size_bytes": catalog.stats.total_size_bytes,
            "folders": catalog.folders, "tracks": catalog.tracks,
        })),
        Err(error) => application_error_response(error),
    }
}

async fn get_library_track_view(
    data: web::Data<AppServices>,
    body: web::Json<LibraryTrackViewRequest>,
) -> HttpResponse {
    let query = LibraryTrackViewQuery {
        queries: body.queries.clone(),
        folder_path: body.folder_path.clone(),
        sort: LibraryTrackViewSort {
            field: match body.sort.field {
                LibraryTrackViewSortFieldRequest::Default => LibraryTrackViewSortField::Default,
                LibraryTrackViewSortFieldRequest::Title => LibraryTrackViewSortField::Title,
                LibraryTrackViewSortFieldRequest::Artist => LibraryTrackViewSortField::Artist,
                LibraryTrackViewSortFieldRequest::Album => LibraryTrackViewSortField::Album,
                LibraryTrackViewSortFieldRequest::TrackNumber => {
                    LibraryTrackViewSortField::TrackNumber
                }
                LibraryTrackViewSortFieldRequest::Filename => LibraryTrackViewSortField::Filename,
                LibraryTrackViewSortFieldRequest::Duration => LibraryTrackViewSortField::Duration,
                LibraryTrackViewSortFieldRequest::Size => LibraryTrackViewSortField::Size,
                LibraryTrackViewSortFieldRequest::CreateTime => {
                    LibraryTrackViewSortField::CreateTime
                }
                LibraryTrackViewSortFieldRequest::UpdatedTime => {
                    LibraryTrackViewSortField::UpdatedTime
                }
            },
            order: match body.sort.order {
                LibraryTrackViewSortOrderRequest::Default => LibraryTrackViewSortOrder::Default,
                LibraryTrackViewSortOrderRequest::Asc => LibraryTrackViewSortOrder::Asc,
                LibraryTrackViewSortOrderRequest::Desc => LibraryTrackViewSortOrder::Desc,
            },
        },
        range: body.range.as_ref().map(|range| LibraryTrackViewRange {
            start: range.start,
            end: range.end,
        }),
        include_media_ids: body.include_media_ids,
    };

    match complete(data.library().view(query)).await {
        Ok(view) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success",
            "revision": view.revision,
            "library_total_count": view.library_total_count,
            "library_total_size_bytes": view.library_total_size_bytes,
            "total_count": view.total_count,
            "total_size_bytes": view.total_size_bytes,
            "folders": view.folders,
            "rows": view.rows,
            "media_ids": view.media_ids
        })),
        Err(e) => application_error_response(e),
    }
}

async fn get_library_track_groups(
    data: web::Data<AppServices>,
    body: web::Json<LibraryTrackGroupsRequest>,
) -> HttpResponse {
    let query = LibraryTrackGroupsQuery {
        kind: match body.kind {
            LibraryTrackGroupKindRequest::Artists => LibraryTrackGroupKind::Artists,
            LibraryTrackGroupKindRequest::Albums => LibraryTrackGroupKind::Albums,
        },
        queries: body.queries.clone(),
        folder_path: body.folder_path.clone(),
        sort: LibraryTrackViewSort {
            field: match body.sort.field {
                LibraryTrackViewSortFieldRequest::Default => LibraryTrackViewSortField::Default,
                LibraryTrackViewSortFieldRequest::Title => LibraryTrackViewSortField::Title,
                LibraryTrackViewSortFieldRequest::Artist => LibraryTrackViewSortField::Artist,
                LibraryTrackViewSortFieldRequest::Album => LibraryTrackViewSortField::Album,
                LibraryTrackViewSortFieldRequest::TrackNumber => {
                    LibraryTrackViewSortField::TrackNumber
                }
                LibraryTrackViewSortFieldRequest::Filename => LibraryTrackViewSortField::Filename,
                LibraryTrackViewSortFieldRequest::Duration => LibraryTrackViewSortField::Duration,
                LibraryTrackViewSortFieldRequest::Size => LibraryTrackViewSortField::Size,
                LibraryTrackViewSortFieldRequest::CreateTime => {
                    LibraryTrackViewSortField::CreateTime
                }
                LibraryTrackViewSortFieldRequest::UpdatedTime => {
                    LibraryTrackViewSortField::UpdatedTime
                }
            },
            order: match body.sort.order {
                LibraryTrackViewSortOrderRequest::Default => LibraryTrackViewSortOrder::Default,
                LibraryTrackViewSortOrderRequest::Asc => LibraryTrackViewSortOrder::Asc,
                LibraryTrackViewSortOrderRequest::Desc => LibraryTrackViewSortOrder::Desc,
            },
        },
        selected_group_key: body.selected_group_key.clone(),
    };

    match complete(data.library().groups(query)).await {
        Ok(view) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success",
            "revision": view.revision,
            "library_total_count": view.library_total_count,
            "library_total_size_bytes": view.library_total_size_bytes,
            "total_count": view.total_count,
            "total_size_bytes": view.total_size_bytes,
            "folders": view.folders,
            "groups": view.groups,
            "selected_group_key": view.selected_group_key,
            "rows": view.rows
        })),
        Err(e) => application_error_response(e),
    }
}

async fn get_library_track_detail(
    data: web::Data<AppServices>,
    path: web::Path<LibraryTrackPath>,
) -> HttpResponse {
    match complete(data.library().track(path.track_key)).await {
        Ok(detail) => HttpResponse::Ok().json(serde_json::json!({"status": "success", "track_key": detail.track_key, "item": detail.item})),
        Err(error) => application_error_response(error),
    }
}

async fn delete_media_items(
    data: web::Data<AppServices>,
    body: web::Json<MediaItemsDeleteRequest>,
) -> HttpResponse {
    match complete(data.library().delete_media(body.media_ids.clone())).await {
        Ok(cleanup) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success",
            "deleted_count": cleanup.removed_media_count,
            "removed_analysis_task_count": cleanup.removed_analysis_task_count,
            "removed_history_count": cleanup.removed_history_count,
            "removed_session_count": cleanup.removed_session_count,
            "removed_queue_entry_count": cleanup.removed_queue_entry_count,
            "cleared_queue_state_count": cleanup.cleared_queue_state_count,
            "removed_playlist_item_count": cleanup.removed_playlist_item_count,
            "cleared_playlist_cover_count": cleanup.cleared_playlist_cover_count,
            "removed_cover_art_count": cleanup.removed_cover_art_count,
            "removed_ncm_source_count": cleanup.removed_ncm_source_count
        })),
        Err(e) => application_error_response(e),
    }
}

async fn delete_media_item_file(
    data: web::Data<AppServices>,
    body: web::Json<MediaItemFileDeleteRequest>,
) -> HttpResponse {
    match complete(data.library().delete_file(body.media_id.clone())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "media_id":value.media_id, "source_path":value.source_path, "deleted_count":value.cleanup.removed_media_count})),
        Err(error) => application_error_response(error),
    }
}

async fn upsert_external_media_metadata(
    data: web::Data<AppServices>,
    body: web::Json<ExternalMediaMetadataRequest>,
) -> HttpResponse {
    match complete(data.library().record_external_metadata(ExternalMetadata {
        source_path: body.source_path.clone(),
        title: body.title.clone(),
        artist: body.artist.clone(),
        album: body.album.clone(),
        duration_secs: body.duration_secs,
        artwork_url: body.external_artwork_url.clone(),
    }))
    .await
    {
        Ok(media_id) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "media_id": media_id}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn get_library_roots(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().roots()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "roots": value}))
        }
        Err(error) => application_error_response(error),
    }
}

async fn delete_library_root(
    data: web::Data<AppServices>,
    path: web::Path<LibraryRootPath>,
) -> HttpResponse {
    match complete(data.library().delete_root(path.root_id)).await {
        Ok(deleted) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success",
            "root_path": deleted.root_path,
            "removed_media_count": deleted.cleanup.removed_media_count,
            "removed_analysis_task_count": deleted.cleanup.removed_analysis_task_count,
            "removed_history_count": deleted.cleanup.removed_history_count,
            "removed_session_count": deleted.cleanup.removed_session_count,
            "removed_queue_entry_count": deleted.cleanup.removed_queue_entry_count,
            "cleared_queue_state_count": deleted.cleanup.cleared_queue_state_count,
            "removed_playlist_item_count": deleted.cleanup.removed_playlist_item_count,
            "cleared_playlist_cover_count": deleted.cleanup.cleared_playlist_cover_count,
            "removed_cover_art_count": deleted.cleanup.removed_cover_art_count,
            "removed_ncm_source_count": deleted.cleanup.removed_ncm_source_count
        })),
        Err(error) => application_error_response(error),
    }
}

crate::server::http_contracts::define_http_routes! {
    GET "/domain/media_items" => get_media_items,
    GET "/domain/library/track_summaries" => get_library_track_summaries,
    POST "/domain/library/view" => get_library_track_view,
    POST "/domain/library/groups" => get_library_track_groups,
    GET "/domain/library/tracks/{track_key}" => get_library_track_detail,
    POST "/domain/media_items/delete" => delete_media_items,
    POST "/domain/media_items/delete_file" => delete_media_item_file,
    POST "/domain/media_items/metadata" => upsert_external_media_metadata,
    GET "/domain/library/roots" => get_library_roots,
    DELETE "/domain/library/roots/{root_id}" => delete_library_root,
    GET "/domain/library/likes" => get_local_likes,
    POST "/domain/library/likes" => set_local_like,
}

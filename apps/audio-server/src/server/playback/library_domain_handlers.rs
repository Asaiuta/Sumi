use crate::server::request_types::{application_error_response, complete};
use actix_web::{web, HttpResponse};
use lyne_app::app_database::{
    LibraryTrackGroupKind, LibraryTrackGroupsQuery, LibraryTrackViewQuery, LibraryTrackViewRange,
    LibraryTrackViewSort, LibraryTrackViewSortField, LibraryTrackViewSortOrder,
};
use lyne_app::application::{library::ExternalMetadata, AppServices};

use super::get_media_cover_art_by_id;
use super::types::{
    ExternalMediaMetadataRequest, LibraryQueueMediaIdsRequest, LibraryRootPath,
    LibraryTrackGroupsRequest, LibraryTrackPath, LibraryTrackViewRequest, LimitQuery,
    LocalPlaylistCreateRequest, LocalPlaylistItemsRequest, LocalPlaylistPath,
    LocalPlaylistUpdateRequest, MediaCoverArtQuery, MediaItemFileDeleteRequest,
    MediaItemsDeleteRequest, MediaPath, ScanTaskPath,
};
use super::types::{
    LibraryTrackGroupKindRequest, LibraryTrackViewSortFieldRequest,
    LibraryTrackViewSortOrderRequest,
};

pub(super) async fn get_recent_analysis_tasks(
    data: web::Data<AppServices>,
    query: web::Query<LimitQuery>,
) -> HttpResponse {
    use lyne_app::application::analysis::tasks::TaskKind;
    let kind = match query.task_type.as_deref() {
        None => None,
        Some("scan_loudness") => Some(TaskKind::ScanLoudness),
        Some("library_scan") => Some(TaskKind::LibraryScan),
        Some(_) => {
            return HttpResponse::Ok().json(serde_json::json!({"status": "success", "tasks": []}))
        }
    };
    match complete(data.analysis().tasks(kind, query.limit.unwrap_or(50))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "tasks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_playback_history(
    data: web::Data<AppServices>,
    query: web::Query<LimitQuery>,
) -> HttpResponse {
    match complete(data.library().history(query.limit.unwrap_or(50))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "history": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_playback_sessions(
    data: web::Data<AppServices>,
    query: web::Query<LimitQuery>,
) -> HttpResponse {
    match complete(data.library().sessions(query.limit.unwrap_or(50))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "sessions": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_listening_summary(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().listening_summary()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "summary": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_listening_activity(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().listening_activity()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "activity": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_top_listened_tracks(
    data: web::Data<AppServices>,
    query: web::Query<LimitQuery>,
) -> HttpResponse {
    match complete(data.library().top_tracks(query.limit.unwrap_or(6))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_recent_playback_tracks(
    data: web::Data<AppServices>,
    query: web::Query<LimitQuery>,
) -> HttpResponse {
    match complete(data.library().recent_tracks(query.limit.unwrap_or(1000))).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "tracks": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn clear_playback_history(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().clear_history()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "removed": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_media_items(
    data: web::Data<AppServices>,
    query: web::Query<LimitQuery>,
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

pub(super) async fn get_library_track_summaries(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().catalog()).await {
        Ok(catalog) => HttpResponse::Ok().json(serde_json::json!({
            "status": "success", "revision": catalog.stats.revision,
            "total_count": catalog.stats.total_count, "total_size_bytes": catalog.stats.total_size_bytes,
            "folders": catalog.folders, "tracks": catalog.tracks,
        })),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_library_track_view(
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

pub(super) async fn get_library_track_groups(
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

pub(super) async fn get_library_track_detail(
    data: web::Data<AppServices>,
    path: web::Path<LibraryTrackPath>,
) -> HttpResponse {
    match complete(data.library().track(path.track_key)).await {
        Ok(detail) => HttpResponse::Ok().json(serde_json::json!({"status": "success", "track_key": detail.track_key, "item": detail.item})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_library_track_cover_art(
    data: web::Data<AppServices>,
    path: web::Path<LibraryTrackPath>,
) -> HttpResponse {
    match complete(data.assets().track_cover(path.track_key)).await {
        Ok(cover) => super::cover_response(cover),
        Err(error) => application_error_response(error),
    }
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
    match complete(data.queue().enqueue_media(body.media_ids.clone())).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status":"success", "queue":value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn delete_media_items(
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

pub(super) async fn delete_media_item_file(
    data: web::Data<AppServices>,
    body: web::Json<MediaItemFileDeleteRequest>,
) -> HttpResponse {
    match complete(data.library().delete_file(body.media_id.clone())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "media_id":value.media_id, "source_path":value.source_path, "deleted_count":value.cleanup.removed_media_count})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn list_local_playlists(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().playlists()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlists": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn create_local_playlist(
    data: web::Data<AppServices>,
    body: web::Json<LocalPlaylistCreateRequest>,
) -> HttpResponse {
    match complete(
        data.library()
            .create_playlist(body.name.clone(), body.description.clone()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlist": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn update_local_playlist(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
    body: web::Json<LocalPlaylistUpdateRequest>,
) -> HttpResponse {
    match complete(data.library().update_playlist(
        path.playlist_id.clone(),
        body.name.clone(),
        body.description.clone(),
    ))
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlist": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn delete_local_playlist(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
) -> HttpResponse {
    match complete(data.library().delete_playlist(path.playlist_id.clone())).await {
        Ok(()) => HttpResponse::Ok().json(serde_json::json!({"status": "success"})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_local_playlist(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
) -> HttpResponse {
    match complete(data.library().playlist(path.playlist_id.clone())).await {
        Ok(detail) => HttpResponse::Ok().json(serde_json::json!({"status": "success", "playlist": detail.playlist, "items": detail.items})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn add_local_playlist_items(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
    body: web::Json<LocalPlaylistItemsRequest>,
) -> HttpResponse {
    match complete(
        data.library()
            .add_playlist_items(path.playlist_id.clone(), body.media_ids.clone()),
    )
    .await
    {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "added_count": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn remove_local_playlist_items(
    data: web::Data<AppServices>,
    path: web::Path<LocalPlaylistPath>,
    body: web::Json<LocalPlaylistItemsRequest>,
) -> HttpResponse {
    match complete(
        data.library()
            .remove_playlist_items(path.playlist_id.clone(), body.media_ids.clone()),
    )
    .await
    {
        Ok(value) => HttpResponse::Ok()
            .json(serde_json::json!({"status": "success", "removed_count": value})),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn upsert_external_media_metadata(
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

pub(super) async fn get_media_cover_art(
    data: web::Data<AppServices>,
    path: web::Path<MediaPath>,
) -> HttpResponse {
    get_media_cover_art_by_id(&data, &path.media_id).await
}

pub(super) async fn get_media_cover_art_by_query(
    data: web::Data<AppServices>,
    query: web::Query<MediaCoverArtQuery>,
) -> HttpResponse {
    get_media_cover_art_by_id(&data, &query.media_id).await
}

pub(super) async fn resolve_current_lyrics(
    data: web::Data<AppServices>,
    body: web::Json<lyne_app::application::assets::CurrentLyricsRequest>,
) -> HttpResponse {
    match complete(data.assets().current_lyrics(
        body.into_inner(),
        lyne_app::application::jobs::Cancellation::default(),
    ))
    .await
    {
        Ok(value) => HttpResponse::Ok().json(
            crate::server::lyrics::CurrentLyricsResponse::success(value.lyrics, value.source),
        ),
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn get_library_roots(data: web::Data<AppServices>) -> HttpResponse {
    match complete(data.library().roots()).await {
        Ok(value) => {
            HttpResponse::Ok().json(serde_json::json!({"status": "success", "roots": value}))
        }
        Err(error) => application_error_response(error),
    }
}

pub(super) async fn delete_library_root(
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

pub(super) async fn get_library_scan_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    match complete(data.analysis().task(
        path.task_id,
        lyne_app::application::analysis::tasks::TaskKind::LibraryScan,
    ))
    .await
    {
        Ok(value) => HttpResponse::Ok()
            .json(serde_json::json!({"status":"success", "task_id":path.task_id, "task":value})),
        Err(error) => super::analysis_error_response(error),
    }
}
pub(super) async fn cancel_library_scan_task(
    data: web::Data<AppServices>,
    path: web::Path<ScanTaskPath>,
) -> HttpResponse {
    use lyne_app::application::analysis::tasks::{CancelResult, TaskKind};
    match complete(data.analysis().cancel(path.task_id, TaskKind::LibraryScan)).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "task_id":path.task_id, "message":match value { CancelResult::Canceled => "Library scan task canceled", CancelResult::AlreadyFinished => "Task already finished" }})),
        Err(error) => super::analysis_error_response(error),
    }
}
pub(super) async fn scan_library_root(
    data: web::Data<AppServices>,
    body: web::Json<lyne_app::application::analysis::LibraryScanRequest>,
) -> HttpResponse {
    match complete(data.analysis().scan_library(body.into_inner())).await {
        Ok(value) => HttpResponse::Ok().json(serde_json::json!({"status":"success", "task_id":value.task_id, "root_id":value.root_id, "scanned_files":0, "indexed_files":0})),
        Err(error) => super::analysis_error_response(error),
    }
}

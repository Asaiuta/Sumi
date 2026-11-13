use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct ScanTaskPath {
    pub(super) task_id: u64,
}

#[derive(Deserialize)]
pub(super) struct LibraryRootPath {
    pub(super) root_id: i64,
}

#[derive(Deserialize)]
pub(super) struct LimitQuery {
    pub(super) limit: Option<usize>,
    pub(super) task_type: Option<String>,
    pub(super) all: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct QueueEnqueueRequest {
    pub(super) path: String,
    pub(super) source_key: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct QueueSourceInput {
    pub(super) path: String,
    pub(super) source_key: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct QueueEnqueueManyRequest {
    #[serde(default)]
    pub(super) paths: Vec<String>,
    #[serde(default)]
    pub(super) entries: Vec<QueueSourceInput>,
}

#[derive(Deserialize)]
pub(super) struct QueueReplaceRequest {
    #[serde(default)]
    pub(super) paths: Vec<String>,
    #[serde(default)]
    pub(super) entries: Vec<QueueSourceInput>,
}

#[derive(Deserialize)]
pub(super) struct ExternalMediaMetadataRequest {
    pub(super) source_path: String,
    pub(super) title: Option<String>,
    pub(super) artist: Option<String>,
    pub(super) album: Option<String>,
    pub(super) duration_secs: Option<f64>,
    pub(super) external_artwork_url: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct MediaItemsDeleteRequest {
    pub(super) media_ids: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct MediaItemFileDeleteRequest {
    pub(super) media_id: String,
}

#[derive(Deserialize)]
pub(super) struct LibraryTrackPath {
    pub(super) track_key: i64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub(super) enum LibraryTrackViewSortFieldRequest {
    #[default]
    Default,
    Title,
    Artist,
    Album,
    TrackNumber,
    Filename,
    Duration,
    Size,
    CreateTime,
    UpdatedTime,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub(super) enum LibraryTrackViewSortOrderRequest {
    #[default]
    Default,
    Asc,
    Desc,
}

#[derive(Default, Deserialize)]
pub(super) struct LibraryTrackViewSortRequest {
    #[serde(default)]
    pub(super) field: LibraryTrackViewSortFieldRequest,
    #[serde(default)]
    pub(super) order: LibraryTrackViewSortOrderRequest,
}

#[derive(Deserialize)]
pub(super) struct LibraryTrackViewRangeRequest {
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Deserialize)]
pub(super) struct LibraryTrackViewRequest {
    #[serde(default)]
    pub(super) queries: Vec<String>,
    #[serde(default, alias = "folderPath")]
    pub(super) folder_path: Option<String>,
    #[serde(default)]
    pub(super) sort: LibraryTrackViewSortRequest,
    pub(super) range: Option<LibraryTrackViewRangeRequest>,
    #[serde(default, alias = "includeMediaIds")]
    pub(super) include_media_ids: bool,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum LibraryTrackGroupKindRequest {
    Artists,
    Albums,
}

#[derive(Deserialize)]
pub(super) struct LibraryTrackGroupsRequest {
    pub(super) kind: LibraryTrackGroupKindRequest,
    #[serde(default)]
    pub(super) queries: Vec<String>,
    #[serde(default, alias = "folderPath")]
    pub(super) folder_path: Option<String>,
    #[serde(default)]
    pub(super) sort: LibraryTrackViewSortRequest,
    #[serde(default, alias = "selectedGroupKey")]
    pub(super) selected_group_key: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct LibraryQueueMediaIdsRequest {
    pub(super) media_ids: Vec<String>,
    #[serde(default)]
    pub(super) start_media_id: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct LocalPlaylistPath {
    pub(super) playlist_id: String,
}

#[derive(Deserialize)]
pub(super) struct LocalPlaylistCreateRequest {
    pub(super) name: String,
    pub(super) description: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct LocalPlaylistUpdateRequest {
    pub(super) name: Option<String>,
    pub(super) description: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct LocalPlaylistItemsRequest {
    pub(super) media_ids: Vec<String>,
}

use lyne_app::application::queue::library::PlaylistLoadMode;

#[derive(Deserialize)]
pub(super) struct PlaylistLoadRequest {
    pub(super) path: String,
    pub(super) mode: PlaylistLoadMode,
}

#[cfg(test)]
mod tests {
    use super::{QueueEnqueueRequest, QueueReplaceRequest};

    #[test]
    fn persistent_queue_requests_keep_legacy_paths_and_accept_typed_entries() {
        let legacy_single: QueueEnqueueRequest =
            serde_json::from_value(serde_json::json!({ "path": "D:/music/a.flac" })).unwrap();
        assert_eq!(legacy_single.path, "D:/music/a.flac");
        assert!(legacy_single.source_key.is_none());

        let legacy_replace: QueueReplaceRequest = serde_json::from_value(serde_json::json!({
            "paths": ["D:/music/a.flac", "https://example.com/b.flac"]
        }))
        .unwrap();
        assert_eq!(legacy_replace.paths.len(), 2);
        assert!(legacy_replace.entries.is_empty());

        let typed_replace: QueueReplaceRequest = serde_json::from_value(serde_json::json!({
            "entries": [
                { "path": "http://nas.test/dav/a.flac", "source_key": "nas" },
                { "path": "https://example.com/b.flac" }
            ]
        }))
        .unwrap();
        assert!(typed_replace.paths.is_empty());
        assert_eq!(typed_replace.entries.len(), 2);
        assert_eq!(typed_replace.entries[0].source_key.as_deref(), Some("nas"));
        assert!(typed_replace.entries[1].source_key.is_none());
    }
}

#[derive(Deserialize)]
pub(super) struct QueueEntryPath {
    pub(super) entry_id: i64,
}

#[derive(Deserialize)]
pub(super) struct PlayQueueRequest {
    pub(super) entry_id: Option<i64>,
    pub(super) source_path: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct PlaybackModeRequest {
    pub(super) mode: String,
}

#[derive(Deserialize)]
pub(super) struct ConfigureResamplingRequest {
    pub(super) quality: Option<String>,
    pub(super) use_cache: Option<bool>,
    pub(super) preemptive_resample: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct MediaPath {
    pub(super) media_id: String,
}

#[derive(Deserialize)]
pub(super) struct MediaCoverArtQuery {
    pub(super) media_id: String,
}

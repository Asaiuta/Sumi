use serde::Deserialize;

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
pub(super) struct LibraryQueueMediaIdsRequest {
    pub(super) media_ids: Vec<String>,
    #[serde(default)]
    pub(super) start_media_id: Option<String>,
}

use sumi_application::application::queue::library::PlaylistLoadMode;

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
    pub(super) preemptive_resample: Option<bool>,
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackSummaryRecord {
    pub track_key: i64,
    pub media_id: String,
    // Native clients need exact paths; keep the lightweight HTTP contract unchanged.
    #[serde(skip_serializing, default)]
    pub source_path: String,
    #[serde(skip_serializing, default)]
    pub modified_at: Option<f64>,
    #[serde(skip_serializing, default)]
    pub created_at: Option<f64>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    #[serde(skip_serializing, default)]
    pub disc_number: Option<u32>,
    pub file_name: String,
    pub codec: Option<String>,
    pub folder_key: String,
    #[serde(skip_serializing)]
    pub folder_path: String,
    pub folder_label: String,
    pub duration_secs: Option<f64>,
    pub sample_rate: Option<u32>,
    pub bitrate_bps: Option<f64>,
    pub bits_per_sample: Option<u32>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
    pub size_bytes: Option<u64>,
    pub added_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryFolderSummaryRecord {
    pub key: String,
    pub label: String,
    pub path: String,
    pub count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTrackViewSortField {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTrackViewSortOrder {
    Default,
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy)]
pub struct LibraryTrackViewSort {
    pub field: LibraryTrackViewSortField,
    pub order: LibraryTrackViewSortOrder,
}

#[derive(Debug, Clone, Copy)]
pub struct LibraryTrackViewRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct LibraryTrackViewQuery {
    pub queries: Vec<String>,
    pub folder_path: Option<String>,
    pub sort: LibraryTrackViewSort,
    pub range: Option<LibraryTrackViewRange>,
    pub include_media_ids: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackViewRecord {
    pub revision: String,
    pub library_total_count: u64,
    pub library_total_size_bytes: u64,
    pub total_count: u64,
    pub total_size_bytes: u64,
    pub folders: Vec<LibraryFolderSummaryRecord>,
    pub rows: Vec<LibraryTrackSummaryRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTrackGroupKind {
    Artists,
    Albums,
}

#[derive(Debug, Clone)]
pub struct LibraryTrackGroupsQuery {
    pub kind: LibraryTrackGroupKind,
    pub queries: Vec<String>,
    pub folder_path: Option<String>,
    pub sort: LibraryTrackViewSort,
    pub selected_group_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackGroupSummaryRecord {
    pub key: String,
    pub label: Option<String>,
    pub count: u64,
    pub artwork_track_key: Option<i64>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrackGroupsRecord {
    pub revision: String,
    pub library_total_count: u64,
    pub library_total_size_bytes: u64,
    pub total_count: u64,
    pub total_size_bytes: u64,
    pub folders: Vec<LibraryFolderSummaryRecord>,
    pub groups: Vec<LibraryTrackGroupSummaryRecord>,
    pub selected_group_key: Option<String>,
    pub rows: Vec<LibraryTrackSummaryRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibrarySummaryStatsRecord {
    pub total_count: u64,
    pub total_size_bytes: u64,
    pub revision: String,
}

#[derive(Clone)]
pub(crate) struct TrackFacts {
    pub track_key: i64,
    pub media_id: String,
    pub source_path: String,
    pub modified_at: Option<f64>,
    pub created_at: Option<f64>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub codec: Option<String>,
    pub duration_secs: Option<f64>,
    pub sample_rate: Option<u32>,
    pub bitrate_bps: Option<f64>,
    pub bits_per_sample: Option<u32>,
    pub has_cover_art: bool,
    pub external_artwork_url: Option<String>,
    pub size_bytes: Option<u64>,
    pub added_at_epoch_secs: u64,
    pub updated_at_epoch_secs: u64,
}
impl TrackFacts {
    pub(crate) fn into_summary(self) -> LibraryTrackSummaryRecord {
        let (folder_path, folder_label, file_name) =
            super::path::split_source_path_for_library(&self.source_path);
        LibraryTrackSummaryRecord {
            folder_key: super::path::stable_key_for_text(&folder_path),
            folder_path,
            folder_label,
            file_name,
            track_key: self.track_key,
            media_id: self.media_id,
            source_path: self.source_path,
            modified_at: self.modified_at,
            created_at: self.created_at,
            title: self.title,
            artist: self.artist,
            album: self.album,
            track_number: self.track_number,
            disc_number: self.disc_number,
            codec: self.codec,
            duration_secs: self.duration_secs,
            sample_rate: self.sample_rate,
            bitrate_bps: self.bitrate_bps,
            bits_per_sample: self.bits_per_sample,
            has_cover_art: self.has_cover_art,
            external_artwork_url: self.external_artwork_url,
            size_bytes: self.size_bytes,
            added_at_epoch_secs: self.added_at_epoch_secs,
            updated_at_epoch_secs: self.updated_at_epoch_secs,
        }
    }
}

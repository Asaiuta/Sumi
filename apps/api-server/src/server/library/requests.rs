use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct LibraryItemsQuery {
    pub(super) limit: Option<usize>,
    pub(super) all: Option<bool>,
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
pub(super) struct LibraryRootPath {
    pub(super) root_id: i64,
}

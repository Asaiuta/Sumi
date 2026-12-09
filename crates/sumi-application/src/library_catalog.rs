//! Library catalog facts and view rules, independent of storage and application lifetime.
pub(crate) mod path;
pub use crate::source_policy::looks_like_http_url;
mod query;
pub(crate) mod summary;
mod types;

pub use query::{LibraryTrackSearchFields, split_artist_names, track_search_fields};
pub(crate) use query::{project_groups, project_view};
pub(crate) use types::TrackFacts;
pub use types::{
    LibraryFolderSummaryRecord, LibrarySummaryStatsRecord, LibraryTrackGroupKind,
    LibraryTrackGroupSummaryRecord, LibraryTrackGroupsQuery, LibraryTrackGroupsRecord,
    LibraryTrackSummaryRecord, LibraryTrackViewQuery, LibraryTrackViewRange,
    LibraryTrackViewRecord, LibraryTrackViewSort, LibraryTrackViewSortField,
    LibraryTrackViewSortOrder,
};

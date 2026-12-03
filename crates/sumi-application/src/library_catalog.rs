//! Library catalog facts and view rules, independent of storage and application lifetime.
pub(crate) mod path;
mod query;
pub(crate) mod summary;
mod types;

pub(crate) use query::{project_groups, project_view};
pub use query::{split_artist_names, track_search_fields, LibraryTrackSearchFields};
pub(crate) use types::TrackFacts;
pub use types::{
    LibraryFolderSummaryRecord, LibrarySummaryStatsRecord, LibraryTrackGroupKind,
    LibraryTrackGroupSummaryRecord, LibraryTrackGroupsQuery, LibraryTrackGroupsRecord,
    LibraryTrackSummaryRecord, LibraryTrackViewQuery, LibraryTrackViewRange,
    LibraryTrackViewRecord, LibraryTrackViewSort, LibraryTrackViewSortField,
    LibraryTrackViewSortOrder,
};

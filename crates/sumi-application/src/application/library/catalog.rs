//! Select coherent storage reads, then apply the catalog domain's view rules after the lock is released.
use super::LibraryCatalogRecord;
use crate::app_database::{AppDatabase, DbResult};
use crate::library_catalog::{
    self,
    summary::{folders_for_tracks, stats_for_tracks},
    *,
};

pub(crate) fn catalog_if_changed(
    database: &AppDatabase,
    known: Option<&str>,
) -> DbResult<Option<LibraryCatalogRecord>> {
    let Some(snapshot) = database.library_catalog_snapshot_if_changed(known)? else {
        return Ok(None);
    };
    let tracks = project_tracks(snapshot.tracks);
    let stats = stats_for_tracks(&tracks, snapshot.revision);
    let folders = folders_for_tracks(&tracks);
    Ok(Some(LibraryCatalogRecord {
        stats,
        tracks,
        folders,
        roots: snapshot.roots,
    }))
}

fn project_tracks(tracks: Vec<TrackFacts>) -> Vec<LibraryTrackSummaryRecord> {
    tracks.into_iter().map(TrackFacts::into_summary).collect()
}

#[cfg(test)]
pub(crate) fn tracks(database: &AppDatabase) -> DbResult<Vec<LibraryTrackSummaryRecord>> {
    database
        .library_tracks_snapshot()
        .map(|(_, tracks)| project_tracks(tracks))
}

pub(crate) fn view(
    database: &AppDatabase,
    query: LibraryTrackViewQuery,
) -> DbResult<LibraryTrackViewRecord> {
    if let Some(range) = query.plain_page() {
        let page = database.library_ordered_page(range.start, range.end)?;
        let stats = &page.summary.stats;
        return Ok(LibraryTrackViewRecord {
            revision: stats.revision.clone(),
            library_total_count: stats.total_count,
            library_total_size_bytes: stats.total_size_bytes,
            total_count: stats.total_count,
            total_size_bytes: stats.total_size_bytes,
            folders: page.summary.folders.clone(),
            rows: project_tracks(page.tracks),
            media_ids: None,
        });
    }
    let (revision, tracks) = database.library_tracks_snapshot()?;
    let tracks = project_tracks(tracks);
    let stats = stats_for_tracks(&tracks, revision);
    Ok(library_catalog::project_view(stats, tracks, query))
}

pub(crate) fn groups(
    database: &AppDatabase,
    query: LibraryTrackGroupsQuery,
) -> DbResult<LibraryTrackGroupsRecord> {
    let (revision, tracks) = database.library_tracks_snapshot()?;
    let tracks = project_tracks(tracks);
    let stats = stats_for_tracks(&tracks, revision);
    Ok(library_catalog::project_groups(stats, tracks, query))
}

//! Select coherent storage reads, then apply the catalog domain's view rules after the lock is released.
use super::LibraryCatalogRecord;
use crate::app_database::{AppDatabase, DbResult};
use crate::library_catalog::{self, *};
use std::sync::Arc;

pub(crate) fn catalog_if_changed(
    database: &AppDatabase,
    known: Option<&str>,
) -> DbResult<Option<LibraryCatalogRecord>> {
    let snapshot = database.library_catalog_projection()?;
    if known == Some(snapshot.stats.revision.as_str()) {
        return Ok(None);
    }
    Ok(Some(LibraryCatalogRecord {
        stats: snapshot.stats.clone(),
        tracks: Arc::clone(&snapshot.tracks),
        folders: Arc::clone(&snapshot.folders),
        roots: Arc::clone(&snapshot.roots),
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
    let catalog = database.library_catalog_projection()?;
    Ok(library_catalog::project_view(
        catalog.stats.clone(),
        &catalog.tracks,
        query,
    ))
}

pub(crate) fn groups(
    database: &AppDatabase,
    query: LibraryTrackGroupsQuery,
) -> DbResult<LibraryTrackGroupsRecord> {
    let catalog = database.library_catalog_projection()?;
    Ok(library_catalog::project_groups(
        catalog.stats.clone(),
        &catalog.tracks,
        query,
    ))
}

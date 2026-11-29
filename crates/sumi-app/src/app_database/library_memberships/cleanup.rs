use rusqlite::Connection;
use std::collections::HashSet;

use super::{media_id_for_path, now_epoch_secs_i64, LibraryCleanupReport};

mod stages;
use stages::{
    remove_cleanup_library_dependents, remove_cleanup_playback_dependents,
    stage_cleanup_dependencies,
};
#[derive(Debug, Clone)]
pub(in crate::app_database) struct LibraryCleanupTarget {
    pub(in crate::app_database) media_id: String,
    pub(in crate::app_database) source_path: String,
}
pub(in crate::app_database) fn cleanup_media_targets_tx(
    conn: &Connection,
    targets: &[LibraryCleanupTarget],
) -> Result<LibraryCleanupReport, String> {
    let mut unique_targets = Vec::with_capacity(targets.len());
    let mut seen_targets = HashSet::new();
    for target in targets {
        if seen_targets.insert(target.media_id.clone()) {
            unique_targets.push(target.clone());
        }
    }
    if unique_targets.is_empty() {
        return Ok(LibraryCleanupReport::default());
    }

    let mut report = LibraryCleanupReport {
        removed_runtime_paths: unique_targets
            .iter()
            .map(|target| target.source_path.clone())
            .collect(),
        ..LibraryCleanupReport::default()
    };

    conn.execute_batch(
        r#"
        CREATE TEMP TABLE library_cleanup_identities (
            identity TEXT COLLATE MEDIA_PATH NOT NULL PRIMARY KEY
        ) WITHOUT ROWID;
        CREATE TEMP TABLE library_cleanup_media_ids (
            media_id TEXT NOT NULL PRIMARY KEY
        ) WITHOUT ROWID;
        CREATE TEMP TABLE library_cleanup_session_ids (
            session_id INTEGER NOT NULL PRIMARY KEY
        ) WITHOUT ROWID;
        CREATE TEMP TABLE library_cleanup_removed_queue_entries (
            queue_id TEXT NOT NULL,
            entry_id INTEGER NOT NULL,
            PRIMARY KEY (queue_id, entry_id)
        ) WITHOUT ROWID;
        CREATE TEMP TABLE library_cleanup_queue_state_keys (
            queue_key TEXT NOT NULL PRIMARY KEY
        ) WITHOUT ROWID;
        CREATE TEMP TABLE library_cleanup_playlist_ids (
            playlist_id TEXT NOT NULL PRIMARY KEY
        ) WITHOUT ROWID;
        "#,
    )
    .map_err(|error| format!("Failed to create library cleanup staging tables: {error}"))?;

    let removed_session_ids = stage_cleanup_dependencies(conn, &unique_targets)?;
    remove_cleanup_playback_dependents(conn, &mut report, removed_session_ids)?;
    remove_cleanup_library_dependents(conn, &mut report)?;

    conn.execute_batch(
        r#"
        DROP TABLE temp.library_cleanup_playlist_ids;
        DROP TABLE temp.library_cleanup_queue_state_keys;
        DROP TABLE temp.library_cleanup_removed_queue_entries;
        DROP TABLE temp.library_cleanup_session_ids;
        DROP TABLE temp.library_cleanup_media_ids;
        DROP TABLE temp.library_cleanup_identities;
        "#,
    )
    .map_err(|error| format!("Failed to remove library cleanup staging tables: {error}"))?;

    Ok(report)
}
fn cleanup_execute(conn: &Connection, sql: &str, context: &str) -> Result<u64, String> {
    conn.execute(sql, [])
        .map(|changed| changed as u64)
        .map_err(|error| format!("{context}: {error}"))
}

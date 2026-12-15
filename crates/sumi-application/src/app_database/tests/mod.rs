use super::*;
use crate::TrackId;
use crate::decoder::TrackMetadata;
use crate::webdav::WebDavConfig;
use crate::{application::library::catalog, library_catalog::*};
use rusqlite::params;
use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

pub(super) fn inferred_queue_path(path: impl Into<String>) -> QueueEntryInput {
    QueueEntryInput::path(path, QueueSourceSelection::WebDavInfer)
}

pub(super) fn add_library_membership(db: &AppDatabase, root_id: i64, media_id: &str) {
    let conn = db.conn.lock().unwrap();
    conn.execute(
        r#"
        INSERT INTO library_root_memberships (root_id, media_id, created_at, updated_at)
        VALUES (?1, ?2, 1, 1)
        "#,
        params![root_id, media_id],
    )
    .unwrap();
}

pub(super) fn table_row_count(db: &AppDatabase, table: &str) -> i64 {
    let conn = db.conn.lock().unwrap();
    conn.query_row(&format!("SELECT COUNT(*) FROM {}", table), [], |row| {
        row.get(0)
    })
    .unwrap()
}

// Database tests grouped by the persistence area they exercise.
mod account_activity;
mod analysis_and_runtime_config;
mod database_lifecycle;
mod library_media;
mod library_roots;
mod local_playlists;
mod media_items;
mod media_servers;
mod queue;

mod concurrency;

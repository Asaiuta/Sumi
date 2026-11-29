//! Application domain database.
//!
//! SQLite-backed persistence for higher-level domain state that should survive
//! process restarts: WebDAV sources, media metadata, playback sessions/history,
//! active device/DSP snapshots, queue snapshot, and analysis task records.

use rusqlite::{types::ValueRef, Connection};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

mod analysis_tasks;
mod control_query;
pub use control_query::ControlTrack;
mod cue_sheets;
pub use cue_sheets::CuePlaybackSource;
mod daily_archive;
mod downloads;
mod library_media;
mod library_memberships;
mod listening;
mod listening_activity;
mod local_playlists;
pub use local_playlists::LocalPlaylistMutationError;
mod local_track_likes;
mod maintenance;
mod media_items;
mod ncm_accounts;
mod online_queue;
mod online_track_sources;
mod playback_activity;
mod queue_entries;
mod runtime_state;
mod schema;
mod tag_edit;
mod webdav_sources;

mod types;

pub use types::*;

pub(crate) use library_memberships::LIBRARY_ROOT_SCAN_IN_PROGRESS_ERROR;

pub struct AppDatabase {
    conn: Mutex<Connection>,
    db_path: PathBuf,
}

pub(super) fn media_item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaItemRecord> {
    media_item_from_row_with_offset(row, 0)
}

pub(super) fn media_item_from_row_with_offset(
    row: &rusqlite::Row<'_>,
    offset: usize,
) -> rusqlite::Result<MediaItemRecord> {
    let stored_size: Option<i64> = row.get(offset + 18)?;
    let bitrate_bps = match row.get_ref(offset + 13)? {
        ValueRef::Null => None,
        _ => Some(row.get(offset + 13)?),
    };
    Ok(MediaItemRecord {
        media_id: row.get(offset)?,
        source_path: row.get(offset + 1)?,
        source_kind: row.get(offset + 2)?,
        title: row.get(offset + 3)?,
        artist: row.get(offset + 4)?,
        album: row.get(offset + 5)?,
        track_number: row.get::<_, Option<i64>>(offset + 6)?.map(|v| v as u32),
        disc_number: row.get::<_, Option<i64>>(offset + 7)?.map(|v| v as u32),
        genre: row.get(offset + 8)?,
        year: row.get::<_, Option<i64>>(offset + 9)?.map(|v| v as u32),
        duration_secs: row.get(offset + 10)?,
        sample_rate: row.get::<_, Option<i64>>(offset + 11)?.map(|v| v as u32),
        channels: row.get::<_, Option<i64>>(offset + 12)?.map(|v| v as u32),
        bitrate_bps,
        bits_per_sample: row.get::<_, Option<i64>>(offset + 14)?.map(|v| v as u32),
        has_cover_art: row.get::<_, i64>(offset + 16)? != 0,
        external_artwork_url: row.get(offset + 17)?,
        size_bytes: stored_size.map(|v| v as u64),
        updated_at_epoch_secs: row.get::<_, i64>(offset + 15)? as u64,
    })
}

impl AppDatabase {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, String> {
        let db_path = path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create app database directory: {}", e))?;
        }

        let conn = Connection::open(&db_path)
            .map_err(|e| format!("Failed to open app database: {}", e))?;
        let conn = prepare_connection(conn, true)?;
        schema::initialize(&conn)?;

        let db = Self {
            conn: Mutex::new(conn),
            db_path,
        };
        db.gc_on_startup()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("Failed to create in-memory app database: {}", e))?;
        let conn = prepare_connection(conn, false)?;
        schema::initialize(&conn)?;
        let db = Self {
            conn: Mutex::new(conn),
            db_path: PathBuf::from(":memory:"),
        };
        Ok(db)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }
}

pub(crate) fn media_id_for_path(path: &str) -> String {
    normalize_media_path_for_id(path)
        .replace('\\', "/")
        .to_lowercase()
}

pub(crate) fn normalize_media_path_for_id(path: &str) -> &str {
    path.strip_prefix(r"\\?\UNC\")
        .map(strip_leading_separator)
        .or_else(|| path.strip_prefix("//?/UNC/").map(strip_leading_separator))
        .or_else(|| path.strip_prefix(r"\\?\"))
        .or_else(|| path.strip_prefix("//?/"))
        .or_else(|| path.strip_prefix(r"\\").map(strip_leading_separator))
        .or_else(|| path.strip_prefix("//").map(strip_leading_separator))
        .unwrap_or(path)
}

#[cfg(test)]
mod query_plan_tests {
    use super::*;

    #[test]
    fn library_summary_scans_visible_catalog_once() {
        let db = AppDatabase::in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let explain_sql = format!(
            "EXPLAIN QUERY PLAN {}",
            library_media::library_summary_stats_sql()
        );
        let mut statement = conn.prepare(&explain_sql).unwrap();
        let plan = statement
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            plan.iter()
                .filter(|detail| detail.starts_with("SCAN media_items"))
                .count(),
            1,
            "unexpected bundled SQLite query plan: {plan:#?}"
        );
    }
}

fn strip_leading_separator(value: &str) -> &str {
    value
        .strip_prefix('\\')
        .or_else(|| value.strip_prefix('/'))
        .unwrap_or(value)
}

fn prepare_connection(conn: Connection, enable_wal: bool) -> Result<Connection, String> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|e| format!("Failed to enable app database foreign keys: {}", e))?;
    if enable_wal {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("Failed to enable app database WAL mode: {}", e))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| {
                format!(
                    "Failed to set app database WAL synchronous mode to NORMAL: {}",
                    e
                )
            })?;
    }
    Ok(conn)
}

fn now_epoch_secs_i64() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or(0)
}

fn now_epoch_millis_i64() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0)
}

fn bool_to_sqlite(value: bool) -> i64 {
    if value {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests;

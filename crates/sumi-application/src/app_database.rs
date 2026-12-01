//! Application domain database.
//!
//! SQLite-backed persistence for higher-level domain state that should survive
//! process restarts: WebDAV sources, media metadata, playback sessions/history,
//! active device/DSP snapshots, queue snapshot, and analysis task records.

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

mod analysis_tasks;
mod control_query;
pub use control_query::ControlTrack;
mod cue_sheets;
pub use cue_sheets::CuePlaybackSource;
mod daily_archive;
mod downloads;
mod library_media;
mod library_memberships;
mod library_roots;
pub(crate) use library_memberships::LocalMetadataProbeFailure;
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
    library_summary_cache: Mutex<Option<Arc<library_media::LibraryPageSummaryCache>>>,
    db_path: PathBuf,
}

pub(super) const MEDIA_ITEM_COLUMNS: &str = r#"
    media_items.media_id AS media_id,
    media_items.source_path AS source_path,
    media_items.source_kind AS source_kind,
    media_items.title AS title,
    media_items.artist AS artist,
    media_items.album AS album,
    media_items.track_number AS track_number,
    media_items.disc_number AS disc_number,
    media_items.genre AS genre,
    media_items.year AS year,
    media_items.duration_secs AS duration_secs,
    media_items.sample_rate AS sample_rate,
    media_items.channels AS channels,
    media_items.bitrate_bps AS bitrate_bps,
    media_items.bits_per_sample AS bits_per_sample,
    media_items.updated_at AS updated_at,
    EXISTS (
        SELECT 1
        FROM cover_art_cache
        WHERE cover_art_cache.media_id = media_items.media_id
        LIMIT 1
    ) AS has_cover_art,
    media_items.external_artwork_url AS external_artwork_url,
    media_items.size_bytes AS size_bytes
"#;

pub(super) fn media_item_select_sql(extra_columns: &str, from_clause: &str) -> String {
    format!("SELECT {extra_columns}{MEDIA_ITEM_COLUMNS} FROM {from_clause}")
}

pub(super) fn media_item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaItemRecord> {
    let track_number = row.get::<_, Option<i64>>("track_number")?;
    let disc_number = row.get::<_, Option<i64>>("disc_number")?;
    let year = row.get::<_, Option<i64>>("year")?;
    let sample_rate = row.get::<_, Option<i64>>("sample_rate")?;
    let channels = row.get::<_, Option<i64>>("channels")?;
    let bits_per_sample = row.get::<_, Option<i64>>("bits_per_sample")?;
    let stored_size: Option<i64> = row.get("size_bytes")?;
    Ok(MediaItemRecord {
        media_id: row.get("media_id")?,
        source_path: row.get("source_path")?,
        source_kind: row.get("source_kind")?,
        title: row.get("title")?,
        artist: row.get("artist")?,
        album: row.get("album")?,
        track_number: track_number.map(|value| value as u32),
        disc_number: disc_number.map(|value| value as u32),
        genre: row.get("genre")?,
        year: year.map(|value| value as u32),
        duration_secs: row.get("duration_secs")?,
        sample_rate: sample_rate.map(|value| value as u32),
        channels: channels.map(|value| value as u32),
        bitrate_bps: row.get("bitrate_bps")?,
        bits_per_sample: bits_per_sample.map(|value| value as u32),
        has_cover_art: row.get::<_, i64>("has_cover_art")? != 0,
        external_artwork_url: row.get("external_artwork_url")?,
        size_bytes: stored_size.map(|value| value as u64),
        updated_at_epoch_secs: row.get::<_, i64>("updated_at")? as u64,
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
            library_summary_cache: Mutex::new(None),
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
            library_summary_cache: Mutex::new(None),
            db_path: PathBuf::from(":memory:"),
        };
        Ok(db)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }
}

pub(crate) fn media_id_for_path(path: &str) -> String {
    crate::library_catalog::path::normalize_media_path_for_id(path)
        .replace('\\', "/")
        .to_lowercase()
}

#[cfg(test)]
mod query_plan_tests {
    use super::*;

    #[test]
    fn library_catalog_query_plans_keep_summary_scan_and_ordered_page() {
        let db = AppDatabase::in_memory().unwrap();
        let conn = db.conn.lock().unwrap();
        let summary_plan_sql = format!(
            "EXPLAIN QUERY PLAN {}",
            library_media::library_summary_stats_sql()
        );
        let mut statement = conn.prepare(&summary_plan_sql).unwrap();
        let summary_plan = statement
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            summary_plan
                .iter()
                .filter(|detail| detail.starts_with("SCAN media_items"))
                .count(),
            1,
            "unexpected bundled SQLite summary plan: {summary_plan:#?}"
        );

        let track_plan_sql = format!(
            "EXPLAIN QUERY PLAN {}",
            library_media::library_track_rows_sql()
        );
        let mut statement = conn.prepare(&track_plan_sql).unwrap();
        let track_plan = statement
            .query_map([10_i64, 0_i64], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            track_plan
                .iter()
                .filter(|detail| detail.starts_with("SCAN media_items"))
                .count(),
            1,
            "unexpected bundled SQLite ordered page plan: {track_plan:#?}"
        );

        let cache_miss_plan_sql = format!(
            "EXPLAIN QUERY PLAN {}",
            library_media::library_page_summary_rows_sql()
        );
        let mut statement = conn.prepare(&cache_miss_plan_sql).unwrap();
        let cache_miss_plan = statement
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            cache_miss_plan
                .iter()
                .filter(|detail| detail.starts_with("SCAN media_items"))
                .count(),
            1,
            "unexpected bundled SQLite cache-miss scan plan: {cache_miss_plan:#?}"
        );
        for plan in [&summary_plan, &track_plan, &cache_miss_plan] {
            assert!(
                plan.iter().any(|detail| detail.contains("idx_cue_tracks_physical_media_id")),
                "CUE visibility must probe by physical ID before checking root membership: {plan:#?}"
            );
            assert!(
                !plan
                    .iter()
                    .any(|detail| detail.starts_with("SEARCH cue_membership")
                        && !detail.contains("media_id=?")),
                "CUE visibility must not enumerate the root's memberships: {plan:#?}"
            );
        }
    }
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

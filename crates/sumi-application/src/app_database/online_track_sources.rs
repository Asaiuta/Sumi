use rusqlite::{params, OptionalExtension};

use super::{media_id_for_path, now_epoch_secs_i64, AppDatabase, OnlineTrackSourceRecord};
use crate::TrackId;

pub(super) fn online_track_source_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<OnlineTrackSourceRecord> {
    Ok(OnlineTrackSourceRecord {
        media_id: row.get(0)?,
        source_path: row.get(1)?,
        track_id: row.get(2)?,
        source_page_url: row.get(3)?,
        resolved_at_epoch_secs: row.get::<_, i64>(4)? as u64,
        scrobbled_at_epoch_secs: row.get::<_, Option<i64>>(5)?.map(|v| v as u64),
        scrobble_secs: row.get::<_, Option<i64>>(6)?.map(|v| v as u64),
    })
}

fn read_online_track_source_from_conn(
    conn: &rusqlite::Connection,
    media_id: &str,
) -> rusqlite::Result<Option<OnlineTrackSourceRecord>> {
    conn.query_row(
        r#"
        SELECT media_id, source_path, provider || ':' || track_id, source_page_url,
               resolved_at, scrobbled_at, scrobble_secs
        FROM online_track_sources
        WHERE media_id = ?1
        "#,
        params![media_id],
        online_track_source_from_row,
    )
    .optional()
}

impl AppDatabase {
    pub fn record_online_track_source(
        &self,
        source_path: &str,
        track_id: TrackId,
        source_page_url: Option<&str>,
    ) -> Result<OnlineTrackSourceRecord, String> {
        let media_id = self
            .record_media_stub(source_path)
            .map_err(|error| error.to_string())?;
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let now = now_epoch_secs_i64();
        conn.execute(
            r#"
            INSERT INTO online_track_sources (
                media_id, source_path, provider, track_id, source_page_url, resolved_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(media_id) DO UPDATE SET
                source_path = excluded.source_path,
                provider = excluded.provider,
                track_id = excluded.track_id,
                source_page_url = excluded.source_page_url,
                resolved_at = excluded.resolved_at
            "#,
            params![
                media_id,
                source_path,
                track_id.provider(),
                track_id.local(),
                source_page_url,
                now
            ],
        )
        .map_err(|e| format!("Failed to record online track source: {}", e))?;
        read_online_track_source_from_conn(&conn, &media_id)
            .and_then(|record| record.ok_or(rusqlite::Error::QueryReturnedNoRows))
            .map_err(|e| format!("Failed to read online track source '{}': {}", media_id, e))
    }

    pub fn online_track_source_for_path(
        &self,
        source_path: &str,
    ) -> Result<Option<OnlineTrackSourceRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        read_online_track_source_from_conn(&conn, &media_id_for_path(source_path))
            .map_err(|e| format!("Failed to read online track source: {}", e))
    }

    pub fn mark_online_track_scrobbled(
        &self,
        source_path: &str,
        scrobble_secs: u64,
    ) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let media_id = media_id_for_path(source_path);
        conn.execute(
            r#"
            UPDATE online_track_sources
            SET scrobbled_at = ?2,
                scrobble_secs = ?3
            WHERE media_id = ?1
            "#,
            params![media_id, now_epoch_secs_i64(), scrobble_secs as i64],
        )
        .map_err(|e| format!("Failed to mark online track scrobbled: {}", e))?;
        Ok(())
    }
}

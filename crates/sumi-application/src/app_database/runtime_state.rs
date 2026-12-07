use rusqlite::{OptionalExtension, params};

use super::{
    AppDatabase, DbError, DbResult, QueueSnapshotRecord, bool_to_sqlite, now_epoch_secs_i64,
};

fn queue_snapshot_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueueSnapshotRecord> {
    Ok(QueueSnapshotRecord {
        current_entry_id: row.get(0)?,
        current_track_path: row.get(1)?,
        pending_track_path: row.get(2)?,
        shuffle_enabled: row.get::<_, i64>(3)? != 0,
        needs_preload: row.get::<_, i64>(4)? != 0,
        pending_ready: row.get::<_, i64>(5)? != 0,
        updated_at_epoch_secs: row.get::<_, i64>(6)? as u64,
    })
}

impl AppDatabase {
    pub fn upsert_queue_snapshot(
        &self,
        current_entry_id: Option<i64>,
        current_track_path: Option<&str>,
        pending_track_path: Option<&str>,
        needs_preload: bool,
        pending_ready: bool,
    ) -> DbResult<()> {
        let conn = self.connection("persisting queue snapshot")?;
        let now = now_epoch_secs_i64();
        conn.execute(
            r#"
            INSERT INTO playback_queue_state
                (queue_key, current_entry_id, current_track_path, pending_track_path, needs_preload, pending_ready, updated_at)
            VALUES ('active', ?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(queue_key) DO UPDATE SET
                current_entry_id = excluded.current_entry_id,
                current_track_path = excluded.current_track_path,
                pending_track_path = excluded.pending_track_path,
                needs_preload = excluded.needs_preload,
                pending_ready = excluded.pending_ready,
                updated_at = excluded.updated_at
            "#,
            params![
                current_entry_id,
                current_track_path,
                pending_track_path,
                bool_to_sqlite(needs_preload),
                bool_to_sqlite(pending_ready),
                now,
            ],
        )
        .map_err(|source| DbError::sqlite("persist queue snapshot", source))?;
        Ok(())
    }

    pub fn get_queue_snapshot(&self) -> DbResult<Option<QueueSnapshotRecord>> {
        let conn = self.read_snapshot("reading queue snapshot")?;
        conn.query_row(
            r#"
            SELECT current_entry_id, current_track_path, pending_track_path, shuffle_enabled,
                   needs_preload, pending_ready, updated_at
            FROM playback_queue_state
            WHERE queue_key = 'active'
            "#,
            [],
            queue_snapshot_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read queue snapshot", source))
    }
}

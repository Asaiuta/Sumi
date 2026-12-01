use rusqlite::{params, OptionalExtension};
use serde_json::Value as JsonValue;

use super::{
    bool_to_sqlite, now_epoch_secs_i64, AppDatabase, DbError, DbResult, DeviceConfigRecord,
    DspConfigRecord, QueueSnapshotRecord,
};

fn device_config_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DeviceConfigRecord> {
    Ok(DeviceConfigRecord {
        profile_key: row.get(0)?,
        device_id: row.get::<_, Option<i64>>(1)?.map(|v| v as usize),
        exclusive_mode: row.get::<_, i64>(2)? != 0,
        updated_at_epoch_secs: row.get::<_, i64>(3)? as u64,
        last_seen_at_epoch_secs: row.get::<_, i64>(4)? as u64,
    })
}

fn dsp_config_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DspConfigRecord> {
    let payload_json: String = row.get(1)?;
    Ok(DspConfigRecord {
        config_key: row.get(0)?,
        payload: serde_json::from_str(&payload_json).unwrap_or(JsonValue::Null),
        updated_at_epoch_secs: row.get::<_, i64>(2)? as u64,
    })
}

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
    pub fn get_device_config(&self, profile_key: &str) -> DbResult<Option<DeviceConfigRecord>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading device config",
        })?;
        conn.query_row(
            r#"
            SELECT profile_key, device_id, exclusive_mode, updated_at, last_seen_at
            FROM device_configs
            WHERE profile_key = ?1
            "#,
            params![profile_key],
            device_config_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read device config", source))
    }

    pub fn list_dsp_configs(&self) -> DbResult<Vec<DspConfigRecord>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "listing DSP configs",
        })?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT config_key, payload_json, updated_at
                FROM dsp_configs
                ORDER BY config_key ASC
                "#,
            )
            .map_err(|source| DbError::sqlite("prepare DSP configs query", source))?;

        let rows = stmt
            .query_map([], dsp_config_from_row)
            .map_err(|source| DbError::sqlite("query DSP configs", source))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode DSP configs", source))
    }

    pub fn upsert_queue_snapshot(
        &self,
        current_entry_id: Option<i64>,
        current_track_path: Option<&str>,
        pending_track_path: Option<&str>,
        needs_preload: bool,
        pending_ready: bool,
    ) -> DbResult<()> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "persisting queue snapshot",
        })?;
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
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading queue snapshot",
        })?;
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

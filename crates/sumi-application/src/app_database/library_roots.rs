use rusqlite::{OptionalExtension, params};

use super::{
    AppDatabase, DbError, DbResult, LibraryRootRecord, LibraryRootScanStatus,
    LibraryRootSourceKind, now_epoch_secs_i64,
};

fn library_root_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LibraryRootRecord> {
    Ok(LibraryRootRecord {
        root_id: row.get(0)?,
        source_key: row.get(1)?,
        source_path: row.get(2)?,
        source_kind: row.get(3)?,
        cue_encoding: row.get(10)?,
        display_name: row.get(4)?,
        scan_status: row.get(5)?,
        track_count: row.get::<_, i64>(6)? as u64,
        last_scan_started_at_epoch_secs: row.get::<_, Option<i64>>(7)?.map(|v| v as u64),
        last_scan_finished_at_epoch_secs: row.get::<_, Option<i64>>(8)?.map(|v| v as u64),
        updated_at_epoch_secs: row.get::<_, i64>(9)? as u64,
    })
}

impl AppDatabase {
    /// Indexed lookup used by scan admission; does not materialize every root.
    pub(crate) fn library_root(&self, id: i64) -> DbResult<Option<LibraryRootRecord>> {
        let conn = self.read_snapshot("reading a library root")?;
        conn.query_row(
            "SELECT root_id, source_key, source_path, source_kind, display_name, scan_status,
                    track_count, last_scan_started_at, last_scan_finished_at, updated_at, cue_encoding
             FROM library_roots WHERE root_id = ?1",
            [id],
            library_root_from_row,
        )
        .optional()
        .map_err(|error| DbError::sqlite("read library root", error))
    }

    pub(crate) fn library_root_by_identity(
        &self,
        kind: LibraryRootSourceKind,
        source_key: Option<&str>,
        path: &str,
    ) -> DbResult<Option<LibraryRootRecord>> {
        let conn = self.read_snapshot("reading a library root by identity")?;
        conn.query_row(
            "SELECT root_id, source_key, source_path, source_kind, display_name, scan_status,
                    track_count, last_scan_started_at, last_scan_finished_at, updated_at, cue_encoding
             FROM library_roots WHERE source_kind = ?1 AND COALESCE(source_key, '') = ?2 AND source_path = ?3",
            params![kind.as_db_str(), source_key.unwrap_or(""), path],
            library_root_from_row,
        )
        .optional()
        .map_err(|error| DbError::sqlite("read library root by identity", error))
    }

    pub fn set_library_root_cue_encoding(
        &self,
        root_id: i64,
        encoding: crate::cue_sheet::CueTextEncoding,
    ) -> DbResult<()> {
        let conn = self.connection("updating a library root CUE encoding")?;
        let changed = conn
            .execute(
                "UPDATE library_roots SET cue_encoding = ?2, updated_at = ?3 WHERE root_id = ?1",
                params![root_id, encoding.as_str(), now_epoch_secs_i64()],
            )
            .map_err(|error| DbError::sqlite("update library CUE encoding", error))?;
        if changed == 0 {
            return Err(DbError::Invariant(
                "library root missing during CUE encoding update",
            ));
        }
        Ok(())
    }

    pub fn upsert_library_root(
        &self,
        source_key: Option<&str>,
        source_path: &str,
        source_kind: LibraryRootSourceKind,
        display_name: &str,
        scan_status: LibraryRootScanStatus,
    ) -> DbResult<i64> {
        let conn = self.connection("upserting a library root")?;
        let now = now_epoch_secs_i64();
        conn.execute(
            r#"
            INSERT INTO library_roots
                (source_key, source_path, source_kind, display_name, scan_status, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(source_kind, COALESCE(source_key, ''), source_path) DO UPDATE SET
                display_name = excluded.display_name,
                scan_status = excluded.scan_status,
                updated_at = excluded.updated_at
            "#,
            params![
                source_key,
                source_path,
                source_kind.as_db_str(),
                display_name,
                scan_status.as_db_str(),
                now
            ],
        )
        .map_err(|error| DbError::sqlite("upsert library root", error))?;

        conn.query_row(
            "SELECT root_id FROM library_roots WHERE source_kind = ?1 AND COALESCE(source_key, '') = ?2 AND source_path = ?3",
            params![source_kind.as_db_str(), source_key.unwrap_or(""), source_path],
            |row| row.get(0),
        )
        .map_err(|error| DbError::sqlite("fetch upserted library root ID", error))
    }

    pub fn update_library_root_scan_status(
        &self,
        root_id: i64,
        scan_status: LibraryRootScanStatus,
        track_count: Option<u64>,
        started_at: Option<u64>,
        finished_at: Option<u64>,
    ) -> DbResult<()> {
        let conn = self.connection("updating library root scan status")?;
        let now = now_epoch_secs_i64();
        conn.execute(
            r#"
            UPDATE library_roots
            SET scan_status = ?2,
                track_count = COALESCE(?3, track_count),
                last_scan_started_at = COALESCE(?4, last_scan_started_at),
                last_scan_finished_at = COALESCE(?5, last_scan_finished_at),
                updated_at = ?6
            WHERE root_id = ?1
            "#,
            params![
                root_id,
                scan_status.as_db_str(),
                track_count.map(|v| v as i64),
                started_at.map(|v| v as i64),
                finished_at.map(|v| v as i64),
                now,
            ],
        )
        .map_err(|error| DbError::sqlite("update library root scan status", error))?;
        Ok(())
    }

    pub fn list_library_roots(&self) -> super::DbResult<Vec<LibraryRootRecord>> {
        let conn = self.read_snapshot("listing library roots")?;
        Self::library_roots_on(&conn)
    }

    pub(super) fn library_roots_on(
        conn: &rusqlite::Connection,
    ) -> super::DbResult<Vec<LibraryRootRecord>> {
        let mut stmt = conn
            .prepare(
                r#"
                SELECT root_id, source_key, source_path, source_kind, display_name, scan_status, track_count,
                       last_scan_started_at, last_scan_finished_at, updated_at, cue_encoding
                FROM library_roots
                ORDER BY updated_at DESC, root_id DESC
                "#,
            )
            .map_err(|source| super::DbError::sqlite("prepare library roots query", source))?;

        let rows = stmt
            .query_map([], library_root_from_row)
            .map_err(|source| super::DbError::sqlite("query library roots", source))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| super::DbError::sqlite("decode library roots", source))
    }
}

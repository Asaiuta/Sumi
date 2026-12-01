use rusqlite::{params, OptionalExtension};

use super::{
    bool_to_sqlite, AppDatabase, DbError, DbResult, LibraryRootScanStatus, StoredAnalysisTask,
};

fn analysis_task_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredAnalysisTask> {
    let result_json: Option<String> = row.get(7)?;
    Ok(StoredAnalysisTask {
        task_id: row.get::<_, i64>(0)? as u64,
        task_type: row.get(1)?,
        source_path: row.get(2)?,
        status: row.get(3)?,
        store_result: row.get::<_, i64>(4)? != 0,
        created_at_epoch_secs: row.get::<_, i64>(5)? as u64,
        updated_at_epoch_secs: row.get::<_, i64>(6)? as u64,
        result: result_json
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok()),
        error: row.get(8)?,
    })
}

impl AppDatabase {
    /// Called once under the application directory lease, before admitting work.
    /// A previous process cannot still own these tasks or temporary seen sets.
    pub(crate) fn recover_analysis_tasks(&self) -> DbResult<u64> {
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "recovering analysis tasks",
        })?;
        let tx = conn
            .transaction()
            .map_err(|source| DbError::sqlite("begin analysis task recovery", source))?;
        let highest: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(task_id), 0) FROM analysis_tasks",
                [],
                |row| row.get(0),
            )
            .map_err(|source| DbError::sqlite("read analysis task sequence", source))?;
        tx.execute("UPDATE analysis_tasks SET status = 'canceled', error_text = 'Interrupted by application restart' WHERE status IN ('queued', 'running', 'scanning')", [])
            .map_err(|source| DbError::sqlite("recover interrupted analysis tasks", source))?;
        tx.execute(
            "UPDATE library_roots SET scan_status = ?1 WHERE scan_status IN (?2, ?3, ?4)",
            params![
                LibraryRootScanStatus::Canceled.as_db_str(),
                LibraryRootScanStatus::Queued.as_db_str(),
                LibraryRootScanStatus::Running.as_db_str(),
                LibraryRootScanStatus::Scanning.as_db_str(),
            ],
        )
        .map_err(|source| DbError::sqlite("recover interrupted library roots", source))?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit analysis task recovery", source))?;
        Ok(highest.max(0) as u64)
    }

    pub fn upsert_analysis_task(&self, task: super::AnalysisTaskWrite<'_>) -> DbResult<()> {
        let super::AnalysisTaskWrite {
            task_id,
            task_type,
            source_path,
            status,
            store_result,
            created_at_epoch_secs,
            updated_at_epoch_secs,
            result,
            error,
        } = task;
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "persisting analysis task",
        })?;
        let result_json = result.map(|value| value.to_string());
        conn.execute(
            r#"
            INSERT INTO analysis_tasks
                (task_id, task_type, source_path, status, store_result, created_at, updated_at, result_json, error_text)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(task_id) DO UPDATE SET
                task_type = excluded.task_type,
                source_path = excluded.source_path,
                status = excluded.status,
                store_result = excluded.store_result,
                updated_at = excluded.updated_at,
                result_json = excluded.result_json,
                error_text = excluded.error_text
            "#,
            params![
                task_id as i64,
                task_type,
                source_path,
                status,
                bool_to_sqlite(store_result),
                created_at_epoch_secs as i64,
                updated_at_epoch_secs as i64,
                result_json,
                error,
            ],
        )
        .map_err(|source| DbError::sqlite("persist analysis task", source))?;
        Ok(())
    }

    pub fn get_analysis_task(&self, task_id: u64) -> DbResult<Option<StoredAnalysisTask>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading analysis task",
        })?;
        conn.query_row(
            r#"
            SELECT task_id, task_type, source_path, status, store_result, created_at, updated_at, result_json, error_text
            FROM analysis_tasks
            WHERE task_id = ?1
            "#,
            params![task_id as i64],
            analysis_task_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read analysis task", source))
    }

    pub fn recent_analysis_tasks(&self, limit: usize) -> DbResult<Vec<StoredAnalysisTask>> {
        self.recent_analysis_tasks_by_type(None, limit)
    }

    pub fn recent_analysis_tasks_by_type(
        &self,
        task_type: Option<&str>,
        limit: usize,
    ) -> DbResult<Vec<StoredAnalysisTask>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "listing analysis tasks",
        })?;
        let query_all = r#"
                SELECT task_id, task_type, source_path, status, store_result, created_at, updated_at, result_json, error_text
                FROM analysis_tasks
                ORDER BY updated_at DESC, task_id DESC
                LIMIT ?1
                "#;
        let query_filtered = r#"
                SELECT task_id, task_type, source_path, status, store_result, created_at, updated_at, result_json, error_text
                FROM analysis_tasks
                WHERE task_type = ?1
                ORDER BY updated_at DESC, task_id DESC
                LIMIT ?2
                "#;

        let rows = if let Some(task_type) = task_type {
            let mut stmt = conn.prepare(query_filtered).map_err(|source| {
                DbError::sqlite("prepare filtered analysis tasks query", source)
            })?;
            let rows = stmt
                .query_map(params![task_type, limit as i64], analysis_task_from_row)
                .map_err(|source| DbError::sqlite("query filtered analysis tasks", source))?
                .collect::<Result<Vec<_>, _>>();
            rows
        } else {
            let mut stmt = conn
                .prepare(query_all)
                .map_err(|source| DbError::sqlite("prepare analysis tasks query", source))?;
            let rows = stmt
                .query_map(params![limit as i64], analysis_task_from_row)
                .map_err(|source| DbError::sqlite("query analysis tasks", source))?
                .collect::<Result<Vec<_>, _>>();
            rows
        };

        rows.map_err(|source| DbError::sqlite("decode analysis tasks", source))
    }
}

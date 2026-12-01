use rusqlite::{params, Connection, TransactionBehavior};
use std::collections::HashMap;

use super::AppDatabase;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LocalMetadataProbeFailure {
    pub(crate) source_path: String,
    pub(crate) mtime: f64,
    pub(crate) size_bytes: u64,
    pub(crate) attempts: u32,
    pub(crate) retry_after_epoch_secs: u64,
}

impl LocalMetadataProbeFailure {
    pub(crate) fn matches_fingerprint(&self, mtime: f64, size_bytes: u64) -> bool {
        (self.mtime - mtime).abs() < 1.0 && self.size_bytes == size_bytes
    }

    pub(crate) fn next_attempt(
        source_path: String,
        mtime: f64,
        size_bytes: u64,
        previous: Option<&Self>,
        now_epoch_secs: u64,
    ) -> Self {
        let attempts = previous
            .filter(|failure| failure.matches_fingerprint(mtime, size_bytes))
            .map_or(1, |failure| failure.attempts.saturating_add(1));
        Self {
            source_path,
            mtime,
            size_bytes,
            attempts,
            retry_after_epoch_secs: now_epoch_secs
                .saturating_add(local_metadata_probe_retry_delay_secs(attempts)),
        }
    }
}

pub(crate) fn local_metadata_probe_retry_delay_secs(attempts: u32) -> u64 {
    const BASE_DELAY_SECS: u64 = 60;
    const MAX_DELAY_SECS: u64 = 24 * 60 * 60;
    let exponent = attempts.saturating_sub(1).min(20);
    BASE_DELAY_SECS
        .saturating_mul(1_u64 << exponent)
        .min(MAX_DELAY_SECS)
}

impl AppDatabase {
    pub(crate) fn load_local_metadata_probe_failures(
        &self,
        root_id: i64,
    ) -> Result<HashMap<String, LocalMetadataProbeFailure>, String> {
        let conn = self.conn.lock().map_err(|error| error.to_string())?;
        let mut statement = conn
            .prepare(
                "SELECT source_path, mtime, size_bytes, attempts, retry_after_epoch_secs
                 FROM library_scan_probe_failures
                 WHERE root_id = ?1",
            )
            .map_err(|error| format!("Failed to prepare local metadata failure lookup: {error}"))?;
        let rows = statement
            .query_map(params![root_id], |row| {
                Ok(LocalMetadataProbeFailure {
                    source_path: row.get(0)?,
                    mtime: row.get(1)?,
                    size_bytes: row.get(2)?,
                    attempts: row.get(3)?,
                    retry_after_epoch_secs: row.get(4)?,
                })
            })
            .map_err(|error| format!("Failed to query local metadata failures: {error}"))?;
        let failures = rows
            .map(|row| row.map(|failure| (failure.source_path.clone(), failure)))
            .collect::<Result<HashMap<_, _>, _>>()
            .map_err(|error| format!("Failed to decode local metadata failures: {error}"))?;
        Ok(failures)
    }

    pub(crate) fn store_local_metadata_probe_failures(
        &self,
        root_id: i64,
        scan_task_id: u64,
        failures: &[LocalMetadataProbeFailure],
    ) -> Result<(), String> {
        if failures.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().map_err(|error| error.to_string())?;
        let transaction = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start metadata failure transaction: {error}"))?;
        {
            let mut statement = transaction
                .prepare_cached(
                    "INSERT INTO library_scan_probe_failures
                         (root_id, source_path, mtime, size_bytes, attempts, retry_after_epoch_secs)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(root_id, source_path) DO UPDATE SET
                         mtime = excluded.mtime,
                         size_bytes = excluded.size_bytes,
                         attempts = excluded.attempts,
                         retry_after_epoch_secs = excluded.retry_after_epoch_secs",
                )
                .map_err(|error| format!("Failed to prepare metadata failure write: {error}"))?;
            for failure in failures {
                let size_bytes = i64::try_from(failure.size_bytes)
                    .map_err(|_| "Metadata file size exceeds the SQLite integer range")?;
                let retry_after = i64::try_from(failure.retry_after_epoch_secs)
                    .map_err(|_| "Metadata retry time exceeds the SQLite integer range")?;
                statement
                    .execute(params![
                        root_id,
                        failure.source_path,
                        failure.mtime,
                        size_bytes,
                        i64::from(failure.attempts),
                        retry_after,
                    ])
                    .map_err(|error| {
                        format!(
                            "Failed to record metadata probe failure '{}': {error}",
                            failure.source_path
                        )
                    })?;
            }
        }
        {
            ensure_probe_seen_on(&transaction)?;
            let mut seen = transaction.prepare_cached(
                "INSERT OR IGNORE INTO temp.library_probe_seen(task_id, source_path) VALUES (?1, ?2)",
            ).map_err(|error| format!("Failed to prepare metadata failure presence write: {error}"))?;
            for failure in failures {
                seen.execute(params![scan_task_id as i64, failure.source_path])
                    .map_err(|error| {
                        format!("Failed to mark metadata failure path seen: {error}")
                    })?;
            }
        }
        transaction
            .commit()
            .map_err(|error| format!("Failed to commit metadata failure state: {error}"))
    }

    pub(crate) fn clear_local_metadata_probe_failures(
        &self,
        root_id: i64,
        source_paths: &[String],
    ) -> Result<(), String> {
        if source_paths.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().map_err(|error| error.to_string())?;
        let transaction = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start metadata failure cleanup: {error}"))?;
        {
            let mut statement = transaction
                .prepare_cached(
                    "DELETE FROM library_scan_probe_failures
                     WHERE root_id = ?1 AND source_path = ?2",
                )
                .map_err(|error| format!("Failed to prepare metadata failure cleanup: {error}"))?;
            for source_path in source_paths {
                statement
                    .execute(params![root_id, source_path])
                    .map_err(|error| {
                        format!("Failed to clear metadata probe failure '{source_path}': {error}")
                    })?;
            }
        }
        transaction
            .commit()
            .map_err(|error| format!("Failed to commit metadata failure cleanup: {error}"))
    }

    #[cfg(test)]
    fn local_metadata_probe_failure_count(&self, root_id: i64) -> Result<u64, String> {
        let conn = self.conn.lock().map_err(|error| error.to_string())?;
        conn.query_row(
            "SELECT COUNT(*) FROM library_scan_probe_failures WHERE root_id = ?1",
            params![root_id],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count as u64)
        .map_err(|error| format!("Failed to count metadata probe failures: {error}"))
    }
}

fn ensure_probe_seen_on(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS library_probe_seen (
            task_id INTEGER NOT NULL,
            source_path TEXT NOT NULL,
            PRIMARY KEY(task_id, source_path)
        )",
    )
    .map_err(|error| format!("Failed to prepare metadata failure presence table: {error}"))
}

pub(super) fn clear_probe_seen_on(conn: &Connection, task: u64) -> Result<(), String> {
    ensure_probe_seen_on(conn)?;
    conn.execute(
        "DELETE FROM temp.library_probe_seen WHERE task_id = ?1",
        [task as i64],
    )
    .map(|_| ())
    .map_err(|error| format!("Failed to clear metadata failure presence: {error}"))
}

pub(super) fn prune_unseen_probe_failures_on(
    conn: &Connection,
    root_id: i64,
    task: u64,
) -> Result<(), String> {
    ensure_probe_seen_on(conn)?;
    conn.execute(
        "DELETE FROM library_scan_probe_failures
         WHERE root_id = ?1 AND NOT EXISTS (
             SELECT 1 FROM temp.library_probe_seen seen WHERE seen.task_id = ?2
               AND seen.source_path = library_scan_probe_failures.source_path
         )",
        params![root_id, task as i64],
    )
    .map(|_| ())
    .map_err(|error| format!("Failed to prune missing metadata failure paths: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_grows_and_is_capped_without_exhausting_attempts() {
        assert_eq!(local_metadata_probe_retry_delay_secs(1), 60);
        assert_eq!(local_metadata_probe_retry_delay_secs(2), 120);
        assert_eq!(local_metadata_probe_retry_delay_secs(3), 240);
        assert_eq!(local_metadata_probe_retry_delay_secs(32), 24 * 60 * 60);
        assert_eq!(
            local_metadata_probe_retry_delay_secs(u32::MAX),
            24 * 60 * 60
        );
    }

    #[test]
    fn probe_failure_state_does_not_change_catalog_revision() {
        let db = AppDatabase::in_memory().unwrap();
        let root_id = db
            .upsert_library_root(
                None,
                "D:/music",
                crate::app_database::LibraryRootSourceKind::Local,
                "Music",
                crate::app_database::LibraryRootScanStatus::Completed,
            )
            .unwrap();
        let before = db.library_summary_stats().unwrap().revision;
        let failure = LocalMetadataProbeFailure {
            source_path: "D:/music/new.flac".into(),
            mtime: 12_345.0,
            size_bytes: 12_000,
            attempts: 1,
            retry_after_epoch_secs: 99,
        };

        db.store_local_metadata_probe_failures(root_id, 41, std::slice::from_ref(&failure))
            .unwrap();
        let loaded = db.load_local_metadata_probe_failures(root_id).unwrap();
        assert_eq!(loaded.get(&failure.source_path), Some(&failure));
        assert_eq!(db.library_summary_stats().unwrap().revision, before);

        db.clear_local_metadata_probe_failures(root_id, &[failure.source_path.clone()])
            .unwrap();
        assert!(db
            .load_local_metadata_probe_failures(root_id)
            .unwrap()
            .is_empty());
        assert_eq!(db.library_summary_stats().unwrap().revision, before);
    }

    #[test]
    fn probe_failures_are_kept_only_for_paths_seen_by_a_complete_scan() {
        let db = AppDatabase::in_memory().unwrap();
        let root_id = db
            .upsert_library_root(
                None,
                "D:/music",
                crate::app_database::LibraryRootSourceKind::Local,
                "Music",
                crate::app_database::LibraryRootScanStatus::Completed,
            )
            .unwrap();
        let failure = LocalMetadataProbeFailure {
            source_path: "D:/music/new.flac".into(),
            mtime: 12_345.0,
            size_bytes: 12_000,
            attempts: 1,
            retry_after_epoch_secs: 99,
        };
        // A global media row can exist without membership in this root.
        db.record_media_stub(&failure.source_path).unwrap();
        db.begin_library_scan_seen_set(41).unwrap();
        db.store_local_metadata_probe_failures(root_id, 41, std::slice::from_ref(&failure))
            .unwrap();
        db.finalize_library_root_scan(root_id, 41, 100).unwrap();

        assert!(db
            .load_local_metadata_probe_failures(root_id)
            .unwrap()
            .contains_key(&failure.source_path));
        let conn = db.conn.lock().unwrap();
        let memberships: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM library_root_memberships WHERE root_id = ?1",
                params![root_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(memberships, 0);
        drop(conn);

        db.begin_library_scan_seen_set(42).unwrap();
        db.finalize_library_root_scan(root_id, 42, 101).unwrap();
        assert_eq!(db.local_metadata_probe_failure_count(root_id).unwrap(), 0);
    }
}

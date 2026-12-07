use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::collections::{HashMap, HashSet};

use super::{
    AppDatabase, DbError, DbResult, LibraryCleanupReport, LibraryRootDeleteRecord,
    LibraryRootScanStatus, LibraryRootSourceKind, LibraryScanFinalizeRecord,
    LibraryScanSnapshotRecord, media_id_for_path, now_epoch_secs_i64,
};

mod cleanup;
mod metadata_probe_failures;
pub(super) use cleanup::{LibraryCleanupTarget, cleanup_media_targets_tx};
pub(crate) use metadata_probe_failures::LocalMetadataProbeFailure;
use metadata_probe_failures::{clear_probe_seen_on, prune_unseen_probe_failures_on};
#[derive(Debug, thiserror::Error)]
pub enum LibraryRootDeleteError {
    #[error("Library root cannot be deleted while a scan is in progress")]
    ScanInProgress,
    #[error(transparent)]
    Database(#[from] DbError),
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum LibraryScanFinalizeMode {
    Complete,
    Partial,
}

impl LibraryScanFinalizeMode {
    fn root_status(self) -> LibraryRootScanStatus {
        match self {
            Self::Complete => LibraryRootScanStatus::Completed,
            Self::Partial => LibraryRootScanStatus::Partial,
        }
    }
}

pub(super) fn resolve_cleanup_targets_for_media_ids_tx(
    conn: &Connection,
    media_ids: &[String],
) -> DbResult<Vec<LibraryCleanupTarget>> {
    let mut stmt = conn
        .prepare("SELECT media_id, source_path FROM media_items WHERE media_id = ?1")
        .map_err(|error| DbError::sqlite("prepare media cleanup target lookup", error))?;
    let mut targets = Vec::with_capacity(media_ids.len());
    let mut seen = HashSet::with_capacity(media_ids.len());
    for media_id in media_ids.iter().map(|value| value.trim()) {
        if media_id.is_empty() || !seen.insert(media_id) {
            continue;
        }
        let target = stmt
            .query_row([media_id], |row| {
                Ok(LibraryCleanupTarget {
                    media_id: row.get(0)?,
                    source_path: row.get(1)?,
                })
            })
            .optional()
            .map_err(|error| DbError::sqlite("resolve media cleanup target", error))?;
        if let Some(target) = target {
            targets.push(target);
        }
    }
    Ok(targets)
}

fn targets_without_memberships(
    conn: &Connection,
    mut targets: Vec<LibraryCleanupTarget>,
) -> DbResult<Vec<LibraryCleanupTarget>> {
    // One bind parameter per candidate, well below SQLite's historical limit of 999.
    const BATCH_SIZE: usize = 256;
    let mut orphaned_ids = HashSet::new();
    for batch in targets.chunks(BATCH_SIZE) {
        let values = std::iter::repeat_n("(?)", batch.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "WITH candidates(media_id) AS (VALUES {values})
             SELECT candidate.media_id
             FROM candidates AS candidate
             WHERE NOT EXISTS (
                 SELECT 1 FROM library_root_memberships AS membership
                 WHERE membership.media_id = candidate.media_id
             )"
        );
        let mut stmt = conn
            .prepare_cached(&sql)
            .map_err(|error| DbError::sqlite("prepare orphaned library media query", error))?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(batch.iter().map(|target| target.media_id.as_str())),
                |row| row.get::<_, String>(0),
            )
            .map_err(|error| DbError::sqlite("query orphaned library media", error))?;
        for row in rows {
            orphaned_ids.insert(
                row.map_err(|error| DbError::sqlite("decode orphaned library media", error))?,
            );
        }
    }
    // The SQL results classify exact IDs. Keep the input order and duplicates.
    targets.retain(|target| orphaned_ids.contains(&target.media_id));
    Ok(targets)
}

pub(super) fn reindex_local_playlist_items_in_conn(
    conn: &Connection,
    playlist_id: &str,
) -> rusqlite::Result<()> {
    let media_ids = {
        let mut stmt = conn.prepare(
            r#"
            SELECT media_id
            FROM local_playlist_items
            WHERE playlist_id = ?1
            ORDER BY position_index ASC, added_at DESC, media_id ASC
            "#,
        )?;
        let rows = stmt.query_map(params![playlist_id], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (index, media_id) in media_ids.iter().enumerate() {
        conn.execute(
            r#"
            UPDATE local_playlist_items
            SET position_index = ?3
            WHERE playlist_id = ?1 AND media_id = ?2
            "#,
            params![playlist_id, media_id, index as i64],
        )?;
    }
    Ok(())
}

pub(super) fn reconcile_library_membership_identity(
    conn: &Connection,
    old_media_id: &str,
    new_media_id: &str,
) -> super::DbResult<()> {
    if old_media_id == new_media_id {
        return Ok(());
    }
    conn.execute(
        r#"
        DELETE FROM library_root_memberships
        WHERE media_id = ?1
          AND EXISTS (
              SELECT 1
              FROM library_root_memberships canonical
              WHERE canonical.root_id = library_root_memberships.root_id
                AND canonical.media_id = ?2
          )
        "#,
        params![old_media_id, new_media_id],
    )
    .map_err(|source| super::DbError::sqlite("deduplicate library memberships", source))?;
    conn.execute(
        "UPDATE library_root_memberships SET media_id = ?1, updated_at = ?3 WHERE media_id = ?2",
        params![new_media_id, old_media_id, now_epoch_secs_i64()],
    )
    .map_err(|source| super::DbError::sqlite("retarget library memberships", source))?;
    Ok(())
}

impl AppDatabase {
    pub fn begin_library_scan_seen_set(&self, scan_task_id: u64) -> DbResult<()> {
        let conn = self.connection("starting a library scan")?;
        ensure_library_scan_seen_table(&conn)?;
        ensure_library_cue_scan_seen_table(&conn)?;
        conn.execute(
            "DELETE FROM temp.library_scan_seen WHERE task_id = ?1",
            params![scan_task_id as i64],
        )
        .map_err(|error| DbError::sqlite("reset library scan seen set", error))?;
        conn.execute(
            "DELETE FROM temp.library_cue_scan_seen WHERE task_id = ?1",
            params![scan_task_id as i64],
        )
        .map_err(|error| DbError::sqlite("reset library CUE scan seen set", error))?;
        clear_probe_seen_on(&conn, scan_task_id)
    }

    pub fn mark_library_scan_seen_media_ids(
        &self,
        scan_task_id: u64,
        media_ids: &[String],
    ) -> DbResult<()> {
        if media_ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.connection("recording library scan progress")?;
        ensure_library_scan_seen_table(&conn)?;
        let tx = conn
            .transaction()
            .map_err(|error| DbError::sqlite("start library scan transaction", error))?;
        mark_scan_media_seen_on(&tx, scan_task_id, media_ids)?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit library scan seen set", error))?;
        Ok(())
    }

    pub fn clear_library_scan_seen_set(&self, scan_task_id: u64) -> DbResult<()> {
        let conn = self.connection("clearing library scan state")?;
        ensure_library_scan_seen_table(&conn)?;
        ensure_library_cue_scan_seen_table(&conn)?;
        conn.execute(
            "DELETE FROM temp.library_scan_seen WHERE task_id = ?1",
            params![scan_task_id as i64],
        )
        .map_err(|error| DbError::sqlite("clear library scan seen set", error))?;
        conn.execute(
            "DELETE FROM temp.library_cue_scan_seen WHERE task_id = ?1",
            params![scan_task_id as i64],
        )
        .map_err(|error| DbError::sqlite("clear library CUE scan seen set", error))?;
        clear_probe_seen_on(&conn, scan_task_id)
    }

    pub fn load_library_scan_snapshot(
        &self,
        root_id: i64,
    ) -> DbResult<HashMap<String, LibraryScanSnapshotRecord>> {
        let conn = self.read_snapshot("loading the library scan snapshot")?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT media_items.media_id, media_items.source_path, media_items.mtime,
                       media_items.size_bytes,
                       (
                           SELECT file_path FROM cover_art_cache
                           WHERE cover_art_cache.media_id = media_items.media_id
                             AND file_path IS NOT NULL
                           ORDER BY created_at DESC, cover_art_id DESC
                           LIMIT 1
                       ) AS cover_file_path
                FROM library_root_memberships
                JOIN media_items ON media_items.media_id = library_root_memberships.media_id
                JOIN library_roots ON library_roots.root_id = library_root_memberships.root_id
                WHERE library_root_memberships.root_id = ?1
                  AND NOT EXISTS (
                      SELECT 1 FROM cue_tracks
                      WHERE cue_tracks.media_id = media_items.media_id
                  )
                  AND (
                      (library_roots.source_kind = ?2 AND media_items.source_kind = 'local')
                      OR (
                          library_roots.source_kind = ?3
                          AND media_items.source_kind = 'remote'
                          AND NOT EXISTS (
                              SELECT 1
                              FROM online_track_sources
                              WHERE online_track_sources.media_id = media_items.media_id
                          )
                      )
                  )
                "#,
            )
            .map_err(|error| DbError::sqlite("prepare root scan snapshot query", error))?;
        let rows = stmt
            .query_map(
                params![
                    root_id,
                    LibraryRootSourceKind::Local.as_db_str(),
                    LibraryRootSourceKind::WebDav.as_db_str(),
                ],
                |row| {
                    let size = row.get::<_, Option<i64>>(3)?;
                    Ok((
                        row.get::<_, String>(1)?,
                        LibraryScanSnapshotRecord {
                            media_id: row.get(0)?,
                            mtime: row.get(2)?,
                            size_bytes: size.map(|value| value as u64),
                            cover_file_path: row.get(4)?,
                        },
                    ))
                },
            )
            .map_err(|error| DbError::sqlite("query root scan snapshot", error))?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|error| DbError::sqlite("decode root scan snapshot", error))
    }

    pub fn finalize_library_root_scan(
        &self,
        root_id: i64,
        scan_task_id: u64,
        finished_at: u64,
    ) -> DbResult<LibraryScanFinalizeRecord> {
        self.finalize_library_root_scan_with_mode(
            root_id,
            scan_task_id,
            finished_at,
            LibraryScanFinalizeMode::Complete,
        )
    }

    pub fn finalize_partial_library_root_scan(
        &self,
        root_id: i64,
        scan_task_id: u64,
        finished_at: u64,
    ) -> DbResult<LibraryScanFinalizeRecord> {
        self.finalize_library_root_scan_with_mode(
            root_id,
            scan_task_id,
            finished_at,
            LibraryScanFinalizeMode::Partial,
        )
    }

    fn finalize_library_root_scan_with_mode(
        &self,
        root_id: i64,
        scan_task_id: u64,
        finished_at: u64,
        mode: LibraryScanFinalizeMode,
    ) -> DbResult<LibraryScanFinalizeRecord> {
        let mut conn = self.connection("finalizing a library scan")?;
        ensure_library_scan_seen_table(&conn)?;
        ensure_library_cue_scan_seen_table(&conn)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start library scan finalize transaction", error))?;
        let root_exists = tx
            .query_row(
                "SELECT 1 FROM library_roots WHERE root_id = ?1",
                params![root_id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|error| {
                DbError::sqlite("inspect library root before finalizing scan", error)
            })?;
        if root_exists.is_none() {
            return Err(DbError::Invariant(
                "library root disappeared while finalizing scan",
            ));
        }

        let stale_targets = if mode == LibraryScanFinalizeMode::Complete {
            let mut stmt = tx
                .prepare(
                    r#"
                    SELECT media_items.media_id, media_items.source_path
                    FROM library_root_memberships
                    JOIN media_items ON media_items.media_id = library_root_memberships.media_id
                    WHERE library_root_memberships.root_id = ?1
                      AND NOT EXISTS (
                          SELECT 1
                          FROM temp.library_scan_seen seen
                          WHERE seen.task_id = ?2
                            AND seen.media_id = library_root_memberships.media_id
                      )
                    "#,
                )
                .map_err(|error| DbError::sqlite("prepare stale membership query", error))?;
            let rows = stmt
                .query_map(params![root_id, scan_task_id as i64], |row| {
                    Ok(LibraryCleanupTarget {
                        media_id: row.get(0)?,
                        source_path: row.get(1)?,
                    })
                })
                .map_err(|error| DbError::sqlite("query stale memberships", error))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| DbError::sqlite("decode stale memberships", error))?
        } else {
            Vec::new()
        };
        tx.execute(
            r#"
            INSERT INTO cue_sheet_memberships (root_id, cue_id, created_at, updated_at)
            SELECT ?1, seen.cue_id, ?3, ?3
            FROM temp.library_cue_scan_seen seen
            JOIN cue_sheets ON cue_sheets.cue_id = seen.cue_id
            WHERE seen.task_id = ?2
            ON CONFLICT(root_id, cue_id) DO UPDATE SET updated_at = excluded.updated_at
            "#,
            params![root_id, scan_task_id as i64, now_epoch_secs_i64()],
        )
        .map_err(|error| DbError::sqlite("commit seen CUE memberships", error))?;
        if mode == LibraryScanFinalizeMode::Complete {
            tx.execute(
                r#"
                DELETE FROM cue_sheet_memberships
                WHERE root_id = ?1
                  AND NOT EXISTS (
                      SELECT 1 FROM temp.library_cue_scan_seen seen
                      WHERE seen.task_id = ?2 AND seen.cue_id = cue_sheet_memberships.cue_id
                  )
                "#,
                params![root_id, scan_task_id as i64],
            )
            .map_err(|error| DbError::sqlite("remove stale CUE memberships", error))?;
            tx.execute(
                "DELETE FROM cue_sheets WHERE NOT EXISTS (SELECT 1 FROM cue_sheet_memberships WHERE cue_sheet_memberships.cue_id = cue_sheets.cue_id)",
                [],
            )
            .map_err(|error| DbError::sqlite("remove stale CUE sheets", error))?;
        }
        let now = now_epoch_secs_i64();
        tx.execute(
            r#"
            INSERT INTO library_root_memberships (root_id, media_id, created_at, updated_at)
            SELECT ?1, seen.media_id, ?3, ?3
            FROM temp.library_scan_seen seen
            JOIN media_items ON media_items.media_id = seen.media_id
            JOIN library_roots ON library_roots.root_id = ?1
            WHERE seen.task_id = ?2
              AND (
                  (library_roots.source_kind = ?4 AND media_items.source_kind = 'local')
                  OR (
                      library_roots.source_kind = ?5
                      AND media_items.source_kind = 'remote'
                      AND NOT EXISTS (
                          SELECT 1
                          FROM online_track_sources
                          WHERE online_track_sources.media_id = media_items.media_id
                      )
                  )
              )
            ON CONFLICT(root_id, media_id) DO UPDATE SET updated_at = excluded.updated_at
            "#,
            params![
                root_id,
                scan_task_id as i64,
                now,
                LibraryRootSourceKind::Local.as_db_str(),
                LibraryRootSourceKind::WebDav.as_db_str(),
            ],
        )
        .map_err(|error| DbError::sqlite("commit seen library memberships", error))?;
        let cleanup = if mode == LibraryScanFinalizeMode::Complete {
            prune_unseen_probe_failures_on(&tx, root_id, scan_task_id)?;
            tx.execute(
                r#"
                DELETE FROM library_root_memberships
                WHERE root_id = ?1
                  AND NOT EXISTS (
                      SELECT 1
                      FROM temp.library_scan_seen seen
                      WHERE seen.task_id = ?2
                        AND seen.media_id = library_root_memberships.media_id
                  )
                "#,
                params![root_id, scan_task_id as i64],
            )
            .map_err(|error| DbError::sqlite("remove stale library memberships", error))?;
            let orphaned_targets = targets_without_memberships(&tx, stale_targets)?;
            cleanup_media_targets_tx(&tx, &orphaned_targets)?
        } else {
            LibraryCleanupReport::default()
        };
        let track_count = tx
            .query_row(
                r#"
                SELECT COUNT(*)
                FROM library_root_memberships membership
                JOIN media_items ON media_items.media_id = membership.media_id
                WHERE membership.root_id = ?1
                  AND NOT EXISTS (
                      SELECT 1
                      FROM cue_tracks
                      JOIN library_root_memberships cue_membership
                        ON cue_membership.media_id = cue_tracks.media_id
                      WHERE cue_tracks.physical_media_id = media_items.media_id
                        AND cue_membership.root_id = membership.root_id
                  )
                "#,
                params![root_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|error| DbError::sqlite("count finalized library memberships", error))?
            as u64;
        tx.execute(
            r#"
            UPDATE library_roots
            SET scan_status = ?2,
                track_count = ?3,
                last_scan_finished_at = ?4,
                updated_at = ?5
            WHERE root_id = ?1
            "#,
            params![
                root_id,
                mode.root_status().as_db_str(),
                track_count as i64,
                finished_at as i64,
                now
            ],
        )
        .map_err(|error| DbError::sqlite("finalize library root scan state", error))?;
        tx.execute(
            "DELETE FROM temp.library_scan_seen WHERE task_id = ?1",
            params![scan_task_id as i64],
        )
        .map_err(|error| DbError::sqlite("clear finalized library scan seen set", error))?;
        tx.execute(
            "DELETE FROM temp.library_cue_scan_seen WHERE task_id = ?1",
            params![scan_task_id as i64],
        )
        .map_err(|error| DbError::sqlite("clear finalized CUE scan seen set", error))?;
        clear_probe_seen_on(&tx, scan_task_id)?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit library scan finalize transaction", error))?;
        Ok(LibraryScanFinalizeRecord {
            track_count,
            cleanup,
        })
    }

    pub fn delete_library_root(
        &self,
        root_id: i64,
    ) -> Result<Option<LibraryRootDeleteRecord>, LibraryRootDeleteError> {
        let mut conn = self.connection("deleting a library root")?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start library root deletion", error))?;
        let root = tx
            .query_row(
                "SELECT source_path, scan_status FROM library_roots WHERE root_id = ?1",
                params![root_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, LibraryRootScanStatus>(1)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| DbError::sqlite("fetch library root for deletion", error))?;
        let Some((root_path, scan_status)) = root else {
            return Ok(None);
        };
        if scan_status == LibraryRootScanStatus::Scanning {
            return Err(LibraryRootDeleteError::ScanInProgress);
        }
        let candidates = {
            let mut stmt = tx
                .prepare(
                    r#"
                    SELECT media_items.media_id, media_items.source_path
                    FROM library_root_memberships
                    JOIN media_items ON media_items.media_id = library_root_memberships.media_id
                    WHERE library_root_memberships.root_id = ?1
                    "#,
                )
                .map_err(|error| DbError::sqlite("prepare root member cleanup query", error))?;
            let rows = stmt
                .query_map(params![root_id], |row| {
                    Ok(LibraryCleanupTarget {
                        media_id: row.get(0)?,
                        source_path: row.get(1)?,
                    })
                })
                .map_err(|error| DbError::sqlite("query root members for cleanup", error))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| DbError::sqlite("decode root members for cleanup", error))?
        };
        tx.execute(
            "DELETE FROM library_roots WHERE root_id = ?1",
            params![root_id],
        )
        .map_err(|error| DbError::sqlite("delete library root", error))?;
        tx.execute(
            "DELETE FROM cue_sheets WHERE NOT EXISTS (SELECT 1 FROM cue_sheet_memberships WHERE cue_sheet_memberships.cue_id = cue_sheets.cue_id)",
            [],
        )
        .map_err(|error| DbError::sqlite("delete orphaned CUE sheets", error))?;
        let orphaned_targets = targets_without_memberships(&tx, candidates)?;
        let cleanup = cleanup_media_targets_tx(&tx, &orphaned_targets)?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit library root deletion", error))?;
        Ok(Some(LibraryRootDeleteRecord { root_path, cleanup }))
    }
}

pub(super) fn mark_scan_media_seen_on(
    conn: &Connection,
    scan_task_id: u64,
    media_ids: &[String],
) -> DbResult<()> {
    let mut stmt = conn
        .prepare_cached(
            "INSERT OR IGNORE INTO temp.library_scan_seen (task_id, media_id) VALUES (?1, ?2)",
        )
        .map_err(|error| DbError::sqlite("prepare library scan seen insert", error))?;
    for media_id in media_ids {
        stmt.execute(params![scan_task_id as i64, media_id])
            .map_err(|error| DbError::sqlite("mark library media seen", error))?;
    }
    Ok(())
}

fn ensure_library_scan_seen_table(conn: &Connection) -> DbResult<()> {
    conn.execute_batch(
        r#"
        CREATE TEMP TABLE IF NOT EXISTS library_scan_seen (
            task_id INTEGER NOT NULL,
            media_id TEXT NOT NULL,
            PRIMARY KEY (task_id, media_id)
        );
        "#,
    )
    .map_err(|error| DbError::sqlite("prepare library scan seen table", error))
}

fn ensure_library_cue_scan_seen_table(conn: &Connection) -> DbResult<()> {
    conn.execute_batch(
        r#"
        CREATE TEMP TABLE IF NOT EXISTS library_cue_scan_seen (
            task_id INTEGER NOT NULL,
            cue_id TEXT NOT NULL,
            PRIMARY KEY (task_id, cue_id)
        );
        "#,
    )
    .map_err(|error| DbError::sqlite("prepare library CUE scan seen table", error))
}

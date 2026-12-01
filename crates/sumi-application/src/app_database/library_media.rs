use rusqlite::{params, params_from_iter, OptionalExtension};
use std::{collections::HashMap, sync::Arc};

use super::library_memberships::{
    cleanup_media_targets_tx, resolve_cleanup_targets_for_media_ids_tx,
};
use super::{
    media_item_from_row, AppDatabase, DbError, DbResult, LibraryCatalogSnapshot,
    LibraryOrderedPage, LibraryTrackDetailRecord, MediaItemRecord,
};
use crate::library_catalog::{
    summary::{CatalogSummary, SummaryAccumulator},
    LibrarySummaryStatsRecord, TrackFacts,
};

pub(super) struct LibraryPageSummaryCache {
    catalog_revision: i64,
    summary: Arc<CatalogSummary>,
}

pub(super) fn library_summary_stats_sql() -> String {
    format!(
        "{LIBRARY_VISIBLE_TRACKS_CTE},
        per_asset AS (
            SELECT asset_id, COUNT(*) AS visible_count,
                   MAX(COALESCE(asset_size, 0)) AS asset_size
            FROM visible_library_tracks
            GROUP BY asset_id
        )
        SELECT COALESCE(SUM(visible_count), 0), COALESCE(SUM(asset_size), 0),
               (SELECT revision FROM catalog_revision WHERE id = 1)
        FROM per_asset"
    )
}
pub(super) fn library_page_summary_rows_sql() -> String {
    format!(
        "{LIBRARY_VISIBLE_TRACKS_CTE} SELECT source_path, asset_size, asset_id FROM visible_library_tracks"
    )
}

// Start CUE shadowing at the physical-media index. Joining inside the anti-join
// lets SQLite scan every member of the root before checking for a CUE track.
const LIBRARY_VISIBLE_TRACKS_CTE: &str = r#"
    WITH visible_library_tracks AS (
        SELECT media_items.rowid AS track_key, media_items.*,
               COALESCE(cue_tracks.physical_media_id, media_items.media_id) AS asset_id,
               CASE WHEN cue_tracks.media_id IS NULL
                    THEN media_items.size_bytes ELSE physical_media.size_bytes END AS asset_size
        FROM media_items
        LEFT JOIN cue_tracks ON cue_tracks.media_id = media_items.media_id
        LEFT JOIN media_items physical_media ON physical_media.media_id = cue_tracks.physical_media_id
        WHERE EXISTS (
            SELECT 1
            FROM library_root_memberships
            WHERE library_root_memberships.media_id = media_items.media_id
              AND NOT EXISTS (
                  SELECT 1
                  FROM cue_tracks
                  WHERE cue_tracks.physical_media_id = media_items.media_id
                    AND EXISTS (
                        SELECT 1
                        FROM library_root_memberships cue_membership
                        WHERE cue_membership.root_id = library_root_memberships.root_id
                          AND cue_membership.media_id = cue_tracks.media_id
                    )
              )
        )
    )
"#;

pub(super) fn library_track_rows_sql() -> String {
    format!(
        r#"{LIBRARY_VISIBLE_TRACKS_CTE}
        SELECT track_key, source_path, title, artist, album, track_number, duration_secs,
               sample_rate, bitrate_bps, bits_per_sample,
               media_id, added_at, updated_at,
               EXISTS (
                   SELECT 1
                   FROM cover_art_cache
                   WHERE cover_art_cache.media_id = media_items.media_id
                   LIMIT 1
               ) AS has_cover_art,
               external_artwork_url,
               asset_size, codec, mtime, disc_number, file_created_at
        FROM visible_library_tracks AS media_items
        ORDER BY lower(COALESCE(NULLIF(title, ''), source_path)), media_id
        LIMIT ?1 OFFSET ?2"#
    )
}

fn library_track_facts_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrackFacts> {
    let source_path: String = row.get("source_path")?;
    let stored_size: Option<i64> = row.get("asset_size")?;
    let track_number = row.get::<_, Option<i64>>("track_number")?;
    let disc_number = row
        .get::<_, Option<i64>>("disc_number")?
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number > 0);
    let sample_rate = row.get::<_, Option<i64>>("sample_rate")?;
    let bits_per_sample = row.get::<_, Option<i64>>("bits_per_sample")?;

    Ok(TrackFacts {
        track_key: row.get("track_key")?,
        media_id: row.get("media_id")?,
        source_path,
        modified_at: row.get("mtime")?,
        created_at: row.get("file_created_at")?,
        title: row.get("title")?,
        artist: row.get("artist")?,
        album: row.get("album")?,
        track_number: track_number.map(|value| value as u32),
        disc_number,
        codec: row.get("codec")?,
        duration_secs: row.get("duration_secs")?,
        sample_rate: sample_rate.map(|value| value as u32),
        bitrate_bps: row.get("bitrate_bps")?,
        bits_per_sample: bits_per_sample.map(|value| value as u32),
        has_cover_art: row.get::<_, i64>("has_cover_art")? != 0,
        external_artwork_url: row.get("external_artwork_url")?,
        size_bytes: stored_size.map(|value| value as u64),
        added_at_epoch_secs: row.get::<_, i64>("added_at")? as u64,
        updated_at_epoch_secs: row.get::<_, i64>("updated_at")? as u64,
    })
}

impl AppDatabase {
    pub fn recent_media_items(&self, limit: usize) -> DbResult<Vec<MediaItemRecord>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading recent media items",
        })?;
        let sql = format!(
            "{} ORDER BY updated_at DESC, media_id DESC LIMIT ?1",
            super::media_item_select_sql("", "media_items")
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|source| DbError::sqlite("prepare recent media items query", source))?;

        let rows = stmt
            .query_map(params![limit as i64], media_item_from_row)
            .map_err(|source| DbError::sqlite("query recent media items", source))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode recent media items", source))
    }

    pub fn list_media_items(&self) -> DbResult<Vec<MediaItemRecord>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "listing media items",
        })?;
        let sql = format!(
            "{} ORDER BY lower(COALESCE(title, source_path)), media_id",
            super::media_item_select_sql("", "media_items")
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|source| DbError::sqlite("prepare media items list query", source))?;

        let rows = stmt
            .query_map([], media_item_from_row)
            .map_err(|source| DbError::sqlite("query media items list", source))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode media items list", source))
    }

    pub fn library_summary_stats(&self) -> DbResult<LibrarySummaryStatsRecord> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading library summary stats",
        })?;
        conn.query_row(&library_summary_stats_sql(), [], |row| {
            let total_count = row.get::<_, i64>(0)? as u64;
            let total_size_bytes = row.get::<_, i64>(1)? as u64;
            let revision = row.get::<_, i64>(2)?;
            Ok(LibrarySummaryStatsRecord {
                total_count,
                total_size_bytes,
                revision: revision.to_string(),
            })
        })
        .map_err(|source| DbError::sqlite("read library summary stats", source))
    }

    fn library_track_snapshot_on(
        conn: &rusqlite::Connection,
        known: Option<&str>,
    ) -> DbResult<Option<(String, Vec<TrackFacts>)>> {
        let revision: i64 = conn
            .query_row(
                "SELECT revision FROM catalog_revision WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|source| DbError::sqlite("read library catalog revision", source))?;
        let revision = revision.to_string();
        if known == Some(revision.as_str()) {
            return Ok(None);
        }
        let tracks = Self::library_tracks_on(conn, None)?;
        Ok(Some((revision, tracks)))
    }

    pub(crate) fn library_tracks_snapshot(&self) -> DbResult<(String, Vec<TrackFacts>)> {
        let snapshot = {
            let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
                context: "reading library track snapshot",
            })?;
            let tx = conn
                .unchecked_transaction()
                .map_err(|source| DbError::sqlite("begin library track snapshot", source))?;
            Self::library_track_snapshot_on(&tx, None)?
        };
        snapshot.ok_or(DbError::Invariant("missing library catalog snapshot"))
    }

    pub(crate) fn library_catalog_snapshot_if_changed(
        &self,
        known: Option<&str>,
    ) -> DbResult<Option<LibraryCatalogSnapshot>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading library catalog",
        })?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|source| DbError::sqlite("begin library catalog read", source))?;
        let Some((revision, tracks)) = Self::library_track_snapshot_on(&tx, known)? else {
            return Ok(None);
        };
        let roots = Self::library_roots_on(&tx)?;
        Ok(Some(LibraryCatalogSnapshot {
            revision,
            tracks,
            roots,
        }))
    }

    fn library_tracks_on(
        conn: &rusqlite::Connection,
        page: Option<(i64, i64)>,
    ) -> DbResult<Vec<TrackFacts>> {
        let (limit, offset) = page.unwrap_or((-1, 0));
        let sql = library_track_rows_sql();
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|source| DbError::sqlite("prepare library track summaries query", source))?;

        let rows = stmt
            .query_map(params![limit, offset], library_track_facts_from_row)
            .map_err(|source| DbError::sqlite("query library track summaries", source))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode library track summaries", source))
    }

    fn library_page_summary_on(
        conn: &rusqlite::Connection,
        revision: i64,
    ) -> DbResult<LibraryPageSummaryCache> {
        let mut summary = SummaryAccumulator::default();
        let sql = library_page_summary_rows_sql();
        let mut statement = conn
            .prepare(&sql)
            .map_err(|source| DbError::sqlite("prepare library page summary query", source))?;
        let mut rows = statement
            .query([])
            .map_err(|source| DbError::sqlite("query library page summary", source))?;
        while let Some(row) = rows
            .next()
            .map_err(|source| DbError::sqlite("read library page summary row", source))?
        {
            let source_path: String = row
                .get(0)
                .map_err(|source| DbError::sqlite("decode library page path", source))?;
            let size_bytes: Option<i64> = row
                .get(1)
                .map_err(|source| DbError::sqlite("decode library page size", source))?;
            let asset_id: String = row
                .get(2)
                .map_err(|source| DbError::sqlite("decode library page asset id", source))?;
            summary.observe(&source_path, size_bytes.map(|value| value as u64), asset_id);
        }

        Ok(LibraryPageSummaryCache {
            catalog_revision: revision,
            summary: Arc::new(summary.finish(revision.to_string())),
        })
    }

    /// The revision, cached aggregate facts and ordered page share one read transaction.
    pub(crate) fn library_ordered_page(
        &self,
        start: usize,
        end: usize,
    ) -> DbResult<LibraryOrderedPage> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading library track view",
        })?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|source| DbError::sqlite("begin library track view read", source))?;
        let mut cache = self
            .library_summary_cache
            .lock()
            .map_err(|_| DbError::LockPoisoned {
                context: "reading library summary cache",
            })?;
        let revision: i64 = tx
            .query_row(
                "SELECT revision FROM catalog_revision WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|source| DbError::sqlite("read library page revision", source))?;
        let summary = match cache.as_ref() {
            Some(cached) if cached.catalog_revision == revision => Arc::clone(&cached.summary),
            _ => {
                let cached = Arc::new(Self::library_page_summary_on(&tx, revision)?);
                let summary = Arc::clone(&cached.summary);
                *cache = Some(cached);
                summary
            }
        };
        let limit = i64::try_from(end.saturating_sub(start)).unwrap_or(i64::MAX);
        let offset = i64::try_from(start).unwrap_or(i64::MAX);
        let tracks = Self::library_tracks_on(&tx, Some((limit, offset)))?;
        Ok(LibraryOrderedPage { summary, tracks })
    }

    pub fn library_track_detail(
        &self,
        track_key: i64,
    ) -> DbResult<Option<LibraryTrackDetailRecord>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading library track detail",
        })?;
        let sql = format!(
            "{} WHERE rowid = ?1 AND EXISTS (
            SELECT 1
            FROM library_root_memberships
            WHERE library_root_memberships.media_id = media_items.media_id
        ) LIMIT 1",
            super::media_item_select_sql("media_items.rowid AS track_key, ", "media_items")
        );
        conn.query_row(&sql, params![track_key], |row| {
            Ok(LibraryTrackDetailRecord {
                track_key: row.get("track_key")?,
                item: media_item_from_row(row)?,
            })
        })
        .optional()
        .map_err(|source| DbError::sqlite("read library track detail", source))
    }

    pub fn media_id_for_track_key(&self, track_key: i64) -> DbResult<Option<String>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading media id for library track",
        })?;
        conn.query_row(
            r#"
            SELECT media_id
            FROM media_items
            WHERE rowid = ?1
              AND EXISTS (
                  SELECT 1
                  FROM library_root_memberships
                  WHERE library_root_memberships.media_id = media_items.media_id
              )
            LIMIT 1
            "#,
            params![track_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|source| DbError::sqlite("read media id for library track", source))
    }

    pub fn source_paths_for_media_ids(
        &self,
        media_ids: &[String],
    ) -> DbResult<Vec<(String, String)>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading library source paths",
        })?;
        let mut path_by_media_id = HashMap::with_capacity(media_ids.len());
        for chunk in media_ids.chunks(500) {
            if chunk.is_empty() {
                continue;
            }
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT media_id, source_path FROM media_items WHERE media_id IN ({}) AND EXISTS (SELECT 1 FROM library_root_memberships WHERE library_root_memberships.media_id = media_items.media_id)",
                placeholders
            );
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|source| DbError::sqlite("prepare library media id lookup", source))?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|source| DbError::sqlite("query library media id lookup", source))?;
            for row in rows {
                let (media_id, source_path) = row
                    .map_err(|source| DbError::sqlite("decode library media id lookup", source))?;
                path_by_media_id.insert(media_id, source_path);
            }
        }
        Ok(media_ids
            .iter()
            .filter_map(|media_id| {
                path_by_media_id
                    .get(media_id)
                    .map(|source_path| (media_id.clone(), source_path.clone()))
            })
            .collect())
    }

    pub fn delete_media_items(&self, media_ids: &[String]) -> Result<u64, String> {
        Ok(self
            .delete_media_items_with_cleanup_report(media_ids)?
            .removed_media_count)
    }

    pub fn delete_media_items_with_cleanup_report(
        &self,
        media_ids: &[String],
    ) -> Result<super::LibraryCleanupReport, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start complete media delete transaction: {}", e))?;
        let targets = resolve_cleanup_targets_for_media_ids_tx(&tx, media_ids)?;
        let report = cleanup_media_targets_tx(&tx, &targets)?;

        tx.commit()
            .map_err(|e| format!("Failed to commit complete media delete transaction: {}", e))?;
        Ok(report)
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    use crate::application::library::catalog;

    #[test]
    fn library_query_preserves_sqlite_source_and_operation_context() {
        let db = AppDatabase::in_memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch("ALTER TABLE library_roots RENAME TO broken_library_roots")
            .unwrap();

        match catalog::catalog_if_changed(&db, None) {
            Err(DbError::Sqlite { context, source }) => {
                assert_eq!(context, "prepare library roots query");
                assert!(matches!(
                    source.as_ref(),
                    rusqlite::Error::SqliteFailure(_, _)
                ));
            }
            Err(other) => panic!("expected a source-preserving SQLite error, got {other:?}"),
            Ok(_) => panic!("catalog query succeeded without the library roots table"),
        }
    }

    #[test]
    fn library_query_classifies_poisoned_connection_lock() {
        let db = Arc::new(AppDatabase::in_memory().unwrap());
        let poisoned_db = Arc::clone(&db);
        let _ = std::thread::spawn(move || {
            let _conn = poisoned_db.conn.lock().unwrap();
            panic!("poison the database lock for the regression test");
        })
        .join();

        assert!(matches!(
            db.library_summary_stats(),
            Err(DbError::LockPoisoned {
                context: "reading library summary stats"
            })
        ));
    }

    #[test]
    fn catalog_revision_tracks_content_without_second_resolution_collisions() {
        let db = AppDatabase::in_memory().unwrap();
        let first = catalog::catalog_if_changed(&db, None).unwrap().unwrap();
        assert!(
            catalog::catalog_if_changed(&db, Some(&first.stats.revision))
                .unwrap()
                .is_none()
        );
        {
            let conn = db.conn.lock().unwrap();
            conn.execute_batch("INSERT INTO media_items(media_id, source_path, source_kind, title, added_at, updated_at) VALUES ('a','a.wav','local','before',1,1);
                INSERT INTO library_roots(source_path,source_kind,display_name,updated_at) VALUES ('music','local','Music',1);
                INSERT INTO library_root_memberships(root_id,media_id,created_at,updated_at) VALUES (1,'a',1,1);").unwrap();
        }
        let before = catalog::catalog_if_changed(&db, Some(&first.stats.revision))
            .unwrap()
            .unwrap();
        assert_eq!(before.tracks.len(), 1);
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE media_items SET title='after' WHERE media_id='a'",
                [],
            )
            .unwrap();
        let after = catalog::catalog_if_changed(&db, Some(&before.stats.revision))
            .unwrap()
            .unwrap();
        assert_eq!(after.tracks[0].title.as_deref(), Some("after"));
        assert_ne!(before.stats.revision, after.stats.revision);
        db.conn
            .lock()
            .unwrap()
            .execute("UPDATE media_items SET updated_at=2 WHERE media_id='a'", [])
            .unwrap();
        assert!(
            catalog::catalog_if_changed(&db, Some(&after.stats.revision))
                .unwrap()
                .is_none()
        );
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM library_root_memberships", [])
            .unwrap();
        let deleted = catalog::catalog_if_changed(&db, Some(&after.stats.revision))
            .unwrap()
            .unwrap();
        assert!(deleted.tracks.is_empty());
        assert_ne!(deleted.stats.revision, after.stats.revision);
        assert_eq!(
            db.library_summary_stats().unwrap().revision,
            deleted.stats.revision
        );
    }
}

#[cfg(test)]
mod library_query_baseline_tests {
    use super::*;
    use crate::{application::library::catalog, library_catalog::*};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    const TRACK_COUNT: usize = 100_000;
    const QUERY_SAMPLES: usize = 5;

    struct TempDatabaseFiles(PathBuf);

    impl Drop for TempDatabaseFiles {
        fn drop(&mut self) {
            let base = self.0.to_string_lossy();
            for path in [
                PathBuf::from(base.as_ref()),
                PathBuf::from(format!("{base}-wal")),
                PathBuf::from(format!("{base}-shm")),
            ] {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn elapsed_samples(mut operation: impl FnMut() -> Duration) -> Vec<Duration> {
        (0..QUERY_SAMPLES).map(|_| operation()).collect()
    }

    fn print_sample_summary(label: &str, samples: &[Duration]) {
        let mut elapsed_ms = samples
            .iter()
            .map(|duration| duration.as_secs_f64() * 1_000.0)
            .collect::<Vec<_>>();
        elapsed_ms.sort_by(f64::total_cmp);
        let median = elapsed_ms[elapsed_ms.len() / 2];
        let metric = if elapsed_ms.len() == 1 {
            "single_sample_ms"
        } else {
            "p50_ms"
        };
        println!(
            "{label}: samples={}, {metric}={median:.3}, min_ms={:.3}, max_ms={:.3}",
            elapsed_ms.len(),
            elapsed_ms[0],
            elapsed_ms[elapsed_ms.len() - 1],
        );
    }

    #[cfg(windows)]
    fn process_peak_working_set_bytes() -> Option<u64> {
        use std::mem::{size_of, zeroed};
        use windows_sys::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;

        // SAFETY: the counter buffer is zero-initialized and cb is set to its exact size.
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: GetCurrentProcess returns this process's pseudo-handle and counters is writable.
        let succeeded = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters,
                size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        };
        (succeeded != 0).then_some(counters.PeakWorkingSetSize as u64)
    }

    #[cfg(not(windows))]
    fn process_peak_working_set_bytes() -> Option<u64> {
        None
    }

    #[test]
    #[ignore = "manual 100k production-path baseline; run with --ignored --nocapture"]
    fn library_query_baseline_100k() {
        let temp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".tmp");
        fs::create_dir_all(&temp_dir).unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let database_path = temp_dir.join(format!(
            "library-query-baseline-{}-{nonce}.sqlite",
            std::process::id()
        ));
        let _cleanup = TempDatabaseFiles(database_path.clone());
        let db = AppDatabase::open(&database_path).unwrap();
        let root_id = db
            .upsert_library_root(
                None,
                "D:/benchmark-library",
                super::super::LibraryRootSourceKind::Local,
                "Benchmark",
                super::super::LibraryRootScanStatus::Completed,
            )
            .unwrap();

        {
            let mut conn = db.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            // Seed rows without replaying 200k catalog-revision trigger updates.
            tx.execute_batch(
                "DROP TRIGGER catalog_media_items_insert;
                 DROP TRIGGER catalog_library_root_memberships_insert;",
            )
            .unwrap();
            {
                let mut insert = tx
                    .prepare(
                        "INSERT INTO media_items (
                            media_id, source_path, source_kind, title, artist, album,
                            added_at, updated_at, size_bytes
                        ) VALUES (?1, ?2, 'local', ?3, ?4, ?5, 1, 1, 4096)",
                    )
                    .unwrap();
                for index in 0..TRACK_COUNT {
                    let media_id = format!("baseline-media-{index:06}");
                    let folder = index / 100;
                    let source_path =
                        format!("D:/benchmark-library/folder-{folder:04}/track-{index:06}.flac");
                    let title = if index % 100 == 0 {
                        format!("Needle {index:06}")
                    } else {
                        format!("Track {index:06}")
                    };
                    let artist = format!("Artist {:04}", index / 1_000);
                    let album = format!("Album {folder:04}");
                    insert
                        .execute(params![media_id, source_path, title, artist, album])
                        .unwrap();
                }
            }
            tx.execute(
                "INSERT INTO library_root_memberships (root_id, media_id, created_at, updated_at)
                 SELECT ?1, media_id, 1, 1 FROM media_items",
                params![root_id],
            )
            .unwrap();
            tx.execute_batch(
                "CREATE TRIGGER catalog_media_items_insert AFTER INSERT ON media_items
                 BEGIN UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1; END;
                 CREATE TRIGGER catalog_library_root_memberships_insert AFTER INSERT ON library_root_memberships
                 BEGIN UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1; END;",
            )
            .unwrap();
            tx.commit().unwrap();
        }

        println!("100k fixture seeded; starting query measurements");
        let visible_count: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM media_items
                 WHERE EXISTS (
                     SELECT 1 FROM library_root_memberships
                     WHERE library_root_memberships.media_id = media_items.media_id
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(visible_count, TRACK_COUNT as i64);

        let cold_page_started = Instant::now();
        let cold_page = catalog::view(
            &db,
            LibraryTrackViewQuery {
                queries: Vec::new(),
                folder_path: None,
                sort: LibraryTrackViewSort {
                    field: LibraryTrackViewSortField::Default,
                    order: LibraryTrackViewSortOrder::Default,
                },
                range: Some(LibraryTrackViewRange { start: 0, end: 100 }),
                include_media_ids: false,
            },
        )
        .unwrap();
        let cold_page_elapsed = cold_page_started.elapsed();
        assert_eq!(cold_page.library_total_count, TRACK_COUNT as u64);
        assert_eq!(cold_page.total_count, TRACK_COUNT as u64);
        assert_eq!(cold_page.rows.len(), 100);
        println!(
            "library_track_view/plain_page_cold: elapsed_ms={:.3}, total_count={}, returned_rows={}",
            cold_page_elapsed.as_secs_f64() * 1_000.0,
            cold_page.total_count,
            cold_page.rows.len(),
        );

        let plain_page_samples = elapsed_samples(|| {
            let started = Instant::now();
            let page = catalog::view(
                &db,
                LibraryTrackViewQuery {
                    queries: Vec::new(),
                    folder_path: None,
                    sort: LibraryTrackViewSort {
                        field: LibraryTrackViewSortField::Default,
                        order: LibraryTrackViewSortOrder::Default,
                    },
                    range: Some(LibraryTrackViewRange { start: 0, end: 100 }),
                    include_media_ids: false,
                },
            )
            .unwrap();
            let elapsed = started.elapsed();
            assert_eq!(page.total_count, TRACK_COUNT as u64);
            assert_eq!(page.rows.len(), 100);
            elapsed
        });
        print_sample_summary("library_track_view/plain_page_warm", &plain_page_samples);

        let search_view_samples = elapsed_samples(|| {
            let started = Instant::now();
            let view = catalog::view(
                &db,
                LibraryTrackViewQuery {
                    queries: vec!["needle".to_string()],
                    folder_path: None,
                    sort: LibraryTrackViewSort {
                        field: LibraryTrackViewSortField::Title,
                        order: LibraryTrackViewSortOrder::Asc,
                    },
                    range: Some(LibraryTrackViewRange { start: 0, end: 100 }),
                    include_media_ids: false,
                },
            )
            .unwrap();
            let elapsed = started.elapsed();
            assert_eq!(view.library_total_count, TRACK_COUNT as u64);
            assert_eq!(view.total_count, (TRACK_COUNT / 100) as u64);
            assert_eq!(view.rows.len(), 100);
            elapsed
        });
        print_sample_summary("library_track_view/search_needle", &search_view_samples);

        let group_samples = elapsed_samples(|| {
            let started = Instant::now();
            let groups = catalog::groups(
                &db,
                LibraryTrackGroupsQuery {
                    kind: LibraryTrackGroupKind::Artists,
                    queries: Vec::new(),
                    folder_path: None,
                    sort: LibraryTrackViewSort {
                        field: LibraryTrackViewSortField::Default,
                        order: LibraryTrackViewSortOrder::Default,
                    },
                    selected_group_key: Some("Artist 0000".to_string()),
                },
            )
            .unwrap();
            let elapsed = started.elapsed();
            assert_eq!(groups.library_total_count, TRACK_COUNT as u64);
            assert_eq!(groups.total_count, TRACK_COUNT as u64);
            assert_eq!(groups.groups.len(), TRACK_COUNT / 1_000);
            assert_eq!(groups.selected_group_key.as_deref(), Some("Artist 0000"));
            assert_eq!(groups.rows.len(), 1_000);
            elapsed
        });
        print_sample_summary("library_track_groups/artists", &group_samples);

        let snapshot_helper_samples = elapsed_samples(|| {
            let started = Instant::now();
            let (_, tracks) = db.library_tracks_snapshot().unwrap();
            let elapsed = started.elapsed();
            assert_eq!(tracks.len(), TRACK_COUNT);
            elapsed
        });
        print_sample_summary(
            "library_tracks_snapshot_helper_elapsed_upper_bound_for_mutex_hold_uncontended",
            &snapshot_helper_samples,
        );

        match process_peak_working_set_bytes() {
            Some(bytes) => println!(
                "process_peak_working_set_bytes_since_process_start={bytes} (Windows OS high-water mark; includes test harness and fixture)"
            ),
            None => println!("process_peak_working_set_bytes=unavailable on this target"),
        }
    }
}

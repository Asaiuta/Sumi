#[derive(Debug, thiserror::Error)]
pub(crate) enum DownloadStorageError {
    #[error(transparent)]
    Database(#[from] crate::app_database::DbError),
    #[error("The download queue is full")]
    QueueFull,
    #[error("Download history is full. Remove failed tasks you no longer need")]
    HistoryFull,
}

impl Filter {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Pending => "status IN ('queued','downloading','paused')",
            Self::Errors => "status IN ('failed','cancelled')",
            Self::Done => "status='done'",
        }
    }
}

use super::{AppDatabase, DbError};
use crate::download::{
    DownloadBatch, DownloadJob, DownloadPage, Enqueued, Filter, MAX_PENDING, Status,
    StoredDownloadFile,
};
use rusqlite::{OptionalExtension, params};

type DownloadResult<T> = Result<T, DownloadStorageError>;

pub(crate) struct StoredDownload {
    pub replaced_track: Option<crate::TrackId>,
}

fn sqlite(context: &'static str) -> impl FnOnce(rusqlite::Error) -> DownloadStorageError {
    move |source| DbError::sqlite(context, source).into()
}

fn stored_download_file_columns(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(crate::TrackId, String, String, String)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

fn decode_stored_download_file(
    row: rusqlite::Result<(crate::TrackId, String, String, String)>,
) -> DownloadResult<StoredDownloadFile> {
    let (track_id, path, quality, fingerprint) =
        row.map_err(sqlite("read downloaded file records"))?;
    let quality: crate::stream_quality::StreamQuality = serde_json::from_str(&quality)
        .map_err(|source| DbError::json("decode downloaded file quality", source))?;
    if !quality.matches_track(track_id) {
        return Err(DbError::Invariant("Downloaded file quality differs from its provider").into());
    }
    let fingerprint = serde_json::from_str(&fingerprint)
        .map_err(|source| DbError::json("decode downloaded file fingerprint", source))?;
    Ok(StoredDownloadFile {
        track_id,
        path: path.into(),
        quality,
        fingerprint,
    })
}

fn encode<T: serde::Serialize>(value: &T) -> DownloadResult<String> {
    Ok(serde_json::to_string(value)
        .map_err(|source| DbError::json("encode download state", source))?)
}

fn decode(text: String) -> DownloadResult<DownloadJob> {
    Ok(serde_json::from_str(&text)
        .map_err(|source| DbError::json("decode stored download state", source))?)
}

impl AppDatabase {
    /// Stored facts only; file ownership and quality policy belong to downloads.
    pub(crate) fn stored_download_files(
        &self,
        track: Option<crate::TrackId>,
    ) -> DownloadResult<Vec<StoredDownloadFile>> {
        let conn = self.read_snapshot("read downloaded file records")?;
        let sql = if track.is_some() {
            "SELECT track_id, path, quality, fingerprint FROM downloaded_files WHERE track_id=?1 ORDER BY path"
        } else {
            "SELECT track_id, path, quality, fingerprint FROM downloaded_files WHERE ?1 IS NULL ORDER BY track_id, path"
        };
        let mut query = conn
            .prepare(sql)
            .map_err(sqlite("read downloaded file records"))?;
        let rows = query
            .query_map(
                [track.map(|id| id.to_string())],
                stored_download_file_columns,
            )
            .map_err(sqlite("read downloaded file records"))?;
        rows.map(decode_stored_download_file).collect()
    }

    /// Visit bounded pages within one read snapshot. The callback runs while the reader is held.
    pub(crate) fn visit_stored_download_file_pages<E>(
        &self,
        limit: usize,
        mut visit: impl FnMut(Vec<StoredDownloadFile>) -> Result<(), E>,
    ) -> Result<(), E>
    where
        E: From<DownloadStorageError>,
    {
        if limit == 0 {
            return Ok(());
        }
        let conn = self
            .read_snapshot("reading downloaded file pages")
            .map_err(DownloadStorageError::from)
            .map_err(E::from)?;
        let page_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut after_path: Option<String> = None;
        loop {
            let sql = if after_path.is_some() {
                "SELECT track_id, path, quality, fingerprint FROM downloaded_files WHERE path>?1 ORDER BY path LIMIT ?2"
            } else {
                "SELECT track_id, path, quality, fingerprint FROM downloaded_files ORDER BY path LIMIT ?1"
            };
            let mut query = conn
                .prepare(sql)
                .map_err(sqlite("prepare downloaded file page"))
                .map_err(E::from)?;
            let rows = match after_path.as_deref() {
                Some(after_path) => query.query_map(
                    rusqlite::params![after_path, page_limit],
                    stored_download_file_columns,
                ),
                None => query.query_map([page_limit], stored_download_file_columns),
            }
            .map_err(sqlite("query downloaded file page"))
            .map_err(E::from)?;
            let page = rows
                .map(decode_stored_download_file)
                .collect::<DownloadResult<Vec<_>>>()
                .map_err(E::from)?;
            if page.is_empty() {
                break;
            }
            let next_after = page
                .last()
                .map(|record| record.path.to_string_lossy().into_owned());
            let is_last_page = page.len() < limit;
            visit(page)?;
            if is_last_page {
                break;
            }
            after_path = next_after;
        }
        Ok(())
    }

    pub(crate) fn download_publications(&self) -> DownloadResult<Vec<DownloadJob>> {
        let conn = self.read_snapshot("read download publications")?;
        let mut query = conn.prepare("SELECT payload FROM download_jobs WHERE json_type(payload, '$.publication') = 'object'").map_err(sqlite("read download publications"))?;
        let rows = query
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(sqlite("read download publications"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite("read download publications"))?;
        rows.into_iter().map(decode).collect()
    }

    #[cfg(test)]
    pub(crate) fn download_scan_roots(&self) -> DownloadResult<Vec<i64>> {
        let conn = self.read_snapshot("list download scan roots")?;
        let mut query = conn
            .prepare("SELECT root_id FROM download_scan_roots ORDER BY root_id")
            .map_err(sqlite("list download scan roots"))?;

        query
            .query_map([], |r| r.get(0))
            .map_err(sqlite("list download scan roots"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite("list download scan roots"))
    }

    /// Read one durable intent; the supervisor retains only one scan waiter.
    pub(crate) fn next_download_scan_root(
        &self,
        after: Option<i64>,
    ) -> DownloadResult<Option<i64>> {
        let conn = self.read_snapshot("next download scan root")?;
        conn.query_row(
            "SELECT root_id FROM download_scan_roots WHERE (?1 IS NULL OR root_id > ?1) ORDER BY root_id LIMIT 1",
            [after],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite("next download scan root"))
    }

    pub(crate) fn finish_download_scan(&self, id: i64) -> DownloadResult<()> {
        self.connection("finish download scan")?
            .execute("DELETE FROM download_scan_roots WHERE root_id=?1", [id])
            .map_err(sqlite("finish download scan"))?;
        Ok(())
    }

    pub(crate) fn invalidate_download_account(&self, user: Option<i64>) -> DownloadResult<()> {
        let mut conn = self.connection("invalidate download account")?;
        let tx = conn
            .transaction()
            .map_err(sqlite("invalidate download account"))?;
        let texts = {
            let mut query = tx.prepare("SELECT payload FROM download_jobs WHERE status IN ('queued','paused') AND user_id IS NOT ?1").map_err(sqlite("invalidate download account"))?;

            query
                .query_map([user], |r| r.get::<_, String>(0))
                .map_err(sqlite("invalidate download account"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite("invalidate download account"))?
        };
        for text in texts {
            let mut job = decode(text)?;
            if !job.invalidate_account(user) {
                continue;
            }
            tx.execute(
                "UPDATE download_jobs SET status=?2,payload=?3 WHERE id=?1",
                params![job.id, job.status.text(), encode(&job)?],
            )
            .map_err(sqlite("invalidate download account"))?;
        }
        tx.commit().map_err(sqlite("invalidate download account"))
    }

    pub(crate) fn insert_download_batch(&self, batch: DownloadBatch) -> DownloadResult<Enqueued> {
        let DownloadBatch {
            tracks,
            already_available,
            settings,
            user_id: user,
        } = batch;
        let mut conn = self.connection("enqueue downloads")?;
        let tx = conn.transaction().map_err(sqlite("enqueue downloads"))?;
        let pending: usize = tx.query_row("SELECT count(*) FROM download_jobs WHERE status IN ('queued','downloading','paused')", [], |r|r.get(0)).map_err(sqlite("enqueue downloads"))?;
        let mut result = Enqueued {
            added: 0,
            existing: already_available,
        };
        let failures: usize = tx
            .query_row(
                "SELECT count(*) FROM download_jobs WHERE status='failed'",
                [],
                |r| r.get(0),
            )
            .map_err(sqlite("enqueue downloads"))?;
        if failures >= 10000 {
            return Err(DownloadStorageError::HistoryFull);
        }
        for track in tracks {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM download_jobs WHERE track_id=?1 AND quality=?2 AND status IN ('queued','downloading','paused'))", params![track.track_id.to_string(), encode(&settings.quality)?], |r|r.get(0)).map_err(sqlite("enqueue downloads"))?;
            if exists {
                result.existing += 1;
                continue;
            }
            if pending + result.added >= MAX_PENDING {
                return Err(DownloadStorageError::QueueFull);
            }
            let mut job = DownloadJob::queued(track, settings.clone(), user);
            tx.execute("INSERT INTO download_jobs(track_id,quality,user_id,status,payload) VALUES(?1,?2,?3,'queued','')", params![job.track.track_id.to_string(),encode(&job.quality)?,job.user_id]).map_err(sqlite("enqueue downloads"))?;
            job.id = tx.last_insert_rowid();
            tx.execute(
                "UPDATE download_jobs SET payload=?2 WHERE id=?1",
                params![job.id, encode(&job)?],
            )
            .map_err(sqlite("enqueue downloads"))?;
            result.added += 1;
        }
        // Retain bounded history; removing history never removes downloaded files.
        // Failed jobs retain resumable parts and are removed only explicitly.
        tx.execute("DELETE FROM download_jobs WHERE status IN ('done','cancelled') AND id NOT IN (SELECT id FROM download_jobs WHERE status IN ('done','cancelled') ORDER BY id DESC LIMIT ?1)", [10000-failures]).map_err(sqlite("enqueue downloads"))?;
        tx.commit().map_err(sqlite("enqueue downloads"))?;
        Ok(result)
    }

    pub(crate) fn download_job(&self, id: i64) -> DownloadResult<Option<DownloadJob>> {
        let conn = self.read_snapshot("read download job")?;
        let text: Option<String> = conn
            .query_row("SELECT payload FROM download_jobs WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(sqlite("read download job"))?;
        text.map(decode).transpose()
    }

    pub(crate) fn download_page(
        &self,
        filter: Filter,
        offset: usize,
        limit: usize,
    ) -> DownloadResult<DownloadPage> {
        let conn = self.read_snapshot("read download page")?;
        let count = |predicate: &str| {
            conn.query_row(
                &format!("SELECT count(*) FROM download_jobs WHERE {predicate}"),
                [],
                |r| r.get::<_, usize>(0),
            )
            .map_err(sqlite("read download page"))
        };
        let total = count(filter.sql())?;
        let active = count(Filter::Pending.sql())?;
        let completed = count(Filter::Done.sql())?;
        let mut query=conn.prepare(&format!("SELECT payload FROM download_jobs WHERE {} ORDER BY CASE WHEN status='downloading' THEN 0 ELSE 1 END, id {} LIMIT ?1 OFFSET ?2",filter.sql(),if matches!(filter,Filter::Pending){"ASC"}else{"DESC"})).map_err(sqlite("read download page"))?;
        let texts = query
            .query_map(
                params![limit.clamp(1, 200), offset.min(i64::MAX as usize)],
                |r| r.get::<_, String>(0),
            )
            .map_err(sqlite("read download page"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite("read download page"))?;
        Ok(DownloadPage {
            jobs: texts.into_iter().map(decode).collect::<Result<_, _>>()?,
            total,
            active,
            completed,
        })
    }

    pub(crate) fn claim_download(&self, user: Option<i64>) -> DownloadResult<Option<DownloadJob>> {
        let mut conn = self.connection("claim download")?;
        let tx = conn.transaction().map_err(sqlite("claim download"))?;
        let texts = {
            let mut query = tx
                .prepare("SELECT payload FROM download_jobs WHERE status='queued' ORDER BY id")
                .map_err(sqlite("claim download"))?;

            query
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(sqlite("claim download"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite("claim download"))?
        };
        let mut claimed = None;
        for text in texts {
            let mut job = decode(text)?;
            if !job.invalidate_account(user) {
                if claimed.is_some() {
                    continue;
                }
                job.claim();
                claimed = Some(job.clone());
            }
            tx.execute(
                "UPDATE download_jobs SET status=?2,generation=?3,payload=?4 WHERE id=?1",
                params![job.id, job.status.text(), job.generation, encode(&job)?],
            )
            .map_err(sqlite("claim download"))?;
        }
        tx.commit().map_err(sqlite("claim download"))?;
        Ok(claimed)
    }

    pub(crate) fn store_download(
        &self,
        job: &DownloadJob,
    ) -> DownloadResult<Option<StoredDownload>> {
        let mut guard = self.connection("store download state")?;
        let conn = guard
            .transaction()
            .map_err(sqlite("store download state"))?;
        if job.status.active() {
            let active: bool = conn.query_row("SELECT status IN ('queued','downloading','paused') FROM download_jobs WHERE id=?1", [job.id], |r|r.get(0)).optional().map_err(sqlite("store download state"))?.unwrap_or(false);
            if !active {
                let count: usize = conn.query_row("SELECT count(*) FROM download_jobs WHERE status IN ('queued','downloading','paused')", [], |r|r.get(0)).map_err(sqlite("store download state"))?;
                if count >= MAX_PENDING {
                    return Err(DownloadStorageError::QueueFull);
                }
            }
        }
        let stored = conn
            .execute(
                "UPDATE download_jobs SET status=?2,payload=?3,user_id=?5 WHERE id=?1 AND generation=?4",
                params![job.id, job.status.text(), encode(job)?, job.generation, job.user_id],
            )
            .map_err(sqlite("store download state"))?
            == 1;
        if !stored {
            return Ok(None);
        }
        let mut replaced_track = None;
        if job.status == Status::Done {
            if let (Some(audio), Some(path)) = (job.owned_files.first(), &job.file_path) {
                let path = path.to_string_lossy();
                let track = job.track.track_id.to_string();
                let quality = job.actual_quality.ok_or(DbError::Invariant(
                    "Completed download has no resolved quality",
                ))?;
                replaced_track = conn
                    .query_row(
                        "SELECT track_id FROM downloaded_files WHERE path = ?1 AND track_id != ?2",
                        params![path, track],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(sqlite("read previous downloaded file owner"))?;
                conn.execute(
                    "INSERT INTO downloaded_files(path,track_id,quality,fingerprint) VALUES(?1,?2,?3,?4)
                     ON CONFLICT(path) DO UPDATE SET track_id=excluded.track_id,
                         quality=excluded.quality,fingerprint=excluded.fingerprint",
                    params![path, track, encode(&quality)?, encode(audio)?],
                ).map_err(sqlite("store download state"))?;
            }
            if let Some(root) = job.root_id {
                conn.execute(
                    "INSERT OR IGNORE INTO download_scan_roots(root_id) VALUES(?1)",
                    [root],
                )
                .map_err(sqlite("store download state"))?;
            }
        }
        conn.commit().map_err(sqlite("store download state"))?;
        Ok(Some(StoredDownload { replaced_track }))
    }

    pub(crate) fn recover_downloads(&self) -> DownloadResult<()> {
        let mut conn = self.connection("recover downloads")?;
        let tx = conn.transaction().map_err(sqlite("recover downloads"))?;
        let texts = {
            let mut q = tx
                .prepare("SELECT payload FROM download_jobs WHERE status='downloading'")
                .map_err(sqlite("recover downloads"))?;

            q.query_map([], |r| r.get::<_, String>(0))
                .map_err(sqlite("recover downloads"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite("recover downloads"))?
        };
        for text in texts {
            let mut job = decode(text)?;
            job.recover_interrupted();
            tx.execute(
                "UPDATE download_jobs SET status=?2,payload=?3 WHERE id=?1",
                params![job.id, job.status.text(), encode(&job)?],
            )
            .map_err(sqlite("recover downloads"))?;
        }
        tx.commit().map_err(sqlite("recover downloads"))
    }

    pub(crate) fn remove_download_record(&self, id: i64) -> DownloadResult<()> {
        let mut conn = self.connection("remove download record")?;
        let tx = conn
            .transaction()
            .map_err(sqlite("remove download record"))?;
        let payload: Option<String> = tx.query_row(
            "SELECT payload FROM download_jobs WHERE id=?1 AND status NOT IN ('queued','downloading')",
            [id], |r| r.get(0),
        ).optional().map_err(sqlite("remove download record"))?;
        if let Some(payload) = payload {
            let job = decode(payload)?;
            if let (Some(path), Some(audio)) = (job.file_path, job.owned_files.first()) {
                let fingerprint = encode(audio)?;
                tx.execute(
                    "DELETE FROM downloaded_files WHERE path=?1 AND track_id=?2 AND fingerprint=?3",
                    params![
                        path.to_string_lossy(),
                        job.track.track_id.to_string(),
                        fingerprint
                    ],
                )
                .map_err(sqlite("remove download record"))?;
                if let Some(root) = job.root_id {
                    tx.execute(
                        "INSERT OR IGNORE INTO download_scan_roots(root_id) VALUES(?1)",
                        [root],
                    )
                    .map_err(sqlite("remove download record"))?;
                }
            }
            tx.execute(
                "DELETE FROM download_jobs WHERE id=?1 AND status NOT IN ('queued','downloading')",
                [id],
            )
            .map_err(sqlite("remove download record"))?;
        }
        tx.commit().map_err(sqlite("remove download record"))
    }
    pub(crate) fn clear_completed_downloads(&self) -> DownloadResult<()> {
        self.connection("clear completed downloads")?
            .execute("DELETE FROM download_jobs WHERE status='done'", [])
            .map(|_| ())
            .map_err(sqlite("clear completed downloads"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::{DownloadSettings, DownloadTrack};

    fn track(id: u64) -> DownloadTrack {
        DownloadTrack {
            track_id: crate::TrackId::Ncm(id),
            title: format!("Song {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            cover_url: None,
            duration_secs: Some(12.),
            download_max_level: None,
            provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
        }
    }

    #[test]
    fn scan_cursor_preserves_durable_intents_and_full_list_contract() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-download-scan-cursor-{}",
            rand::random::<u64>()
        ));
        let path = directory.join("jobs.sqlite3");
        let database = AppDatabase::open(&path).unwrap();
        database
            .connection("seed download scan intents")
            .unwrap()
            .execute_batch("INSERT OR IGNORE INTO download_scan_roots(root_id) VALUES(1),(1),(2);")
            .unwrap();
        database.clear_completed_downloads().unwrap();
        drop(database);
        let database = AppDatabase::open(&path).unwrap();
        assert_eq!(database.download_scan_roots().unwrap(), vec![1, 2]);
        assert_eq!(database.next_download_scan_root(None).unwrap(), Some(1));
        assert_eq!(database.next_download_scan_root(Some(1)).unwrap(), Some(2));
        assert_eq!(database.next_download_scan_root(Some(2)).unwrap(), None);
        database.finish_download_scan(1).unwrap();
        drop(database);
        let database = AppDatabase::open(&path).unwrap();
        assert_eq!(database.download_scan_roots().unwrap(), vec![2]);
        drop(database);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn corrupt_download_payload_keeps_json_source_in_database_error() {
        let error = decode("{]".to_owned()).unwrap_err();
        match error {
            DownloadStorageError::Database(DbError::Json { context, source }) => {
                assert_eq!(context, "decode stored download state");
                assert!(source.is_syntax());
            }
            other => panic!("expected typed JSON storage error, got {other:?}"),
        }
    }

    #[test]
    fn queue_deduplication_recovery_account_binding_and_generation_fence() {
        let db = AppDatabase::in_memory().unwrap();
        let settings = DownloadSettings::default();
        let result = crate::application::downloads::enqueue_downloads(
            &db,
            vec![track(1), track(1), track(2), track(3)],
            settings,
            Some(10),
        )
        .unwrap();
        assert_eq!((result.added, result.existing), (3, 1));
        let running = db.claim_download(Some(10)).unwrap().unwrap();
        let mut paused = db
            .download_page(Filter::Pending, 0, 100)
            .unwrap()
            .jobs
            .into_iter()
            .find(|j| j.track.track_id == crate::TrackId::Ncm(2))
            .unwrap();
        paused.pause();
        db.store_download(&paused).unwrap();
        db.invalidate_download_account(Some(11)).unwrap();
        assert_eq!(
            db.download_job(running.id).unwrap().unwrap().status,
            Status::Downloading
        );
        let invalidated = db.download_page(Filter::Errors, 0, 100).unwrap();
        assert_eq!(invalidated.total, 2);
        assert!(invalidated.jobs.iter().all(|job| {
            job.status.error() == Some("The account changed. Retry with the current account")
        }));
        db.recover_downloads().unwrap();
        let resumed = db.claim_download(Some(10)).unwrap().unwrap();
        assert!(resumed.generation > running.generation);
        assert!(db.store_download(&running).unwrap().is_none());
        let mut done = resumed;
        done.complete();
        db.store_download(&done).unwrap();
        db.clear_completed_downloads().unwrap();
        assert!(db.download_job(done.id).unwrap().is_none());
    }

    #[test]
    fn anonymous_provider_downloads_ignore_ncm_account_binding() {
        let db = AppDatabase::in_memory().unwrap();
        let track = DownloadTrack {
            track_id: crate::TrackId::from_parts("qq", "001qvvgF38HVc4").unwrap(),
            title: "QQ track".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            cover_url: None,
            duration_secs: Some(12.),
            download_max_level: None,
            provider_metadata: crate::track_metadata::ProviderTrackMetadata::Qq {
                numeric_song_id: Some("42".into()),
                media_mid: Some("media".into()),
            },
        };
        crate::application::downloads::enqueue_downloads(
            &db,
            vec![track.clone()],
            DownloadSettings::default(),
            Some(10),
        )
        .unwrap();
        let queued = db
            .download_page(Filter::Pending, 0, 10)
            .unwrap()
            .jobs
            .remove(0);
        assert_eq!(queued.user_id, None);

        db.invalidate_download_account(None).unwrap();
        let claimed = db.claim_download(Some(10)).unwrap().unwrap();
        assert_eq!(claimed.track.track_id, track.track_id);
        assert_eq!(claimed.user_id, None);
    }

    #[test]
    fn invalid_batch_rolls_back_and_pause_survives_restart() {
        let db = AppDatabase::in_memory().unwrap();
        let mut bad = track(2);
        bad.title = "\0".into();
        assert!(
            crate::application::downloads::enqueue_downloads(
                &db,
                vec![track(1), bad],
                DownloadSettings::default(),
                None
            )
            .is_err()
        );
        assert_eq!(db.download_page(Filter::Pending, 0, 100).unwrap().total, 0);
        crate::application::downloads::enqueue_downloads(
            &db,
            vec![track(1)],
            DownloadSettings::default(),
            None,
        )
        .unwrap();
        let mut job = db.claim_download(None).unwrap().unwrap();
        job.pause();
        job.validator = Some("etag".into());
        db.store_download(&job).unwrap();
        db.recover_downloads().unwrap();
        let restored = db.download_job(job.id).unwrap().unwrap();
        assert_eq!(restored.status, Status::Paused);
        assert_eq!(restored.validator.as_deref(), Some("etag"));
        assert!(db.claim_download(None).unwrap().is_none());

        // Cancellation discards resume identity, whether it came from a worker
        // stop or an idle action. Retrying must not resurrect the old partial.
        let mut cancelled = restored;
        cancelled.received = 128;
        cancelled.total = Some(1024);
        cancelled.stopped(crate::download::StopIntent::Cancel);
        db.store_download(&cancelled).unwrap();
        let mut retried = db.download_job(cancelled.id).unwrap().unwrap();
        assert_eq!(retried.status, Status::Cancelled);
        assert_eq!(retried.received, 0);
        assert_eq!(retried.total, None);
        assert_eq!(retried.validator, None);
        assert!(!retried.retains_partial_file());
        retried.restart(None);
        db.store_download(&retried).unwrap();
        let retried = db.claim_download(None).unwrap().unwrap();
        assert!(retried.generation > cancelled.generation);
        assert_eq!(retried.validator, None);
    }
}

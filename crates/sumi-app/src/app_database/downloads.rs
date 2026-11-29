use super::AppDatabase;
use crate::application::downloads::{
    DownloadJob, DownloadPage, DownloadSettings, DownloadTrack, Enqueued, Filter, Status,
    MAX_BATCH, MAX_PENDING,
};
use rusqlite::{params, OptionalExtension};

fn encode(job: &DownloadJob) -> Result<String, String> {
    serde_json::to_string(job).map_err(|e| e.to_string())
}
fn decode(text: String) -> Result<DownloadJob, String> {
    serde_json::from_str(&text).map_err(|e| format!("Invalid stored download: {e}"))
}
fn file_matches(text: &str) -> bool {
    serde_json::from_str::<crate::application::downloads::OwnedFile>(text)
        .is_ok_and(|file| file.matches().unwrap_or(false))
}

impl AppDatabase {
    pub(crate) fn downloaded_file_for(
        &self,
        track: crate::TrackId,
        requested: &str,
    ) -> Result<Option<(std::path::PathBuf, String)>, String> {
        let rows = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let mut query = conn
                .prepare(
                    "SELECT path, quality, fingerprint FROM downloaded_files WHERE track_id=?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = query
                .query_map([track.to_string()], |r| {
                    Ok((
                        std::path::PathBuf::from(r.get::<_, String>(0)?),
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            rows
        };
        let requested = crate::application::online::quality::quality_rank(requested)
            .ok_or("Unknown quality")?;
        Ok(rows
            .into_iter()
            .filter(|(_, level, fingerprint)| {
                file_matches(fingerprint)
                    && crate::application::online::quality::quality_rank(level)
                        .is_some_and(|rank| rank <= requested)
            })
            .min_by_key(|(_, level, _)| crate::application::online::quality::quality_rank(level))
            .map(|(path, level, _)| (path, level)))
    }
    pub(crate) fn downloaded_files(
        &self,
    ) -> Result<Vec<(crate::TrackId, std::path::PathBuf, String)>, String> {
        let rows = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let mut query = conn
                .prepare("SELECT track_id, path, quality, fingerprint FROM downloaded_files ORDER BY track_id")
                .map_err(|e| e.to_string())?;
            let rows = query
                .query_map([], |r| {
                    Ok((
                        r.get::<_, crate::TrackId>(0)?,
                        std::path::PathBuf::from(r.get::<_, String>(1)?),
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            rows
        };
        Ok(rows
            .into_iter()
            .filter(|(_, _, _, fingerprint)| file_matches(fingerprint))
            .map(|(track, path, quality, _)| (track, path, quality))
            .collect())
    }

    pub(crate) fn download_publications(&self) -> Result<Vec<DownloadJob>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut query = conn.prepare("SELECT payload FROM download_jobs WHERE json_type(payload, '$.publication') = 'object'").map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        rows.into_iter().map(decode).collect()
    }

    pub(crate) fn download_scan_roots(&self) -> Result<Vec<i64>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut query = conn
            .prepare("SELECT root_id FROM download_scan_roots ORDER BY root_id")
            .map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string());
        rows
    }

    pub(crate) fn finish_download_scan(&self, id: i64) -> Result<(), String> {
        self.conn
            .lock()
            .map_err(|e| e.to_string())?
            .execute("DELETE FROM download_scan_roots WHERE root_id=?1", [id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(crate) fn invalidate_download_account(&self, user: Option<i64>) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let texts = {
            let mut query = tx.prepare("SELECT payload FROM download_jobs WHERE status IN ('queued','paused') AND user_id IS NOT ?1").map_err(|e| e.to_string())?;
            let rows = query
                .query_map([user], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            rows
        };
        for text in texts {
            let mut job = decode(text)?;
            if job.track.track_id.ncm().is_none() {
                continue;
            }
            job.status = Status::Failed;
            job.error = Some("账号已切换，请在当前账号下重试".into());
            tx.execute(
                "UPDATE download_jobs SET status='failed',payload=?2 WHERE id=?1",
                params![job.id, encode(&job)?],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub(crate) fn enqueue_downloads(
        &self,
        tracks: Vec<DownloadTrack>,
        settings: DownloadSettings,
        user: Option<i64>,
    ) -> Result<Enqueued, String> {
        if tracks.is_empty() || tracks.len() > MAX_BATCH {
            return Err("Download batch must contain 1–200 tracks".into());
        }
        settings.validate()?;
        for track in &tracks {
            track.validate()?;
        }
        let mut available = std::collections::HashSet::new();
        for track in &tracks {
            if self
                .downloaded_file_for(track.track_id, &settings.quality)?
                .is_some()
            {
                available.insert(track.track_id);
            }
        }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let pending: usize = tx.query_row("SELECT count(*) FROM download_jobs WHERE status IN ('queued','downloading','paused')", [], |r|r.get(0)).map_err(|e|e.to_string())?;
        let mut result = Enqueued::default();
        let failures: usize = tx
            .query_row(
                "SELECT count(*) FROM download_jobs WHERE status='failed'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if failures >= 10000 {
            return Err("下载历史已满，请删除不再需要的失败任务".into());
        }
        for track in tracks {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM download_jobs WHERE track_id=?1 AND quality=?2 AND status IN ('queued','downloading','paused'))", params![track.track_id.to_string(), settings.quality], |r|r.get(0)).map_err(|e|e.to_string())?;
            if exists || available.contains(&track.track_id) {
                result.existing += 1;
                continue;
            }
            let completed: Option<String> = tx.query_row("SELECT payload FROM download_jobs WHERE track_id=?1 AND quality=?2 AND status='done' ORDER BY id DESC LIMIT 1", params![track.track_id.to_string(), settings.quality], |r|r.get(0)).optional().map_err(|e|e.to_string())?;
            if completed
                .map(decode)
                .transpose()?
                .is_some_and(|job| job.file_path.is_some_and(|p| p.is_file()))
            {
                result.existing += 1;
                continue;
            }
            if pending + result.added >= MAX_PENDING {
                return Err("Download queue is full (1000 tasks)".into());
            }
            let user = track.track_id.ncm().and(user);
            let mut job = DownloadJob {
                id: 0,
                track,
                quality: settings.quality.clone(),
                actual_quality: None,
                status: Status::Queued,
                user_id: user,
                received: 0,
                total: None,
                file_path: None,
                error: None,
                warning: None,
                generation: 0,
                settings: settings.clone(),
                validator: None,
                extension: None,
                owned_files: vec![],
                root_id: None,
                publication: None,
            };
            tx.execute("INSERT INTO download_jobs(track_id,quality,user_id,status,payload) VALUES(?1,?2,?3,'queued','')", params![job.track.track_id.to_string(),job.quality,user]).map_err(|e|e.to_string())?;
            job.id = tx.last_insert_rowid();
            tx.execute(
                "UPDATE download_jobs SET payload=?2 WHERE id=?1",
                params![job.id, encode(&job)?],
            )
            .map_err(|e| e.to_string())?;
            result.added += 1;
        }
        // Retain bounded history; removing history never removes downloaded files.
        // Failed jobs retain resumable parts and are removed only explicitly.
        tx.execute("DELETE FROM download_jobs WHERE status IN ('done','cancelled') AND id NOT IN (SELECT id FROM download_jobs WHERE status IN ('done','cancelled') ORDER BY id DESC LIMIT ?1)", [10000-failures]).map_err(|e|e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(result)
    }

    pub(crate) fn download_job(&self, id: i64) -> Result<Option<DownloadJob>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let text: Option<String> = conn
            .query_row("SELECT payload FROM download_jobs WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        text.map(decode).transpose()
    }

    pub(crate) fn download_page(
        &self,
        filter: Filter,
        offset: usize,
        limit: usize,
    ) -> Result<DownloadPage, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let count = |predicate: &str| {
            conn.query_row(
                &format!("SELECT count(*) FROM download_jobs WHERE {predicate}"),
                [],
                |r| r.get::<_, usize>(0),
            )
            .map_err(|e| e.to_string())
        };
        let total = count(filter.sql())?;
        let active = count(Filter::Pending.sql())?;
        let completed = count(Filter::Done.sql())?;
        let mut query=conn.prepare(&format!("SELECT payload FROM download_jobs WHERE {} ORDER BY CASE WHEN status='downloading' THEN 0 ELSE 1 END, id {} LIMIT ?1 OFFSET ?2",filter.sql(),if matches!(filter,Filter::Pending){"ASC"}else{"DESC"})).map_err(|e|e.to_string())?;
        let texts = query
            .query_map(
                params![limit.clamp(1, 200), offset.min(i64::MAX as usize)],
                |r| r.get::<_, String>(0),
            )
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(DownloadPage {
            jobs: texts.into_iter().map(decode).collect::<Result<_, _>>()?,
            total,
            active,
            completed,
        })
    }

    pub(crate) fn claim_download(&self, user: Option<i64>) -> Result<Option<DownloadJob>, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let texts = {
            let mut query = tx
                .prepare("SELECT payload FROM download_jobs WHERE status='queued' ORDER BY id")
                .map_err(|e| e.to_string())?;
            let rows = query
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            rows
        };
        let mut claimed = None;
        for text in texts {
            let mut job = decode(text)?;
            if job.track.track_id.ncm().is_some() && job.user_id != user {
                job.status = Status::Failed;
                job.error = Some("账号已切换".into());
            } else if claimed.is_none() {
                job.status = Status::Downloading;
                job.generation += 1;
                claimed = Some(job.clone());
            } else {
                continue;
            }
            tx.execute(
                "UPDATE download_jobs SET status=?2,generation=?3,payload=?4 WHERE id=?1",
                params![job.id, job.status.text(), job.generation, encode(&job)?],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(claimed)
    }

    pub(crate) fn store_download(&self, job: &DownloadJob) -> Result<bool, String> {
        let mut guard = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = guard.transaction().map_err(|e| e.to_string())?;
        if job.status.active() {
            let active: bool = conn.query_row("SELECT status IN ('queued','downloading','paused') FROM download_jobs WHERE id=?1", [job.id], |r|r.get(0)).optional().map_err(|e|e.to_string())?.unwrap_or(false);
            if !active {
                let count: usize = conn.query_row("SELECT count(*) FROM download_jobs WHERE status IN ('queued','downloading','paused')", [], |r|r.get(0)).map_err(|e|e.to_string())?;
                if count >= MAX_PENDING {
                    return Err("下载队列已满".into());
                }
            }
        }
        let stored = conn
            .execute(
                "UPDATE download_jobs SET status=?2,payload=?3,user_id=?5 WHERE id=?1 AND generation=?4",
                params![job.id, job.status.text(), encode(job)?, job.generation, job.user_id],
            )
            .map_err(|e| e.to_string())?
            == 1;
        if stored && job.status == Status::Done {
            if let Some(audio) = job.owned_files.first() {
                if let Some(path) = &job.file_path {
                    let fingerprint = serde_json::to_string(audio).map_err(|e| e.to_string())?;
                    conn.execute("INSERT INTO downloaded_files(path,track_id,quality,fingerprint) VALUES(?1,?2,?3,?4) ON CONFLICT(path) DO UPDATE SET track_id=excluded.track_id,quality=excluded.quality,fingerprint=excluded.fingerprint",
                        params![path.to_string_lossy(), job.track.track_id.to_string(), job.actual_quality.as_ref().unwrap_or(&job.quality), fingerprint]).map_err(|e| e.to_string())?;
                }
            }
            if let Some(root) = job.root_id {
                conn.execute(
                    "INSERT OR IGNORE INTO download_scan_roots(root_id) VALUES(?1)",
                    [root],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        conn.commit().map_err(|e| e.to_string())?;
        Ok(stored)
    }

    pub(crate) fn recover_downloads(&self) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let texts = {
            let mut q = tx
                .prepare("SELECT payload FROM download_jobs WHERE status='downloading'")
                .map_err(|e| e.to_string())?;
            let rows = q
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            rows
        };
        for text in texts {
            let mut job = decode(text)?;
            job.status = Status::Queued;
            tx.execute(
                "UPDATE download_jobs SET status='queued',payload=?2 WHERE id=?1",
                params![job.id, encode(&job)?],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub(crate) fn remove_download_record(&self, id: i64) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let payload: Option<String> = tx.query_row(
            "SELECT payload FROM download_jobs WHERE id=?1 AND status NOT IN ('queued','downloading')",
            [id], |r| r.get(0),
        ).optional().map_err(|e| e.to_string())?;
        if let Some(payload) = payload {
            let job = decode(payload)?;
            if let (Some(path), Some(audio)) = (job.file_path, job.owned_files.first()) {
                let fingerprint = serde_json::to_string(audio).map_err(|e| e.to_string())?;
                tx.execute(
                    "DELETE FROM downloaded_files WHERE path=?1 AND track_id=?2 AND fingerprint=?3",
                    params![
                        path.to_string_lossy(),
                        job.track.track_id.to_string(),
                        fingerprint
                    ],
                )
                .map_err(|e| e.to_string())?;
                if let Some(root) = job.root_id {
                    tx.execute(
                        "INSERT OR IGNORE INTO download_scan_roots(root_id) VALUES(?1)",
                        [root],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
            tx.execute(
                "DELETE FROM download_jobs WHERE id=?1 AND status NOT IN ('queued','downloading')",
                [id],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }
    pub(crate) fn clear_completed_downloads(&self) -> Result<(), String> {
        self.conn
            .lock()
            .map_err(|e| e.to_string())?
            .execute("DELETE FROM download_jobs WHERE status='done'", [])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u64) -> DownloadTrack {
        DownloadTrack {
            track_id: crate::TrackId::Ncm(id),
            title: format!("Song {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            cover_url: None,
            duration_secs: Some(12.),
            download_max_level: None,
            provider_metadata: crate::application::catalog::ProviderTrackMetadata::Ncm,
        }
    }

    #[test]
    fn queue_deduplication_recovery_account_binding_and_generation_fence() {
        let db = AppDatabase::in_memory().unwrap();
        let settings = DownloadSettings::default();
        let result = db
            .enqueue_downloads(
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
        paused.status = Status::Paused;
        db.store_download(&paused).unwrap();
        db.invalidate_download_account(Some(11)).unwrap();
        assert_eq!(
            db.download_job(running.id).unwrap().unwrap().status,
            Status::Downloading
        );
        assert_eq!(db.download_page(Filter::Errors, 0, 100).unwrap().total, 2);
        db.recover_downloads().unwrap();
        let resumed = db.claim_download(Some(10)).unwrap().unwrap();
        assert!(resumed.generation > running.generation);
        assert!(!db.store_download(&running).unwrap());
        let mut done = resumed;
        done.status = Status::Done;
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
            provider_metadata: crate::application::catalog::ProviderTrackMetadata::Qq {
                numeric_song_id: Some("42".into()),
                media_mid: Some("media".into()),
            },
        };
        db.enqueue_downloads(vec![track.clone()], DownloadSettings::default(), Some(10))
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
        assert!(db
            .enqueue_downloads(vec![track(1), bad], DownloadSettings::default(), None)
            .is_err());
        assert_eq!(db.download_page(Filter::Pending, 0, 100).unwrap().total, 0);
        db.enqueue_downloads(vec![track(1)], DownloadSettings::default(), None)
            .unwrap();
        let mut job = db.claim_download(None).unwrap().unwrap();
        job.status = Status::Paused;
        job.validator = Some("etag".into());
        db.store_download(&job).unwrap();
        db.recover_downloads().unwrap();
        let restored = db.download_job(job.id).unwrap().unwrap();
        assert_eq!(restored.status, Status::Paused);
        assert_eq!(restored.validator.as_deref(), Some("etag"));
        assert!(db.claim_download(None).unwrap().is_none());
    }
}

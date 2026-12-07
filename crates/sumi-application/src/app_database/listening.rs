//! Persistent, measured listening time and homepage statistics.
use rusqlite::params;

use super::{AppDatabase, DbError, DbResult, ListeningSummary, ListeningTopTrack};

pub(crate) const MIN_LISTENING_MS: u64 = 5_000;

#[derive(Debug, thiserror::Error)]
pub enum ListeningError {
    #[error("playback session {playback_session_id} disappeared before listening began")]
    PlaybackSessionNotFound { playback_session_id: i64 },
    #[error("listening duration exceeds the database storage range")]
    DurationOutOfRange,
    #[error(transparent)]
    Database(#[from] DbError),
}

impl AppDatabase {
    pub fn begin_listening_session(
        &self,
        playback_session_id: i64,
        started_at: u64,
    ) -> Result<i64, ListeningError> {
        let conn = self.connection("beginning listening session")?;
        let inserted = conn
            .execute(
                "INSERT INTO listening_sessions (playback_session_id, media_id, started_at)
             SELECT session_id, media_id, ?2 FROM playback_sessions WHERE session_id = ?1",
                params![playback_session_id, started_at as i64],
            )
            .map_err(|source| DbError::sqlite("begin listening session", source))?;
        if inserted != 1 {
            return Err(ListeningError::PlaybackSessionNotFound {
                playback_session_id,
            });
        }
        Ok(conn.last_insert_rowid())
    }

    /// Monotonic/idempotent checkpoints cannot undo a later finalization.
    pub fn checkpoint_listening(
        &self,
        id: i64,
        listened_ms: u64,
        finalized: bool,
    ) -> Result<(), ListeningError> {
        let millis = i64::try_from(listened_ms).map_err(|_| ListeningError::DurationOutOfRange)?;
        let conn = self.connection("checkpointing listening session")?;
        conn.execute(
            "UPDATE listening_sessions SET listened_ms = MAX(listened_ms, ?2),
                finalized = MAX(finalized, ?3) WHERE id = ?1",
            params![id, millis, finalized],
        )
        .map_err(|source| DbError::sqlite("checkpoint listening session", source))?;
        Ok(())
    }

    pub fn listening_summary(&self, now: u64) -> DbResult<ListeningSummary> {
        let conn = self.read_snapshot("reading listening summary")?;
        conn.query_row(
            "WITH clock AS (
                SELECT date(?1, 'unixepoch', 'localtime') AS today
             ), calendar AS (
                SELECT today, date(today, '-' || ((CAST(strftime('%w', today) AS INTEGER) + 6) % 7) || ' days') AS week_start FROM clock
             ), plays AS (
                SELECT date(started_at, 'unixepoch', 'localtime') AS day, listened_ms
                FROM listening_sessions WHERE finalized = 1 AND listened_ms >= ?2 AND started_at <= ?1
             ), days AS (
                SELECT DISTINCT day FROM plays
             ), numbered AS (
                SELECT day, row_number() OVER (ORDER BY day DESC) - 1 AS distance FROM days
             )
             SELECT
                COALESCE(SUM(CASE WHEN day = today THEN listened_ms ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN day >= week_start THEN listened_ms ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN day >= date(week_start, '-7 days') AND day < week_start THEN listened_ms ELSE 0 END), 0),
                (SELECT COUNT(*) FROM numbered WHERE day = date((SELECT MAX(day) FROM days), '-' || distance || ' days')
                    AND (SELECT MAX(day) FROM days) >= date(today, '-1 day')),
                (SELECT COUNT(*) FROM local_track_likes l
                 JOIN media_items m ON m.media_id = l.media_id
                 WHERE m.source_kind = 'local'
                    AND l.added_at_epoch_secs IS NOT NULL
                    AND l.added_at_epoch_secs >= unixepoch(week_start, 'utc')
                    AND l.added_at_epoch_secs <= ?1
                )
             FROM calendar LEFT JOIN plays ON 1 = 1",
            params![now as i64, MIN_LISTENING_MS],
            |row| Ok(ListeningSummary {
                today_listened_ms: row.get(0)?,
                week_listened_ms: row.get(1)?,
                last_week_listened_ms: row.get(2)?,
                streak_days: row.get(3)?,
                week_favorite_adds: row.get(4)?,
            }),
        )
        .map_err(|source| DbError::sqlite("read listening summary", source))
    }

    pub fn top_listened_tracks(&self, limit: usize) -> DbResult<Vec<ListeningTopTrack>> {
        let conn = self.read_snapshot("reading top listened tracks")?;
        let mut statement = conn.prepare(
            "WITH plays AS (
                SELECT l.*, CASE WHEN n.track_id IS NOT NULL THEN n.provider || ':' || n.track_id ELSE l.media_id END AS identity
                FROM listening_sessions l LEFT JOIN online_track_sources n ON n.media_id = l.media_id
                JOIN media_items m ON m.media_id = l.media_id
                WHERE l.finalized = 1 AND l.listened_ms >= ?2
                    AND (m.source_kind = 'local' OR n.track_id IS NOT NULL)
             ), ranked AS (
                SELECT *, COUNT(*) OVER (PARTITION BY identity) AS play_count,
                    SUM(listened_ms) OVER (PARTITION BY identity) AS total_ms,
                    row_number() OVER (PARTITION BY identity ORDER BY started_at DESC, id DESC) AS rank
                FROM plays
             )
             SELECT r.media_id, n.provider || ':' || n.track_id, m.source_path, m.title, m.artist, m.album,
                m.duration_secs, m.external_artwork_url,
                EXISTS (SELECT 1 FROM cover_art_cache c WHERE c.media_id = r.media_id),
                r.play_count, r.total_ms, r.started_at
             FROM ranked r JOIN media_items m ON m.media_id = r.media_id
             LEFT JOIN online_track_sources n ON n.media_id = r.media_id
             WHERE r.rank = 1 ORDER BY r.play_count DESC, r.started_at DESC, r.id DESC LIMIT ?1"
        )
        .map_err(|source| DbError::sqlite("prepare top listening query", source))?;
        let tracks = statement
            .query_map(
                params![limit.clamp(1, 100) as i64, MIN_LISTENING_MS],
                |row| {
                    Ok(ListeningTopTrack {
                        media_id: row.get(0)?,
                        track_id: row.get(1)?,
                        source_path: row.get(2)?,
                        title: row.get(3)?,
                        artist: row.get(4)?,
                        album: row.get(5)?,
                        duration_secs: row.get(6)?,
                        external_artwork_url: row.get(7)?,
                        has_cover_art: row.get(8)?,
                        play_count: row.get(9)?,
                        listened_ms: row.get(10)?,
                        last_started_at_epoch_secs: row.get(11)?,
                    })
                },
            )
            .map_err(|source| DbError::sqlite("query top listening tracks", source))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode top listening tracks", source))?;
        Ok(tracks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::PlaybackRuntimeSnapshot;

    fn local_epoch(db: &AppDatabase, date: &str) -> u64 {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT CAST(strftime('%s', ?1, 'utc') AS INTEGER)",
                [date],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn session(db: &AppDatabase, path: &str, date: &str, millis: u64, done: bool) -> i64 {
        let playback = db
            .start_playback_session(
                path,
                "playing",
                &PlaybackRuntimeSnapshot {
                    position_secs: Some(3000.),
                    duration_secs: Some(4000.),
                    volume: Some(1.),
                    device_id: None,
                    exclusive_mode: false,
                },
            )
            .unwrap();
        let id = db
            .begin_listening_session(playback, local_epoch(db, date))
            .unwrap();
        db.checkpoint_listening(id, millis, done).unwrap();
        id
    }

    #[test]
    fn summary_uses_local_monday_boundaries_and_measured_completed_sessions() {
        let db = AppDatabase::in_memory().unwrap();
        session(&db, "D:/music/a.flac", "2026-11-09 00:00:00", 5000, true);
        session(&db, "D:/music/a.flac", "2026-11-08 23:59:59", 7000, true);
        session(&db, "D:/music/a.flac", "2026-11-07 12:00:00", 6000, true);
        session(&db, "D:/music/a.flac", "2026-11-05 12:00:00", 5000, true);
        session(&db, "D:/music/a.flac", "2026-11-09 10:00:00", 4999, true);
        session(&db, "D:/music/a.flac", "2026-11-09 11:00:00", 9000, false);
        let now = local_epoch(&db, "2026-11-09 12:00:00");
        let summary = db.listening_summary(now).unwrap();
        assert_eq!(summary.today_listened_ms, 5000);
        assert_eq!(summary.week_listened_ms, 5000);
        assert_eq!(summary.last_week_listened_ms, 18000);
        assert_eq!(summary.streak_days, 3);
        assert_eq!(summary.week_favorite_adds, 0);
        assert_eq!(
            db.listening_summary(local_epoch(&db, "2026-11-10 12:00:00"))
                .unwrap()
                .streak_days,
            3
        );
        assert_eq!(
            db.listening_summary(local_epoch(&db, "2026-11-11 12:00:00"))
                .unwrap()
                .streak_days,
            0
        );
    }

    #[test]
    fn summary_counts_only_dated_local_favorites_from_this_week() {
        let db = AppDatabase::in_memory().unwrap();
        let this_week = db.record_media_stub("D:/music/current.wav").unwrap();
        let last_week = db.record_media_stub("D:/music/previous.wav").unwrap();
        let legacy = db.record_media_stub("D:/music/legacy.wav").unwrap();
        let future = db.record_media_stub("D:/music/future.wav").unwrap();
        let now = local_epoch(&db, "2026-11-10 12:00:00");
        let monday = local_epoch(&db, "2026-11-09 00:00:00");
        let previous_week = local_epoch(&db, "2026-11-08 23:59:59");
        let future_time = local_epoch(&db, "2026-11-11 00:00:00");

        let conn = db.conn.lock().unwrap();
        for (index, (media_id, added_at)) in [
            (this_week.as_str(), Some(monday)),
            (last_week.as_str(), Some(previous_week)),
            (legacy.as_str(), None),
            (future.as_str(), Some(future_time)),
        ]
        .into_iter()
        .enumerate()
        {
            conn.execute(
                "INSERT INTO local_track_likes (media_id, liked_order, added_at_epoch_secs)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![media_id, index as i64, added_at],
            )
            .unwrap();
        }
        drop(conn);

        assert_eq!(db.listening_summary(now).unwrap().week_favorite_adds, 1);
    }

    #[test]
    fn top_tracks_count_sessions_and_checkpoint_replay_cannot_undo_finalization() {
        let db = AppDatabase::in_memory().unwrap();
        let id = session(&db, "D:/music/a.flac", "2026-11-09 10:00:00", 7000, true);
        db.checkpoint_listening(id, 5000, false).unwrap();
        session(&db, "D:/music/a.flac", "2026-11-09 11:00:00", 6000, true);
        session(&db, "D:/music/b.flac", "2026-11-09 12:00:00", 20000, true);
        session(&db, "D:/music/c.flac", "2026-11-09 13:00:00", 4999, true);
        session(
            &db,
            "https://example.invalid/stream",
            "2026-11-09 14:00:00",
            20000,
            true,
        );
        let tracks = db.top_listened_tracks(6).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].play_count, 2);
        assert_eq!(tracks[0].listened_ms, 13000);
        assert!(tracks[0].source_path.ends_with("a.flac"));
        db.clear_playback_history().unwrap();
        assert_eq!(db.top_listened_tracks(6).unwrap().len(), 2);
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM playback_sessions", [])
            .unwrap();
        assert!(db.top_listened_tracks(6).unwrap().is_empty());
    }

    #[test]
    fn startup_finalizes_only_checkpointed_time_and_empty_summary_is_zero() {
        let db = AppDatabase::in_memory().unwrap();
        assert_eq!(db.listening_summary(0).unwrap().week_listened_ms, 0);
        session(&db, "D:/music/a.flac", "2026-11-09 10:00:00", 6000, false);
        assert!(db.top_listened_tracks(6).unwrap().is_empty());
        db.gc_on_startup().unwrap();
        assert_eq!(db.top_listened_tracks(6).unwrap()[0].listened_ms, 6000);
    }

    #[test]
    fn listening_mutations_keep_validation_and_database_errors_typed() {
        let db = AppDatabase::in_memory().unwrap();
        assert!(matches!(
            db.begin_listening_session(42, 100),
            Err(ListeningError::PlaybackSessionNotFound {
                playback_session_id: 42
            })
        ));
        assert!(matches!(
            db.checkpoint_listening(1, u64::MAX, false),
            Err(ListeningError::DurationOutOfRange)
        ));

        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE listening_sessions")
            .unwrap();
        assert!(matches!(
            db.listening_summary(0),
            Err(DbError::Sqlite {
                context: "read listening summary",
                ..
            })
        ));
    }
}

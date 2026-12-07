//! Calendar and ranking views over the measured listening ledger.
use super::{
    AppDatabase, DbError, DbResult, ListeningActivity, ListeningDay, ListeningGroup, ListeningHour,
    MIN_LISTENING_MS,
};
use rusqlite::{Connection, params};

impl AppDatabase {
    pub fn listening_activity(&self, now: u64) -> DbResult<ListeningActivity> {
        let now = i64::try_from(now)
            .map_err(|_| DbError::Invariant("Statistics time is outside SQLite range"))?;
        let conn = self.read_snapshot("read listening activity")?;
        activity(&conn, now).map_err(|source| DbError::sqlite("read listening activity", source))
    }
}

fn activity(conn: &Connection, now: i64) -> rusqlite::Result<ListeningActivity> {
    let today = conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [now], |r| {
        r.get(0)
    })?;
    let daily = conn.prepare(
        "SELECT date(started_at, 'unixepoch', 'localtime') AS day, COUNT(*)
         FROM listening_sessions WHERE finalized = 1 AND listened_ms >= ?2
             AND started_at <= ?1
             AND date(started_at, 'unixepoch', 'localtime') >= date(?1, 'unixepoch', 'localtime', '-89 days')
         GROUP BY day ORDER BY day"
    )?.query_map(params![now, MIN_LISTENING_MS], |r| Ok(ListeningDay { day: r.get(0)?, play_count: r.get(1)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let hourly = conn.prepare(
        "SELECT CAST(strftime('%H', started_at, 'unixepoch', 'localtime') AS INTEGER) AS hour, COUNT(*)
         FROM listening_sessions WHERE finalized = 1 AND listened_ms >= ?2 AND started_at <= ?1
         GROUP BY hour ORDER BY hour"
    )?.query_map(params![now, MIN_LISTENING_MS], |r| Ok(ListeningHour { hour: r.get(0)?, play_count: r.get(1)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ListeningActivity {
        today,
        daily,
        hourly,
        albums: groups(conn, now, false)?,
        artists: groups(conn, now, true)?,
    })
}

fn groups(conn: &Connection, now: i64, artists: bool) -> rusqlite::Result<Vec<ListeningGroup>> {
    // Group before limiting. A prolific album must not disappear because each
    // of its songs falls outside a truncated top-song list.
    conn.prepare(
        "WITH plays AS (
            SELECT l.id, l.started_at, m.media_id, m.artist, m.source_kind,
                m.external_artwork_url,
                TRIM(CASE WHEN ?2 THEN m.artist ELSE m.album END) AS name
            FROM listening_sessions l JOIN media_items m ON m.media_id = l.media_id
            WHERE l.finalized = 1 AND l.listened_ms >= ?3 AND l.started_at <= ?1
                AND (m.source_kind = 'local' OR EXISTS (SELECT 1 FROM online_track_sources n WHERE n.media_id = m.media_id))
         ), ranked AS (
            SELECT *, COUNT(*) OVER (PARTITION BY name) AS plays,
                row_number() OVER (PARTITION BY name ORDER BY started_at DESC, id DESC) AS rank,
                first_value(NULLIF(TRIM(external_artwork_url), '')) OVER (
                    PARTITION BY name
                    ORDER BY CASE WHEN NULLIF(TRIM(external_artwork_url), '') IS NULL THEN 1 ELSE 0 END,
                        started_at DESC, id DESC
                ) AS group_artwork_url
            FROM plays WHERE name IS NOT NULL AND name <> ''
         ) SELECT name, artist, media_id, group_artwork_url, plays, source_kind = 'local'
           FROM ranked WHERE rank = 1 ORDER BY plays DESC, started_at DESC, id DESC LIMIT 10"
    )?.query_map(params![now, artists, MIN_LISTENING_MS], |r| Ok(ListeningGroup {
        name: r.get(0)?, artist: r.get(1)?, media_id: r.get(2)?,
        external_artwork_url: r.get(3)?, play_count: r.get(4)?, local: r.get(5)?,
    }))?.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::PlaybackRuntimeSnapshot;

    fn add(db: &AppDatabase, day: &str, path: &str, millis: u64, finalized: bool) {
        let time: u64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT unixepoch(?1, 'utc')", [day], |r| r.get(0))
            .unwrap();
        let session = db
            .start_playback_session(
                path,
                "playing",
                &PlaybackRuntimeSnapshot {
                    position_secs: Some(0.),
                    duration_secs: Some(200.),
                    volume: None,
                    device_id: None,
                    exclusive_mode: false,
                },
            )
            .unwrap();
        let row = db.begin_listening_session(session, time).unwrap();
        db.checkpoint_listening(row, millis, finalized).unwrap();
    }

    #[test]
    fn calendar_counts_finished_listens_with_inclusive_local_dates_and_excludes_future() {
        let db = AppDatabase::in_memory().unwrap();
        for (day, ms, done) in [
            ("2026-08-12 01:00:00", 5000, true),
            ("2026-08-11 01:00:00", 5000, true),
            ("2026-11-09 08:00:00", 4999, true),
            ("2026-11-09 09:00:00", 9000, false),
            ("2026-11-09 10:00:00", 6000, true),
            ("2026-11-10 10:00:00", 6000, true),
        ] {
            add(&db, day, "D:/Music/test.flac", ms, done);
        }
        let now = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT unixepoch('2026-11-09 23:00:00', 'utc')", [], |r| {
                r.get(0)
            })
            .unwrap();
        let result = db.listening_activity(now).unwrap();
        assert_eq!(result.today, "2026-11-09");
        assert_eq!(
            result
                .daily
                .iter()
                .map(|d| (d.day.as_str(), d.play_count))
                .collect::<Vec<_>>(),
            [("2026-08-12", 1), ("2026-11-09", 1)]
        );
        assert_eq!(
            result
                .hourly
                .iter()
                .map(|h| (h.hour, h.play_count))
                .collect::<Vec<_>>(),
            [(1, 2), (10, 1)]
        );
    }

    #[test]
    fn group_ranking_aggregates_all_songs_before_limiting() {
        let db = AppDatabase::in_memory().unwrap();
        for i in 0..12 {
            add(
                &db,
                "2026-11-09 10:00:00",
                &format!("D:/Music/{i}.flac"),
                5000,
                true,
            );
        }
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE media_items SET album = 'Album', artist = 'Artist'",
                [],
            )
            .unwrap();
        let groups = groups(&db.conn.lock().unwrap(), i64::MAX, false).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].play_count, 12);
        assert_eq!(groups[0].name, "Album");
        assert!(groups[0].local);
    }

    #[test]
    fn ranking_groups_return_the_representative_tracks_external_artwork() {
        let db = AppDatabase::in_memory().unwrap();
        for (path, id, title, cover, day) in [
            (
                "https://m701.music.126.net/old.mp3",
                41,
                "Older Song",
                "https://p1.music.126.net/old.jpg",
                "2026-11-09 10:00:00",
            ),
            (
                "https://m701.music.126.net/new.mp3",
                42,
                "Newer Song",
                "https://p1.music.126.net/new.jpg",
                "2026-11-09 11:00:00",
            ),
        ] {
            db.record_external_media_metadata(
                path,
                Some(title),
                Some("Artist"),
                Some("Album"),
                Some(180.),
                Some(cover),
            )
            .unwrap();
            db.record_online_track_source(path, crate::TrackId::Ncm(id), None)
                .unwrap();
            add(&db, day, path, 6000, true);
        }

        let now = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT unixepoch('2026-11-09 12:00:00', 'utc')", [], |r| {
                r.get(0)
            })
            .unwrap();
        let activity = db.listening_activity(now).unwrap();
        let top_tracks = db.top_listened_tracks(10).unwrap();

        assert_eq!(activity.albums.len(), 1);
        assert_eq!(
            activity.albums[0].media_id,
            crate::app_database::media_id_for_path("https://m701.music.126.net/new.mp3")
        );
        assert_eq!(
            activity.albums[0].external_artwork_url.as_deref(),
            Some("https://p1.music.126.net/new.jpg")
        );
        assert_eq!(activity.artists.len(), 1);
        assert_eq!(activity.artists[0].media_id, activity.albums[0].media_id);
        assert_eq!(
            activity.artists[0].external_artwork_url,
            activity.albums[0].external_artwork_url
        );
        assert_eq!(
            top_tracks[0].external_artwork_url.as_deref(),
            Some("https://p1.music.126.net/new.jpg")
        );
    }

    #[test]
    fn ranking_groups_use_the_latest_available_artwork_when_the_latest_track_has_none() {
        let db = AppDatabase::in_memory().unwrap();
        for (path, id, title, cover, day) in [
            (
                "https://m701.music.126.net/older.mp3",
                51,
                "Older Song",
                Some("https://p1.music.126.net/album.jpg"),
                "2026-11-09 10:00:00",
            ),
            (
                "https://m701.music.126.net/newer.mp3",
                52,
                "Newer Song",
                None,
                "2026-11-09 11:00:00",
            ),
        ] {
            db.record_external_media_metadata(
                path,
                Some(title),
                Some("Artist"),
                Some("Album"),
                Some(180.),
                cover,
            )
            .unwrap();
            db.record_online_track_source(path, crate::TrackId::Ncm(id), None)
                .unwrap();
            add(&db, day, path, 6000, true);
        }

        let now = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT unixepoch('2026-11-09 12:00:00', 'utc')", [], |r| {
                r.get(0)
            })
            .unwrap();
        let activity = db.listening_activity(now).unwrap();

        assert_eq!(
            activity.albums[0].media_id,
            crate::app_database::media_id_for_path("https://m701.music.126.net/newer.mp3")
        );
        assert_eq!(
            activity.albums[0].external_artwork_url.as_deref(),
            Some("https://p1.music.126.net/album.jpg")
        );
        assert_eq!(
            activity.artists[0].external_artwork_url.as_deref(),
            Some("https://p1.music.126.net/album.jpg")
        );
    }
}

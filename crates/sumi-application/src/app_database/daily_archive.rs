//! Account-scoped daily snapshots. The local calendar changes at 06:00.
use super::{AppDatabase, DbError, DbResult};
use rusqlite::{OptionalExtension, params};

const MAX_DAILY_ARCHIVE_BYTES: usize = 262_144;

#[derive(Debug, thiserror::Error)]
pub enum DailyArchiveError {
    #[error("daily recommendation history for {day} is missing or expired")]
    HistoryNotFound { day: String },
    #[error("daily recommendation data exceeds the 262144-byte storage limit")]
    PayloadTooLarge,
    #[error(transparent)]
    Database(#[from] DbError),
}

pub(crate) struct DailyArchive {
    pub today: String,
    pub day: String,
    pub days: Vec<String>,
    pub tracks: Option<String>,
}

impl AppDatabase {
    pub(crate) fn daily_archive(
        &self,
        user: u64,
        selected: Option<&str>,
        now: i64,
    ) -> Result<DailyArchive, DailyArchiveError> {
        let conn = self.read_snapshot("reading daily recommendation archive")?;
        let today: String = conn
            .query_row(
                "SELECT date(?1, 'unixepoch', 'localtime', '-6 hours')",
                [now],
                |row| row.get(0),
            )
            .map_err(|source| DbError::sqlite("read daily recommendation day", source))?;
        let mut statement = conn
            .prepare(
                "SELECT day FROM ncm_daily_archive
             WHERE user_id=?1 AND day BETWEEN date(?2, '-13 days') AND ?2
             ORDER BY day DESC LIMIT 14",
            )
            .map_err(|source| {
                DbError::sqlite("prepare daily recommendation archive list", source)
            })?;
        let days = statement
            .query_map(params![user, today], |row| row.get::<_, String>(0))
            .map_err(|source| DbError::sqlite("query daily recommendation archive list", source))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| {
                DbError::sqlite("decode daily recommendation archive list", source)
            })?;
        let day = selected.unwrap_or(&today).to_owned();
        if day != today && !days.contains(&day) {
            return Err(DailyArchiveError::HistoryNotFound { day });
        }
        let tracks = conn
            .query_row(
                "SELECT tracks_json FROM ncm_daily_archive WHERE user_id=?1 AND day=?2",
                params![user, day],
                |row| row.get(0),
            )
            .optional()
            .map_err(|source| DbError::sqlite("read daily recommendation archive", source))?;
        Ok(DailyArchive {
            today,
            day,
            days,
            tracks,
        })
    }

    pub(crate) fn save_daily_archive(
        &self,
        user: u64,
        day: &str,
        tracks: &str,
    ) -> Result<(), DailyArchiveError> {
        if tracks.len() > MAX_DAILY_ARCHIVE_BYTES {
            return Err(DailyArchiveError::PayloadTooLarge);
        }
        let mut writer = self.connection("saving daily recommendation archive")?;
        let conn = writer
            .transaction()
            .map_err(|source| DbError::sqlite("begin daily recommendation archive save", source))?;
        conn.execute(
            "INSERT INTO ncm_daily_archive(user_id, day, tracks_json) VALUES (?1,?2,?3)
             ON CONFLICT(user_id,day) DO UPDATE SET tracks_json=excluded.tracks_json",
            params![user, day, tracks],
        )
        .map_err(|source| DbError::sqlite("save daily recommendation archive", source))?;
        prune(&conn, day)?;
        conn.commit().map_err(|source| {
            DbError::sqlite("commit daily recommendation archive save", source)
        })?;
        Ok(())
    }

    pub(crate) fn prune_daily_archive(&self) -> DbResult<()> {
        let conn = self.connection("pruning daily recommendation archives")?;
        let day: String = conn
            .query_row("SELECT date('now', 'localtime', '-6 hours')", [], |row| {
                row.get(0)
            })
            .map_err(|source| DbError::sqlite("read daily recommendation day", source))?;
        prune(&conn, &day)
    }
}

fn prune(conn: &rusqlite::Connection, today: &str) -> DbResult<()> {
    conn.execute(
        "DELETE FROM ncm_daily_archive WHERE day < date(?1, '-13 days')",
        [today],
    )
    .map_err(|source| DbError::sqlite("prune daily recommendation archives", source))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::NcmAccountUpsert;

    #[test]
    fn six_am_rollover_retention_and_account_isolation() {
        let db = AppDatabase::in_memory().unwrap();
        for user in [7, 8] {
            db.upsert_ncm_account(&NcmAccountUpsert {
                user_id: user,
                cookie: "fixture".into(),
                nickname: None,
                avatar_url: None,
                vip_type: None,
                level: None,
                signin_at_ms: None,
            })
            .unwrap();
        }
        let instant = |local: &str| {
            db.conn
                .lock()
                .unwrap()
                .query_row("SELECT unixepoch(?1, 'utc')", [local], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        let before = instant("2026-11-19 05:59:59");
        let after = instant("2026-11-19 06:00:00");
        assert_eq!(
            db.daily_archive(7, None, before).unwrap().today,
            "2026-11-18"
        );
        db.save_daily_archive(7, "2026-11-18", "[]").unwrap();
        db.save_daily_archive(7, "2026-11-05", "[]").unwrap();
        db.save_daily_archive(7, "2026-11-06", "[]").unwrap();
        let today = db.daily_archive(7, None, after).unwrap();
        assert_eq!(today.today, "2026-11-19");
        assert!(today.tracks.is_none());
        assert_eq!(today.days, ["2026-11-18", "2026-11-06"]);
        assert!(db.daily_archive(8, None, after).unwrap().days.is_empty());
        assert!(matches!(
            db.daily_archive(7, Some("2026-11-05"), after),
            Err(DailyArchiveError::HistoryNotFound { day }) if day == "2026-11-05"
        ));
        assert_eq!(
            db.daily_archive(7, Some("2026-11-18"), after)
                .unwrap()
                .tracks
                .as_deref(),
            Some("[]")
        );
        assert!(matches!(
            db.save_daily_archive(7, "2026-11-19", &"x".repeat(MAX_DAILY_ARCHIVE_BYTES + 1)),
            Err(DailyArchiveError::PayloadTooLarge)
        ));
    }

    #[test]
    fn archive_write_preserves_database_failure_source() {
        let db = AppDatabase::in_memory().unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE ncm_daily_archive")
            .unwrap();

        let error = db.save_daily_archive(7, "2026-11-19", "[]").unwrap_err();
        assert!(matches!(
            error,
            DailyArchiveError::Database(crate::app_database::DbError::Sqlite {
                context: "save daily recommendation archive",
                ..
            })
        ));
    }
}

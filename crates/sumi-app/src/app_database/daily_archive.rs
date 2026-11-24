//! Account-scoped daily snapshots. The local calendar changes at 06:00.
use super::AppDatabase;
use rusqlite::{params, OptionalExtension};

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
    ) -> Result<DailyArchive, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let today: String = conn
            .query_row(
                "SELECT date(?1, 'unixepoch', 'localtime', '-6 hours')",
                [now],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM ncm_daily_archive WHERE day < date(?1, '-13 days')",
            [&today],
        )
        .map_err(|e| e.to_string())?;
        let mut statement = conn.prepare(
            "SELECT day FROM ncm_daily_archive WHERE user_id=?1 AND day<=?2 ORDER BY day DESC LIMIT 14",
        ).map_err(|e| e.to_string())?;
        let days = statement
            .query_map(params![user, today], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let day = selected.unwrap_or(&today).to_owned();
        if day != today && !days.contains(&day) {
            return Err("每日推荐历史不存在或已过期".into());
        }
        let tracks = conn
            .query_row(
                "SELECT tracks_json FROM ncm_daily_archive WHERE user_id=?1 AND day=?2",
                params![user, day],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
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
    ) -> Result<(), String> {
        if tracks.len() > 262144 {
            return Err("每日推荐数据超过存储上限".into());
        }
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO ncm_daily_archive(user_id, day, tracks_json) VALUES (?1,?2,?3)
             ON CONFLICT(user_id,day) DO UPDATE SET tracks_json=excluded.tracks_json",
            params![user, day, tracks],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(crate) fn prune_daily_archive(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM ncm_daily_archive WHERE day < date('now','localtime','-6 hours','-13 days')", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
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
        assert!(db.daily_archive(7, Some("2026-11-05"), after).is_err());
        assert_eq!(
            db.daily_archive(7, Some("2026-11-18"), after)
                .unwrap()
                .tracks
                .as_deref(),
            Some("[]")
        );
        assert!(db
            .save_daily_archive(7, "2026-11-19", &"x".repeat(262145))
            .is_err());
    }
}

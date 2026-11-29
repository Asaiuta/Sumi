use rusqlite::params;

use super::{now_epoch_secs_i64, AppDatabase};

impl AppDatabase {
    pub fn gc_on_startup(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let now = now_epoch_secs_i64();
        let history_cutoff = now - 30 * 24 * 3600;
        let task_cutoff = now - 30 * 24 * 3600;
        let stale_session_cutoff = now - 24 * 3600;

        // A previous process can leave a checkpoint behind. Keep only its
        // measured time; process downtime must never become listening time.
        conn.execute(
            "UPDATE listening_sessions SET finalized = 1 WHERE finalized = 0",
            [],
        )
        .map_err(|e| format!("Failed to finalize recovered listening sessions: {e}"))?;

        let removed_history = conn
            .execute(
                "DELETE FROM playback_history WHERE event_at < ?1",
                params![history_cutoff],
            )
            .map_err(|e| format!("Failed to GC old playback history: {}", e))?;
        if removed_history > 0 {
            log::info!(
                "GC removed {} old playback history entries",
                removed_history
            );
        }

        let removed_tasks = conn
            .execute(
                r#"
                DELETE FROM analysis_tasks
                WHERE updated_at < ?1
                  AND status IN ('success', 'error', 'canceled')
                "#,
                params![task_cutoff],
            )
            .map_err(|e| format!("Failed to GC terminal analysis tasks: {}", e))?;
        if removed_tasks > 0 {
            log::info!("GC removed {} terminal analysis tasks", removed_tasks);
        }

        let abandoned_sessions = conn
            .execute(
                r#"
                UPDATE playback_sessions
                SET status = 'abandoned',
                    ended_at = COALESCE(ended_at, updated_at),
                    updated_at = ?2
                WHERE ended_at IS NULL
                  AND started_at < ?1
                "#,
                params![stale_session_cutoff, now],
            )
            .map_err(|e| format!("Failed to mark stale playback sessions abandoned: {}", e))?;
        if abandoned_sessions > 0 {
            log::info!(
                "GC marked {} stale playback sessions abandoned",
                abandoned_sessions
            );
        }

        let removed_cover_art = conn
            .execute(
                r#"
                DELETE FROM cover_art_cache
                WHERE NOT EXISTS (
                    SELECT 1 FROM media_items
                    WHERE media_items.media_id = cover_art_cache.media_id
                )
                "#,
                [],
            )
            .map_err(|e| format!("Failed to GC orphaned cover art: {}", e))?;
        if removed_cover_art > 0 {
            log::info!(
                "GC removed {} orphaned cover art entries",
                removed_cover_art
            );
        }

        Ok(())
    }
}

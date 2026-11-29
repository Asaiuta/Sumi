use super::AppDatabase;
use rusqlite::{params, OptionalExtension};

impl AppDatabase {
    pub fn heartbeat_user(&self) -> Result<Option<u64>, String> {
        self.conn
            .lock()
            .map_err(|e| e.to_string())?
            .query_row(
                "SELECT heartbeat_user_id FROM playback_queue_state WHERE queue_key = 'active'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(|e| e.to_string())
    }

    pub fn set_heartbeat_user(&self, user: Option<u64>) -> Result<(), String> {
        self.conn
            .lock()
            .map_err(|e| e.to_string())?
            .execute(
                "INSERT INTO playback_queue_state (queue_key, updated_at, heartbeat_user_id)
             VALUES ('active', unixepoch(), ?1) ON CONFLICT(queue_key)
             DO UPDATE SET heartbeat_user_id = excluded.heartbeat_user_id",
                params![user],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// One transaction retires foreign online rows and their durable mode/cursor.
    /// Local and guest rows have no account owner and remain in the queue.
    pub fn reconcile_online_queue_account(&self, user: Option<u64>) -> Result<usize, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let removed = tx.execute(
            "DELETE FROM playback_queue_entries WHERE online_user_id IS NOT NULL AND online_user_id IS NOT ?1", params![user],
        ).map_err(|e| e.to_string())?;
        tx.execute("UPDATE playback_queue_state SET heartbeat_user_id = NULL WHERE heartbeat_user_id IS NOT ?1", params![user]).map_err(|e| e.to_string())?;
        tx.execute("UPDATE playback_queue_state SET current_entry_id = NULL, current_track_path = NULL
            WHERE current_entry_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM playback_queue_entries q WHERE q.entry_id = current_entry_id)", []).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::{OnlineQueueTrack, QueueEntryInput, QueuePlacement};

    fn online(id: u64, user: u64) -> QueueEntryInput {
        QueueEntryInput {
            source_path: String::new(),
            source_key: None,
            infer_source_key: false,
            online: Some(OnlineQueueTrack {
                track_id: crate::TrackId::Ncm(id),
                user_id: Some(user),
                provider_metadata_json: None,
                title: format!("Song {id}"),
                artist: "Artist".into(),
                album: "Album".into(),
                duration_secs: 123.,
                artwork_url: None,
            }),
        }
    }
    #[test]
    fn deferred_identities_preserve_metadata_deduplicate_next_and_bind_account() {
        let db = AppDatabase::in_memory().unwrap();
        db.replace_queue_entries_with_sources(
            "active",
            &[
                QueueEntryInput::new("local.wav"),
                online(11, 7),
                online(12, 7),
            ],
        )
        .unwrap();
        let rows = db.list_queue_entries("active").unwrap();
        assert!(rows[1].source_path.is_empty());
        assert!(rows[1].media_id.is_none());
        assert_eq!(rows[1].track_id, Some(crate::TrackId::Ncm(11)));
        assert_eq!(rows[1].title.as_deref(), Some("Song 11"));
        assert_eq!(rows[1].duration_secs, Some(123.));
        db.insert_or_move_queue_entries_next_with_sources(
            "active",
            &[online(11, 7), online(12, 7), online(13, 7)],
            false,
        )
        .unwrap();
        assert_eq!(db.list_queue_entries("active").unwrap().len(), 4);
        db.insert_queue_entries_with_sources("active", &[online(14, 8)], QueuePlacement::End)
            .unwrap();
        assert_eq!(db.reconcile_online_queue_account(Some(8)).unwrap(), 3);
        let rows = db.list_queue_entries("active").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].source_path, "local.wav");
        assert_eq!(rows[1].online_user_id, Some(8));
    }
    #[test]
    fn heartbeat_replacement_is_unshuffled_and_foreign_owner_cannot_restore() {
        let db = AppDatabase::in_memory().unwrap();
        db.replace_queue_entries_with_sources("active", &[online(1, 7), online(2, 7)])
            .unwrap();
        db.shuffle_entries("active").unwrap();
        db.replace_online_queue("active", &[online(3, 7), online(4, 7)], Some(7))
            .unwrap();
        assert_eq!(db.heartbeat_user().unwrap(), Some(7));
        assert!(!db.get_queue_snapshot().unwrap().unwrap().shuffle_enabled);
        assert!(db
            .list_queue_entries("active")
            .unwrap()
            .iter()
            .all(|entry| entry.shuffle_index.is_none()));
        db.reconcile_online_queue_account(Some(7)).unwrap();
        assert_eq!(db.heartbeat_user().unwrap(), Some(7));
        db.set_heartbeat_user(None).unwrap();
        assert_eq!(db.list_queue_entries("active").unwrap().len(), 2);
        db.set_heartbeat_user(Some(7)).unwrap();
        db.reconcile_online_queue_account(Some(8)).unwrap();
        assert!(db.heartbeat_user().unwrap().is_none());
        assert!(db.list_queue_entries("active").unwrap().is_empty());
        db.replace_online_queue("active", &[online(1, 7)], Some(7))
            .unwrap();
        db.replace_queue_entries("active", &["local.wav".into()])
            .unwrap();
        assert!(db.heartbeat_user().unwrap().is_none());
    }
}

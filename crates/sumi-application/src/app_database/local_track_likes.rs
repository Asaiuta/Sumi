use super::AppDatabase;
use rusqlite::{params, Connection, TransactionBehavior};

impl AppDatabase {
    pub fn local_liked_media_ids(&self) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        ordered_ids(&conn)
    }

    /// An explicit target makes retrying a failed HTTP response safe. Repeating
    /// `liked=true` preserves the original position in the collection.
    pub fn set_local_track_liked(
        &self,
        media_id: &str,
        liked: bool,
    ) -> Result<Option<Vec<String>>, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| format!("Failed to begin local like update: {e}"))?;
        let local: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_items WHERE media_id = ?1 AND source_kind = 'local')",
            [media_id], |row| row.get(0),
        ).map_err(|e| format!("Failed to identify liked local track: {e}"))?;
        if !local {
            return Ok(None);
        }
        if liked {
            tx.execute(
                "INSERT INTO local_track_likes (media_id, liked_order, added_at_epoch_secs)
                 SELECT ?1, COALESCE(MAX(liked_order), 0) + 1, unixepoch('now')
                 FROM local_track_likes WHERE true
                 ON CONFLICT(media_id) DO NOTHING",
                [media_id],
            )
            .map_err(|e| format!("Failed to like local track: {e}"))?;
        } else {
            tx.execute(
                "DELETE FROM local_track_likes WHERE media_id = ?1",
                [media_id],
            )
            .map_err(|e| format!("Failed to unlike local track: {e}"))?;
        }
        let ids = ordered_ids(&tx)?;
        tx.commit()
            .map_err(|e| format!("Failed to commit local like update: {e}"))?;
        Ok(Some(ids))
    }
}

fn ordered_ids(conn: &Connection) -> Result<Vec<String>, String> {
    let mut statement = conn
        .prepare(
            "SELECT l.media_id FROM local_track_likes l
         JOIN media_items m ON m.media_id = l.media_id
         WHERE m.source_kind = 'local' ORDER BY l.liked_order DESC, l.media_id",
        )
        .map_err(|e| format!("Failed to prepare local likes: {e}"))?;
    let rows = statement
        .query_map([], |row| row.get(0))
        .map_err(|e| format!("Failed to query local likes: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Failed to read local likes: {e}"));
    rows
}

pub(super) fn reconcile_local_likes(
    conn: &Connection,
    old_id: &str,
    canonical_id: &str,
) -> super::DbResult<()> {
    conn.execute(
        "INSERT INTO local_track_likes (media_id, liked_order, added_at_epoch_secs)
         SELECT ?2, liked_order, added_at_epoch_secs FROM local_track_likes WHERE media_id = ?1
         ON CONFLICT(media_id) DO UPDATE SET
            liked_order = MAX(liked_order, excluded.liked_order),
            added_at_epoch_secs = CASE
                WHEN added_at_epoch_secs IS NULL THEN excluded.added_at_epoch_secs
                WHEN excluded.added_at_epoch_secs IS NULL THEN added_at_epoch_secs
                ELSE MIN(added_at_epoch_secs, excluded.added_at_epoch_secs)
            END",
        params![old_id, canonical_id],
    )
    .map_err(|source| super::DbError::sqlite("reconcile local likes", source))?;
    conn.execute(
        "DELETE FROM local_track_likes WHERE media_id = ?1",
        [old_id],
    )
    .map_err(|source| super::DbError::sqlite("retire legacy local like", source))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn likes_are_ordered_idempotent_local_and_follow_identity_cleanup() {
        let db = AppDatabase::in_memory().unwrap();
        let a = db.record_media_stub("D:/Music/a.wav").unwrap();
        let b = db.record_media_stub("D:/Music/b.wav").unwrap();
        let remote = db.record_media_stub("https://example.test/a.flac").unwrap();
        assert_eq!(db.set_local_track_liked("missing", true).unwrap(), None);
        assert_eq!(db.set_local_track_liked(&remote, true).unwrap(), None);
        assert_eq!(
            db.set_local_track_liked(&a, true).unwrap(),
            Some(vec![a.clone()])
        );
        let first_added_at: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT added_at_epoch_secs FROM local_track_likes WHERE media_id = ?1",
                [&a],
                |row| row.get(0),
            )
            .unwrap();
        db.set_local_track_liked(&b, true).unwrap();
        assert_eq!(
            db.set_local_track_liked(&a, true).unwrap(),
            Some(vec![b.clone(), a.clone()])
        );
        let repeated_added_at: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT added_at_epoch_secs FROM local_track_likes WHERE media_id = ?1",
                [&a],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(repeated_added_at, first_added_at);
        db.set_local_track_liked(&a, false).unwrap();
        assert_eq!(
            db.set_local_track_liked(&a, true).unwrap(),
            Some(vec![a.clone(), b.clone()])
        );
        {
            let conn = db.conn.lock().unwrap();
            reconcile_local_likes(&conn, &a, &b).unwrap();
            assert_eq!(ordered_ids(&conn).unwrap(), vec![b.clone()]);
            conn.execute("DELETE FROM media_items WHERE media_id = ?1", [&b])
                .unwrap();
        }
        assert!(db.local_liked_media_ids().unwrap().is_empty());
    }
}

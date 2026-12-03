use super::{AppDatabase, DbError, DbResult};
use rusqlite::{params, Connection, TransactionBehavior};

impl AppDatabase {
    pub fn local_liked_media_ids(&self) -> DbResult<Vec<String>> {
        let conn = self.read_snapshot("read local liked tracks")?;
        ordered_ids(&conn)
    }

    /// An explicit target makes retrying a failed HTTP response safe. Repeating
    /// `liked=true` preserves the original position in the collection.
    pub fn set_local_track_liked(
        &self,
        media_id: &str,
        liked: bool,
    ) -> DbResult<Option<Vec<String>>> {
        let mut conn = self.connection("update local track like")?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| DbError::sqlite("begin local like update", source))?;
        let local: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM media_items WHERE media_id = ?1 AND source_kind = 'local')",
            [media_id], |row| row.get(0),
        ).map_err(|source| DbError::sqlite("identify liked local track", source))?;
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
            .map_err(|source| DbError::sqlite("like local track", source))?;
        } else {
            tx.execute(
                "DELETE FROM local_track_likes WHERE media_id = ?1",
                [media_id],
            )
            .map_err(|source| DbError::sqlite("unlike local track", source))?;
        }
        let ids = ordered_ids(&tx)?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit local like update", source))?;
        Ok(Some(ids))
    }
}

fn ordered_ids(conn: &Connection) -> DbResult<Vec<String>> {
    let mut statement = conn
        .prepare(
            "SELECT l.media_id FROM local_track_likes l
         JOIN media_items m ON m.media_id = l.media_id
         WHERE m.source_kind = 'local' ORDER BY l.liked_order DESC, l.media_id",
        )
        .map_err(|source| DbError::sqlite("prepare local likes", source))?;
    let rows = statement
        .query_map([], |row| row.get(0))
        .map_err(|source| DbError::sqlite("query local likes", source))?
        .collect::<Result<_, _>>()
        .map_err(|source| DbError::sqlite("read local likes", source));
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

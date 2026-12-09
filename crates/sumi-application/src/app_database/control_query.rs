//! Bounded, path-free local catalog projection for external controllers.
use super::{AppDatabase, DbError, DbResult, LibraryTrackDetailRecord};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum ControlQueryError {
    #[error("Search requires 1–200 characters and a limit of 1–100")]
    InvalidSearchBounds,
    #[error(transparent)]
    Database(#[from] DbError),
}

#[derive(Debug, serde::Serialize)]
pub struct ControlTrack {
    pub id: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlQueueEntry {
    entry_id: i64,
    track_id: Option<String>,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration_ms: Option<f64>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlQueuePage {
    current_entry_id: Option<i64>,
    shuffle_enabled: bool,
    total: u64,
    offset: u64,
    next_offset: Option<u64>,
    entries: Vec<ControlQueueEntry>,
}

impl AppDatabase {
    pub(crate) fn control_queue_page(
        &self,
        offset: Option<u64>,
        limit: u32,
    ) -> DbResult<ControlQueuePage> {
        let conn = self.read_snapshot("reading external queue context")?;
        let (current_entry_id, shuffle_enabled) = conn
            .query_row(
                "SELECT current_entry_id, shuffle_enabled FROM playback_queue_state WHERE queue_key = 'active'",
                [],
                |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()
            .map_err(|error| DbError::sqlite("read external queue cursor", error))?
            .unwrap_or_default();
        let order_column = if shuffle_enabled {
            "shuffle_index"
        } else {
            "position_index"
        };
        let total = conn
            .query_row(
                "SELECT count(*) FROM playback_queue_entries WHERE queue_id = 'active'",
                [],
                |row| row.get::<_, u64>(0),
            )
            .map_err(|error| DbError::sqlite("count external queue entries", error))?;
        let offset = match (offset, current_entry_id) {
            (Some(offset), _) => offset.min(total),
            (None, Some(current)) => conn
                .query_row(
                    &format!(
                        "SELECT count(*) FROM playback_queue_entries q
                         JOIN playback_queue_entries cursor
                           ON cursor.queue_id = q.queue_id AND cursor.entry_id = ?1
                         WHERE q.queue_id = 'active'
                           AND (q.{order_column}, q.entry_id) < (cursor.{order_column}, cursor.entry_id)"
                    ),
                    [current],
                    |row| row.get(0),
                )
                .map_err(|error| DbError::sqlite("locate external queue cursor", error))?,
            (None, None) => 0,
        };
        let mut stmt = conn
            .prepare(&format!(
                "SELECT q.entry_id, substr(COALESCE(m.title, q.online_title), 1, 128),
                        substr(COALESCE(m.artist, q.online_artist), 1, 128),
                        substr(COALESCE(m.album, q.online_album), 1, 128),
                        COALESCE(m.duration_secs, q.online_duration) * 1000.0,
                        m.rowid, CASE WHEN m.source_kind = 'local' AND EXISTS (
                            SELECT 1 FROM library_root_memberships
                            WHERE library_root_memberships.media_id = m.media_id
                        ) THEN m.media_id END
                 FROM playback_queue_entries q
                 LEFT JOIN media_items m ON m.media_id = q.media_id
                 WHERE q.queue_id = 'active'
                 ORDER BY q.{order_column}, q.entry_id LIMIT ?1 OFFSET ?2"
            ))
            .map_err(|error| DbError::sqlite("prepare external queue query", error))?;
        let entries = stmt
            .query_map(rusqlite::params![limit, offset], |row| {
                let key: Option<i64> = row.get(5)?;
                let media: Option<String> = row.get(6)?;
                Ok(ControlQueueEntry {
                    entry_id: row.get(0)?,
                    track_id: key.zip(media).map(|(key, media)| control_id(key, &media)),
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    duration_ms: row.get(4)?,
                })
            })
            .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
            .map_err(|error| DbError::sqlite("read external queue page", error))?;
        let end = offset + entries.len() as u64;
        Ok(ControlQueuePage {
            current_entry_id,
            shuffle_enabled,
            total,
            offset,
            next_offset: (end < total).then_some(end),
            entries,
        })
    }

    pub fn search_control_tracks(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ControlTrack>, ControlQueryError> {
        if query.trim().is_empty() || query.chars().count() > 200 || !(1..=100).contains(&limit) {
            return Err(ControlQueryError::InvalidSearchBounds);
        }
        let conn = self.read_snapshot("searching the bounded local catalog")?;
        let mut statement = conn
            .prepare_cached(
                "SELECT rowid, media_id, substr(title, 1, 128), substr(artist, 1, 128),
                    substr(album, 1, 128), duration_secs
             FROM media_items
             WHERE source_kind = 'local' AND EXISTS (
                 SELECT 1 FROM library_root_memberships AS membership
                 WHERE membership.media_id = media_items.media_id
             ) AND (instr(lower(COALESCE(title, '')), lower(?1)) > 0
                 OR instr(lower(COALESCE(artist, '')), lower(?1)) > 0
                 OR instr(lower(COALESCE(album, '')), lower(?1)) > 0)
             ORDER BY media_id LIMIT ?2",
            )
            .map_err(|error| DbError::sqlite("prepare bounded catalog search", error))?;
        let rows = statement
            .query_map(params![query.trim(), limit as i64], |row| {
                Ok(ControlTrack {
                    id: control_id(row.get(0)?, &row.get::<_, String>(1)?),
                    title: row.get(2)?,
                    artist: row.get(3)?,
                    album: row.get(4)?,
                    duration_secs: row.get(5)?,
                })
            })
            .map_err(|error| DbError::sqlite("search local catalog", error))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| DbError::sqlite("decode local catalog search", error).into())
    }

    pub(crate) fn resolve_control_track(&self, id: &str) -> DbResult<Option<String>> {
        let Some(key) = control_key(id) else {
            return Ok(None);
        };
        let conn = self.read_snapshot("resolving a bounded local catalog identity")?;
        let media: Option<String> = conn
            .query_row(
                "SELECT media_id FROM media_items WHERE rowid = ?1
             AND source_kind = 'local' AND EXISTS(SELECT 1 FROM library_root_memberships
             WHERE library_root_memberships.media_id = media_items.media_id)",
                [key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| DbError::sqlite("resolve local catalog identity", error))?;
        Ok(media.filter(|media| control_id(key, media) == id))
    }

    pub(crate) fn control_track_details(
        &self,
        id: &str,
    ) -> DbResult<Option<LibraryTrackDetailRecord>> {
        let Some(key) = control_key(id) else {
            return Ok(None);
        };
        Ok(self.library_track_detail(key)?.filter(|track| {
            track.item.source_kind == "local" && control_id(key, &track.item.media_id) == id
        }))
    }
}

fn control_key(id: &str) -> Option<i64> {
    let (key, digest) = id.strip_prefix("local:")?.split_once(':')?;
    let key: i64 = key.parse().ok()?;
    (key > 0 && digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit())).then_some(key)
}

fn control_id(key: i64, media: &str) -> String {
    // The internal media ID is a normalized path, not an opaque external ID.
    // The digest rejects stale rowids reused by SQLite after deletion.
    format!("local:{key}:{:x}", Sha256::digest(media.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_is_bounded_path_free_and_rejects_reused_identity() {
        let directory =
            std::env::temp_dir().join(format!("sumi-control-query-{}", rand::random::<u64>()));
        let db = AppDatabase::open(directory.join("test.db")).unwrap();
        {
            let mut conn = db.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            tx.execute("INSERT INTO library_roots(root_id, source_path, source_kind, display_name, updated_at) VALUES(1, 'private', 'local', 'Fixture', 0)", []).unwrap();
            for i in 1..=1000 {
                let id = format!("c:/private/music/{i}.wav");
                tx.execute("INSERT INTO media_items(rowid, media_id, source_path, source_kind, title, artist, added_at, updated_at) VALUES(?1, ?2, ?2, 'local', ?3, 'Fixture', 0, 0)", params![i, id, format!("Song % {}", "曲".repeat(500))]).unwrap();
                tx.execute(
                    "INSERT INTO library_root_memberships VALUES(1, ?1, 0, 0)",
                    [&id],
                )
                .unwrap();
            }
            tx.execute("INSERT INTO media_items(media_id, source_path, source_kind, title, added_at, updated_at) VALUES('outside', 'outside', 'local', 'Song', 0, 0)", []).unwrap();
            tx.commit().unwrap();
        }
        let rows = db.search_control_tracks("SONG %", 3).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(
            rows.iter()
                .all(|row| row.title.as_ref().unwrap().chars().count() == 128)
        );
        assert!(!serde_json::to_string(&rows).unwrap().contains("private"));
        assert!(db.search_control_tracks("", 10).is_err());
        assert!(db.search_control_tracks("Song", 101).is_err());
        let id = rows[0].id.clone();
        let media = db.resolve_control_track(&id).unwrap().unwrap();
        assert_eq!(db.resolve_control_track(&media).unwrap(), None);
        let key: i64 = id.split(':').nth(1).unwrap().parse().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            conn.execute("DELETE FROM media_items WHERE rowid = ?1", [key])
                .unwrap();
            conn.execute("INSERT INTO media_items(rowid, media_id, source_path, source_kind, title, added_at, updated_at) VALUES(?1, 'replacement', 'replacement', 'local', 'Song', 0, 0)", [key]).unwrap();
            conn.execute(
                "INSERT INTO library_root_memberships VALUES(1, 'replacement', 0, 0)",
                [],
            )
            .unwrap();
        }
        assert!(db.resolve_control_track(&id).unwrap().is_none());
        drop(db);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

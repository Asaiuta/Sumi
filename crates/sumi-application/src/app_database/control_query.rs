//! Bounded, path-free local catalog projection for external controllers.
use super::{AppDatabase, DbError, DbResult};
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

impl AppDatabase {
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
        let Some((key, digest)) = id.strip_prefix("local:").and_then(|s| s.split_once(':')) else {
            return Ok(None);
        };
        let Ok(key) = key.parse::<i64>() else {
            return Ok(None);
        };
        if key <= 0 || digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Ok(None);
        }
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

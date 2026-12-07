use rusqlite::{OptionalExtension, params};

use crate::webdav::WebDavConfig;

use super::{
    AppDatabase, DbError, DbResult, LibraryRootSourceKind, StoredWebDavSource, WebDavSourceRecord,
    bool_to_sqlite,
    credentials::{open_text, seal_text},
    media_id_for_path, now_epoch_secs_i64,
};

pub(super) fn webdav_source_keys_for_media_path_tx(
    conn: &rusqlite::Connection,
    source_path: &str,
) -> DbResult<Vec<String>> {
    let media_id = media_id_for_path(source_path);
    let mut stmt = conn
        .prepare(
            r#"
            SELECT DISTINCT library_roots.source_key
            FROM media_items
            JOIN library_root_memberships
              ON library_root_memberships.media_id = media_items.media_id
            JOIN library_roots
              ON library_roots.root_id = library_root_memberships.root_id
            WHERE (media_items.media_id = ?1 OR media_items.source_path = ?2)
              AND library_roots.source_kind = ?3
              AND library_roots.source_key IS NOT NULL
              AND NOT EXISTS (
                  SELECT 1
                  FROM online_track_sources
                  WHERE online_track_sources.media_id = media_items.media_id
              )
            ORDER BY library_roots.source_key ASC
            "#,
        )
        .map_err(|error| DbError::sqlite("prepare media WebDAV ownership query", error))?;
    let rows = stmt
        .query_map(
            params![
                media_id,
                source_path,
                LibraryRootSourceKind::WebDav.as_db_str(),
            ],
            |row| row.get::<_, String>(0),
        )
        .map_err(|error| DbError::sqlite("query media WebDAV ownership", error))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| DbError::sqlite("decode media WebDAV ownership", error))
}

fn webdav_source_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WebDavSourceRecord> {
    Ok(WebDavSourceRecord {
        source_key: row.get(0)?,
        display_name: row.get(1)?,
        base_url: row.get(2)?,
        username: row.get(3)?,
        is_default: row.get::<_, i64>(4)? != 0,
        created_at_epoch_secs: row.get::<_, i64>(5)? as u64,
        updated_at_epoch_secs: row.get::<_, i64>(6)? as u64,
    })
}

fn webdav_config_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WebDavConfig> {
    Ok(WebDavConfig {
        base_url: row.get(0)?,
        username: row.get(1)?,
        password: read_password(row, 2)?,
    })
}

fn read_password(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Option<String>> {
    row.get::<_, Option<Vec<u8>>>(column)?
        .map(|ciphertext| {
            open_text(&ciphertext).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    column,
                    rusqlite::types::Type::Blob,
                    Box::new(error),
                )
            })
        })
        .transpose()
}

impl AppDatabase {
    pub fn webdav_source_keys_for_media_path(&self, source_path: &str) -> DbResult<Vec<String>> {
        let conn = self.read_snapshot("reading media WebDAV ownership")?;
        webdav_source_keys_for_media_path_tx(&conn, source_path)
    }

    pub fn load_primary_webdav_source(&self) -> DbResult<Option<WebDavConfig>> {
        let conn = self.read_snapshot("loading primary WebDAV source")?;
        conn.query_row(
            r#"
            SELECT base_url, username, password_ciphertext
            FROM webdav_sources
            WHERE is_default = 1
            ORDER BY updated_at DESC
            LIMIT 1
            "#,
            [],
            webdav_config_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("load primary WebDAV source", source))
    }

    pub fn save_primary_webdav_source(&self, config: &WebDavConfig) -> DbResult<()> {
        self.upsert_webdav_source("primary", "Primary WebDAV", config, true)
    }

    pub fn list_webdav_sources(&self) -> DbResult<Vec<WebDavSourceRecord>> {
        let conn = self.read_snapshot("listing WebDAV sources")?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT source_key, display_name, base_url, username, is_default, created_at, updated_at
                FROM webdav_sources
                ORDER BY is_default DESC, updated_at DESC, source_key ASC
                "#,
            )
            .map_err(|source| DbError::sqlite("prepare WebDAV sources query", source))?;

        let rows = stmt
            .query_map([], webdav_source_from_row)
            .map_err(|source| DbError::sqlite("query WebDAV sources", source))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode WebDAV sources", source))
    }

    pub fn get_webdav_source(&self, source_key: &str) -> DbResult<Option<WebDavSourceRecord>> {
        let conn = self.read_snapshot("reading WebDAV source")?;
        conn.query_row(
            r#"
            SELECT source_key, display_name, base_url, username, is_default, created_at, updated_at
            FROM webdav_sources
            WHERE source_key = ?1
            "#,
            params![source_key],
            webdav_source_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read WebDAV source", source))
    }

    pub fn load_webdav_source_config(
        &self,
        source_key: &str,
    ) -> DbResult<Option<StoredWebDavSource>> {
        let conn = self.read_snapshot("loading WebDAV source config")?;
        conn.query_row(
            r#"
            SELECT source_key, display_name, base_url, username, password_ciphertext, is_default, created_at, updated_at
            FROM webdav_sources
            WHERE source_key = ?1
            "#,
            params![source_key],
            |row| {
                Ok(StoredWebDavSource {
                    source_key: row.get(0)?,
                    display_name: row.get(1)?,
                    config: WebDavConfig {
                        base_url: row.get(2)?,
                        username: row.get(3)?,
                        password: read_password(row, 4)?,
                    },
                    is_default: row.get::<_, i64>(5)? != 0,
                    created_at_epoch_secs: row.get::<_, i64>(6)? as u64,
                    updated_at_epoch_secs: row.get::<_, i64>(7)? as u64,
                })
            },
        )
        .optional()
        .map_err(|source| DbError::sqlite("load WebDAV source config", source))
    }

    pub fn upsert_webdav_source(
        &self,
        source_key: &str,
        display_name: &str,
        config: &WebDavConfig,
        make_default: bool,
    ) -> DbResult<()> {
        let password_ciphertext = config.password.as_deref().map(seal_text).transpose()?;
        let mut conn = self.connection("upserting WebDAV source")?;
        let tx = conn
            .transaction()
            .map_err(|source| DbError::sqlite("begin WebDAV source upsert", source))?;
        let now = now_epoch_secs_i64();

        if make_default {
            tx.execute(
                "UPDATE webdav_sources SET is_default = 0 WHERE is_default = 1",
                [],
            )
            .map_err(|source| DbError::sqlite("clear default WebDAV source", source))?;
        }

        tx.execute(
            r#"
            INSERT INTO webdav_sources
                (source_key, display_name, base_url, username, password_ciphertext, is_default, created_at, updated_at)
            VALUES
                (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
            ON CONFLICT(source_key) DO UPDATE SET
                display_name = excluded.display_name,
                base_url = excluded.base_url,
                username = excluded.username,
                password_ciphertext = excluded.password_ciphertext,
                is_default = MAX(webdav_sources.is_default, excluded.is_default),
                updated_at = excluded.updated_at
            "#,
            params![
                source_key,
                display_name,
                config.base_url,
                config.username,
                password_ciphertext,
                bool_to_sqlite(make_default),
                now
            ],
        )
        .map_err(|source| DbError::sqlite("upsert WebDAV source", source))?;

        tx.commit()
            .map_err(|source| DbError::sqlite("commit WebDAV source upsert", source))?;
        Ok(())
    }

    pub fn set_default_webdav_source(&self, source_key: &str) -> DbResult<Option<WebDavConfig>> {
        let mut conn = self.connection("selecting default WebDAV source")?;
        let tx = conn
            .transaction()
            .map_err(|source| DbError::sqlite("begin default WebDAV source update", source))?;

        let selected = tx
            .query_row(
                r#"
                SELECT base_url, username, password_ciphertext
                FROM webdav_sources
                WHERE source_key = ?1
                "#,
                params![source_key],
                webdav_config_from_row,
            )
            .optional()
            .map_err(|source| DbError::sqlite("read requested WebDAV source", source))?;

        let Some(config) = selected else {
            return Ok(None);
        };

        tx.execute(
            "UPDATE webdav_sources SET is_default = 0 WHERE is_default = 1",
            [],
        )
        .map_err(|source| DbError::sqlite("clear default WebDAV source", source))?;
        tx.execute(
            "UPDATE webdav_sources SET is_default = 1, updated_at = ?2 WHERE source_key = ?1",
            params![source_key, now_epoch_secs_i64()],
        )
        .map_err(|source| DbError::sqlite("set default WebDAV source", source))?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit default WebDAV source update", source))?;

        Ok(Some(config))
    }

    pub fn delete_webdav_source(&self, source_key: &str) -> DbResult<Option<WebDavConfig>> {
        let mut conn = self.connection("deleting WebDAV source")?;
        let tx = conn
            .transaction()
            .map_err(|source| DbError::sqlite("begin WebDAV source deletion", source))?;

        let was_default = tx
            .query_row(
                "SELECT is_default FROM webdav_sources WHERE source_key = ?1",
                params![source_key],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|source| DbError::sqlite("inspect WebDAV source before deletion", source))?;

        if was_default.is_none() {
            return Ok(None);
        }

        tx.execute(
            "DELETE FROM webdav_sources WHERE source_key = ?1",
            params![source_key],
        )
        .map_err(|source| DbError::sqlite("delete WebDAV source", source))?;

        let fallback = if was_default == Some(1) {
            let fallback = tx
                .query_row(
                    r#"
                    SELECT source_key, base_url, username, password_ciphertext
                    FROM webdav_sources
                    ORDER BY updated_at DESC, created_at DESC, source_key ASC
                    LIMIT 1
                    "#,
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            WebDavConfig {
                                base_url: row.get(1)?,
                                username: row.get(2)?,
                                password: read_password(row, 3)?,
                            },
                        ))
                    },
                )
                .optional()
                .map_err(|source| DbError::sqlite("select fallback WebDAV source", source))?;

            if let Some((fallback_key, fallback_cfg)) = fallback {
                tx.execute(
                    "UPDATE webdav_sources SET is_default = 1, updated_at = ?2 WHERE source_key = ?1",
                    params![fallback_key, now_epoch_secs_i64()],
                )
                .map_err(|source| DbError::sqlite("promote fallback WebDAV source", source))?;
                Some(fallback_cfg)
            } else {
                Some(WebDavConfig::default())
            }
        } else {
            None
        };

        tx.commit()
            .map_err(|source| DbError::sqlite("commit WebDAV source deletion", source))?;
        Ok(fallback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webdav_source_reads_preserve_sqlite_errors() {
        let database = AppDatabase::in_memory().unwrap();
        database
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE webdav_sources")
            .unwrap();

        assert!(matches!(
            database.list_webdav_sources(),
            Err(DbError::Sqlite {
                context: "prepare WebDAV sources query",
                ..
            })
        ));
    }
}

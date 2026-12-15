use rusqlite::{OptionalExtension, params};

use super::{
    AppDatabase, DbError, MediaServerConfig, MediaServerError, MediaServerProtocol,
    MediaServerRecord, MediaServerUpsert, bool_to_sqlite,
    credentials::{open_text, seal_text},
    now_epoch_secs_i64,
};

fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaServerRecord> {
    Ok(MediaServerRecord {
        server_id: row.get(0)?,
        protocol: row.get(1)?,
        origin: row.get(2)?,
        display_name: row.get(3)?,
        username: row.get(4)?,
        is_default: row.get::<_, i64>(5)? != 0,
        revision: row.get::<_, i64>(6)? as u64,
    })
}

fn config_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaServerConfig> {
    let ciphertext = row.get::<_, Vec<u8>>(5)?;
    let secret = open_text(&ciphertext).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Blob, Box::new(error))
    })?;
    Ok(MediaServerConfig {
        server_id: row.get(0)?,
        protocol: row.get(1)?,
        origin: row.get(2)?,
        base_path: row.get(3)?,
        display_name: row.get(4)?,
        username: row.get(6)?,
        secret: (!secret.is_empty()).then_some(secret),
        is_default: row.get::<_, i64>(7)? != 0,
        revision: row.get::<_, i64>(8)? as u64,
    })
}

fn validate_input(input: &MediaServerUpsert) -> Result<(), MediaServerError> {
    validate_identifier("server id", &input.server_id, 128)?;
    validate_text("display name", &input.display_name, 256, false)?;
    validate_origin(&input.origin)?;
    validate_base_path(&input.base_path)?;
    if let Some(username) = input.username.as_deref() {
        validate_text("username", username, 256, false)?;
    }
    if let Some(secret) = input.secret.as_deref()
        && (secret.chars().any(char::is_control) || secret.len() > 16 * 1024)
    {
        return Err(MediaServerError::InvalidInput(
            "media server secret is invalid or too long".into(),
        ));
    }
    Ok(())
}

fn validate_identifier(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> Result<(), MediaServerError> {
    validate_text(field, value, max_len, false)?;
    if value.contains('/') || value.contains('\\') || value.contains("..") {
        return Err(MediaServerError::InvalidInput(format!(
            "media server {field} contains a path separator"
        )));
    }
    Ok(())
}

fn validate_text(
    field: &'static str,
    value: &str,
    max_len: usize,
    allow_empty: bool,
) -> Result<(), MediaServerError> {
    if (!allow_empty && value.is_empty())
        || value.trim() != value
        || value.len() > max_len
        || value.chars().any(char::is_control)
    {
        return Err(MediaServerError::InvalidInput(format!(
            "media server {field} is invalid"
        )));
    }
    Ok(())
}

fn validate_origin(origin: &str) -> Result<(), MediaServerError> {
    validate_text("origin", origin, 2048, false)?;
    let parsed = reqwest::Url::parse(origin).map_err(|_| {
        MediaServerError::InvalidInput("media server origin must be a valid URL".into())
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || (parsed.path() != "" && parsed.path() != "/")
    {
        return Err(MediaServerError::InvalidInput(
            "media server origin must be an HTTP(S) origin without credentials, path, query, or fragment".into(),
        ));
    }
    Ok(())
}

fn validate_base_path(base_path: &str) -> Result<(), MediaServerError> {
    validate_text("base path", base_path, 2048, true)?;
    if base_path.is_empty() {
        return Ok(());
    }
    if !base_path.starts_with('/')
        || base_path.contains('\\')
        || base_path.contains('?')
        || base_path.contains('#')
        || base_path.contains("://")
        || base_path
            .split('/')
            .any(|segment| segment == "." || segment == "..")
        || base_path.to_ascii_lowercase().contains("%2e")
    {
        return Err(MediaServerError::InvalidInput(
            "media server base path must be an absolute path without traversal".into(),
        ));
    }
    Ok(())
}

impl AppDatabase {
    pub fn list_media_servers(&self) -> Result<Vec<MediaServerRecord>, MediaServerError> {
        let conn = self.read_snapshot("listing media servers")?;
        let mut statement = conn
            .prepare(
                "SELECT server_id, protocol, origin, display_name, username, is_default, revision
                 FROM media_servers
                 ORDER BY is_default DESC, display_name COLLATE NOCASE ASC, server_id ASC",
            )
            .map_err(|error| DbError::sqlite("prepare media servers query", error))?;
        statement
            .query_map([], record_from_row)
            .map_err(|error| DbError::sqlite("query media servers", error))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| DbError::sqlite("decode media servers", error))
            .map_err(MediaServerError::from)
    }

    pub fn get_media_server(
        &self,
        server_id: &str,
    ) -> Result<Option<MediaServerRecord>, MediaServerError> {
        validate_identifier("server id", server_id, 128)?;
        let conn = self.read_snapshot("reading media server")?;
        conn.query_row(
            "SELECT server_id, protocol, origin, display_name, username, is_default, revision
             FROM media_servers WHERE server_id = ?1",
            params![server_id],
            record_from_row,
        )
        .optional()
        .map_err(|error| DbError::sqlite("read media server", error))
        .map_err(MediaServerError::from)
    }

    pub fn load_media_server_config(
        &self,
        server_id: &str,
    ) -> Result<Option<MediaServerConfig>, MediaServerError> {
        validate_identifier("server id", server_id, 128)?;
        let conn = self.read_snapshot("loading media server config")?;
        conn.query_row(
            "SELECT server_id, protocol, origin, base_path, display_name, secret_ciphertext,
                    username, is_default, revision
             FROM media_servers WHERE server_id = ?1",
            params![server_id],
            config_from_row,
        )
        .optional()
        .map_err(|error| DbError::sqlite("load media server config", error))
        .map_err(MediaServerError::from)
    }

    pub fn load_media_server(
        &self,
        server_id: &str,
    ) -> Result<Option<MediaServerConfig>, MediaServerError> {
        self.load_media_server_config(server_id)
    }

    pub fn upsert_media_server(
        &self,
        input: &MediaServerUpsert,
    ) -> Result<MediaServerRecord, MediaServerError> {
        validate_input(input)?;
        let mut conn = self.connection("upserting media server")?;
        let tx = conn
            .transaction()
            .map_err(|error| DbError::sqlite("begin media server upsert", error))?;
        let existing = tx
            .query_row(
                "SELECT protocol, origin, base_path, display_name, secret_ciphertext, username,
                        is_default, revision
                 FROM media_servers WHERE server_id = ?1",
                params![input.server_id],
                |row| {
                    let ciphertext = row.get::<_, Vec<u8>>(4)?;
                    let secret = open_text(&ciphertext).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            4,
                            rusqlite::types::Type::Blob,
                            Box::new(error),
                        )
                    })?;
                    Ok((
                        row.get::<_, MediaServerProtocol>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        secret,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, i64>(6)? != 0,
                        row.get::<_, i64>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| DbError::sqlite("read existing media server", error))?;

        let secret = input.secret.as_deref().unwrap_or("");
        let changed = existing.as_ref().is_none_or(|current| {
            current.0 != input.protocol
                || current.1 != input.origin
                || current.2 != input.base_path
                || current.3 != input.display_name
                || current.4 != secret
                || current.5.as_deref() != input.username.as_deref()
                || current.6 != input.is_default
        });
        let ciphertext = match (existing.as_ref(), changed) {
            (None, _) | (Some(_), true) => seal_text(secret)?,
            (Some(_), false) => tx
                .query_row(
                    "SELECT secret_ciphertext FROM media_servers WHERE server_id = ?1",
                    params![input.server_id],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .map_err(|error| DbError::sqlite("read unchanged media server secret", error))?,
        };
        let now = now_epoch_secs_i64();
        if input.is_default {
            tx.execute(
                "UPDATE media_servers SET is_default = 0, updated_at = ?1 WHERE is_default = 1 AND server_id <> ?2",
                params![now, input.server_id],
            )
            .map_err(|error| DbError::sqlite("clear default media server", error))?;
        }
        let revision = existing
            .as_ref()
            .map_or(1, |current| if changed { current.7 + 1 } else { current.7 });
        tx.execute(
            "INSERT INTO media_servers
                (server_id, protocol, origin, base_path, display_name, username,
                 secret_ciphertext, is_default, revision, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
             ON CONFLICT(server_id) DO UPDATE SET
                protocol = excluded.protocol,
                origin = excluded.origin,
                base_path = excluded.base_path,
                display_name = excluded.display_name,
                username = excluded.username,
                secret_ciphertext = excluded.secret_ciphertext,
                is_default = excluded.is_default,
                revision = excluded.revision,
                updated_at = excluded.updated_at",
            params![
                input.server_id,
                input.protocol,
                input.origin,
                input.base_path,
                input.display_name,
                input.username,
                ciphertext,
                bool_to_sqlite(input.is_default),
                revision,
                now,
            ],
        )
        .map_err(|error| map_sqlite_media_server_error("upsert media server", error))?;
        let record = tx
            .query_row(
                "SELECT server_id, protocol, origin, display_name, username, is_default, revision
                 FROM media_servers WHERE server_id = ?1",
                params![input.server_id],
                record_from_row,
            )
            .map_err(|error| DbError::sqlite("read upserted media server", error))?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit media server upsert", error))?;
        Ok(record)
    }

    pub fn save_media_server(
        &self,
        input: &MediaServerUpsert,
    ) -> Result<MediaServerRecord, MediaServerError> {
        self.upsert_media_server(input)
    }

    pub fn update_media_server(
        &self,
        input: &MediaServerUpsert,
    ) -> Result<MediaServerRecord, MediaServerError> {
        self.upsert_media_server(input)
    }

    pub fn set_default_media_server(
        &self,
        server_id: &str,
    ) -> Result<Option<MediaServerRecord>, MediaServerError> {
        validate_identifier("server id", server_id, 128)?;
        let mut conn = self.connection("selecting default media server")?;
        let tx = conn
            .transaction()
            .map_err(|error| DbError::sqlite("begin default media server update", error))?;
        let exists = tx
            .query_row(
                "SELECT 1 FROM media_servers WHERE server_id = ?1",
                params![server_id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|error| DbError::sqlite("read requested media server", error))?;
        if exists.is_none() {
            return Ok(None);
        }
        let now = now_epoch_secs_i64();
        tx.execute(
            "UPDATE media_servers SET is_default = 0, updated_at = ?1 WHERE is_default = 1",
            params![now],
        )
        .map_err(|error| DbError::sqlite("clear default media servers", error))?;
        tx.execute(
            "UPDATE media_servers SET is_default = 1, updated_at = ?2 WHERE server_id = ?1",
            params![server_id, now],
        )
        .map_err(|error| DbError::sqlite("set default media server", error))?;
        let record = tx
            .query_row(
                "SELECT server_id, protocol, origin, display_name, username, is_default, revision
                 FROM media_servers WHERE server_id = ?1",
                params![server_id],
                record_from_row,
            )
            .map_err(|error| DbError::sqlite("read default media server", error))?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit default media server update", error))?;
        Ok(Some(record))
    }

    pub fn delete_media_server(
        &self,
        server_id: &str,
    ) -> Result<Option<MediaServerRecord>, MediaServerError> {
        let mut connection = self
            .connection("begin media server deletion")
            .map_err(MediaServerError::Database)?;
        let tx = connection
            .transaction()
            .map_err(|error| DbError::sqlite("begin media server deletion", error))?;
        let existing = tx
            .query_row(
                "SELECT server_id, protocol, origin, display_name, username, is_default, revision, created_at, updated_at
                 FROM media_servers WHERE server_id = ?1",
                params![server_id],
                record_from_row,
            )
            .optional()
            .map_err(|error| DbError::sqlite("read media server before deletion", error))?;
        let Some(existing) = existing else {
            return Ok(None);
        };
        tx.execute(
            "DELETE FROM media_servers WHERE server_id = ?1",
            params![server_id],
        )
        .map_err(|error| DbError::sqlite("delete media server", error))?;
        if existing.is_default
            && let Some(fallback_id) = tx
                .query_row(
                    "SELECT server_id FROM media_servers
                     ORDER BY updated_at DESC, created_at DESC, server_id ASC LIMIT 1",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|error| DbError::sqlite("select media server fallback", error))?
        {
            tx.execute(
                "UPDATE media_servers SET is_default = 1, updated_at = ?2 WHERE server_id = ?1",
                params![fallback_id, now_epoch_secs_i64()],
            )
            .map_err(|error| DbError::sqlite("promote media server fallback", error))?;
        }
        tx.commit()
            .map_err(|error| DbError::sqlite("commit media server deletion", error))?;
        Ok(Some(existing))
    }
}

fn map_sqlite_media_server_error(
    context: &'static str,
    error: rusqlite::Error,
) -> MediaServerError {
    if let rusqlite::Error::SqliteFailure(ref failure, _) = error
        && failure.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    {
        return MediaServerError::Conflict("media server origin is already configured".into());
    }
    DbError::sqlite(context, error).into()
}

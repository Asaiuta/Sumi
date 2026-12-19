//! One-time import of the previous queue layouts into the current schema.
//! Runtime readers and writers only ever see the current layout.
use super::{CURRENT_SCHEMA_SQL, CURRENT_SCHEMA_VERSION, DbError, DbResult, register_collation};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

pub(super) fn run(connection: &Connection) -> DbResult<()> {
    let tx = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
        .map_err(|error| DbError::sqlite("begin app database upgrade", error))?;
    // Another opener may have finished the upgrade while we waited for the writer.
    let version = tx
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map_err(|error| DbError::sqlite("read database version under lock", error))?;
    match version {
        CURRENT_SCHEMA_VERSION => return Ok(()),
        6 => normalize_v6_queue(&tx)?,
        7..=9 => {}
        _ => {
            return Err(DbError::Invariant(
                "unsupported app database schema version",
            ));
        }
    }

    // Read DDL from a pristine in-memory database built from our embedded schema.sql.
    // Never execute schema text obtained from the user's database.
    let current = Connection::open_in_memory()
        .map_err(|error| DbError::sqlite("open schema template", error))?;
    register_collation(&current)?;
    current
        .execute_batch(CURRENT_SCHEMA_SQL)
        .map_err(|error| DbError::sqlite("create schema template", error))?;
    if version < 8 {
        create_objects(&tx, &current, "media_servers", "table")?;
        create_objects(&tx, &current, "media_servers", "index")?;
    }
    if version < 9 {
        rebuild_queue(&tx, &current, version)?;
    }
    if version < 10 {
        create_objects(&tx, &current, "provider_account_state", "table")?;
        create_objects(&tx, &current, "provider_accounts", "table")?;
    }
    let violations = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(|error| DbError::sqlite("verify upgraded database foreign keys", error))?;
    if violations {
        return Err(DbError::Invariant(
            "app database upgrade produced foreign key violations",
        ));
    }
    tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
        .map_err(|error| DbError::sqlite("update app database schema version", error))?;
    tx.commit()
        .map_err(|error| DbError::sqlite("commit app database upgrade", error))
}

fn create_objects(
    tx: &Transaction<'_>,
    current: &Connection,
    table: &str,
    kind: &str,
) -> DbResult<()> {
    let mut objects = current.prepare(
        "SELECT sql FROM sqlite_schema WHERE tbl_name = ?1 AND type = ?2 AND sql IS NOT NULL ORDER BY name"
    ).map_err(|error| DbError::sqlite("prepare schema definitions", error))?;
    let definitions = objects
        .query_map([table, kind], |row| row.get::<_, String>(0))
        .map_err(|error| DbError::sqlite("query schema definitions", error))?;
    for definition in definitions {
        let sql = definition.map_err(|error| DbError::sqlite("read schema definition", error))?;
        tx.execute_batch(&sql)
            .map_err(|error| DbError::sqlite("apply current schema definition", error))?;
    }
    Ok(())
}

fn rebuild_queue(tx: &Transaction<'_>, current: &Connection, version: i64) -> DbResult<()> {
    let previous_sequence = tx
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'playback_queue_entries'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|error| DbError::sqlite("read queue sequence", error))?;
    tx.execute_batch("ALTER TABLE playback_queue_entries RENAME TO previous_queue_entries")
        .map_err(|error| DbError::sqlite("move previous queue", error))?;
    create_objects(tx, current, "playback_queue_entries", "table")?;
    tx.execute(
        "INSERT INTO playback_queue_entries (
            entry_id, queue_id, position_index, shuffle_index, source_path, source_key,
            source_identity, media_id, track_id, status, added_at, updated_at,
            online_user_id, online_title, online_artist, online_album, online_duration,
            online_artwork, online_provider_metadata
        )
        SELECT entry_id, queue_id, position_index, shuffle_index,
               CASE WHEN ?1 = 6 THEN NULLIF(source_path, '') ELSE source_path END, source_key,
               CASE WHEN ?1 = 6 AND source_identity = 'infer' THEN 'public' ELSE source_identity END,
               media_id, track_id, status, added_at, updated_at, online_user_id,
               online_title, online_artist, online_album, online_duration, online_artwork,
               online_provider_metadata
        FROM previous_queue_entries",
        [version],
    ).map_err(|error| DbError::sqlite("copy playback queue to current schema", error))?;
    tx.execute_batch("DROP TABLE previous_queue_entries")
        .map_err(|error| DbError::sqlite("drop previous queue", error))?;
    create_objects(tx, current, "playback_queue_entries", "index")?;
    if let Some(previous_sequence) = previous_sequence {
        let updated = tx
            .execute(
                "UPDATE sqlite_sequence SET seq = MAX(seq, ?1)
                 WHERE name = 'playback_queue_entries'",
                [previous_sequence],
            )
            .map_err(|error| DbError::sqlite("preserve queue sequence", error))?;
        if updated == 0 {
            tx.execute(
                "INSERT INTO sqlite_sequence (name, seq)
                     VALUES ('playback_queue_entries', ?1)",
                [previous_sequence],
            )
            .map_err(|error| DbError::sqlite("restore queue sequence", error))?;
        }
    }
    Ok(())
}

fn normalize_v6_queue(transaction: &Transaction<'_>) -> DbResult<()> {
    let incompatible_entry = transaction
        .query_row(
            "SELECT entry_id FROM playback_queue_entries
             WHERE (source_identity = 'infer' AND source_key IS NOT NULL)
                OR (source_identity = 'public' AND source_key IS NOT NULL)
                OR (source_path = '' AND (
                    source_identity <> 'public'
                    OR source_key IS NOT NULL
                    OR track_id IS NULL
                ))
             LIMIT 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|error| DbError::sqlite("validate app database v6 queue entries", error))?;
    if incompatible_entry.is_some() {
        return Err(DbError::Invariant(
            "app database v6 queue entry cannot be represented by the current schema",
        ));
    }

    normalize_v6_queue_provider_metadata(transaction)
}

fn normalize_v6_queue_provider_metadata(transaction: &rusqlite::Transaction<'_>) -> DbResult<()> {
    use rusqlite::params;
    use serde_json::Value;

    let rows = {
        let mut statement = transaction
            .prepare(
                "SELECT entry_id, track_id, online_user_id, online_provider_metadata
                 FROM playback_queue_entries
                 WHERE online_provider_metadata IS NOT NULL",
            )
            .map_err(|error| DbError::sqlite("prepare v6 queue metadata normalization", error))?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<crate::TrackId>>(1)?,
                    row.get::<_, Option<u64>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| DbError::sqlite("read v6 queue metadata", error))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| DbError::sqlite("decode v6 queue metadata rows", error))?
    };

    for (entry_id, track_id, user_id, metadata_json) in rows {
        let mut metadata: Value = serde_json::from_str(&metadata_json)
            .map_err(|error| DbError::json("parse v6 queue provider metadata", error))?;
        let Some(object) = metadata.as_object_mut() else {
            return Err(DbError::Invariant(
                "app database v6 queue provider metadata is not an object",
            ));
        };
        if !object.contains_key("display") {
            object.insert(
                "display".into(),
                serde_json::to_value(crate::application::catalog::TrackDisplay::default())
                    .map_err(|error| DbError::json("serialize default queue display", error))?,
            );
        }
        let display = object.get("display").cloned().ok_or(DbError::Invariant(
            "app database v6 queue provider metadata has no display",
        ))?;
        serde_json::from_value::<crate::application::catalog::TrackDisplay>(display)
            .map_err(|error| DbError::json("decode v6 queue display metadata", error))?;
        let provider = serde_json::from_value::<crate::track_metadata::ProviderTrackMetadata>(
            metadata.clone(),
        )
        .map_err(|error| DbError::json("decode v6 queue provider metadata", error))?;
        if !track_id.is_some_and(|track_id| provider.matches_track(track_id))
            || (user_id.is_some() && track_id.is_none_or(|track_id| track_id.ncm().is_none()))
        {
            return Err(DbError::Invariant(
                "app database v6 queue provider metadata does not match its track",
            ));
        }
        let normalized = serde_json::to_string(&metadata)
            .map_err(|error| DbError::json("serialize normalized queue metadata", error))?;
        if normalized != metadata_json {
            transaction
                .execute(
                    "UPDATE playback_queue_entries
                     SET online_provider_metadata = ?1 WHERE entry_id = ?2",
                    params![normalized, entry_id],
                )
                .map_err(|error| DbError::sqlite("normalize v6 queue display metadata", error))?;
        }
    }
    Ok(())
}

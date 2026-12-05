use rusqlite::{params, Connection, Transaction, TransactionBehavior};

use crate::credential_protection::{protect, unprotect};

use super::{DbError, DbResult};

pub(super) fn seal_text(value: &str) -> DbResult<Vec<u8>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    protect(value.as_bytes()).map_err(|error| DbError::io("Protect local credential", error))
}

pub(super) fn open_text(ciphertext: &[u8]) -> std::io::Result<String> {
    if ciphertext.is_empty() {
        return Ok(String::new());
    }
    let value = unprotect(ciphertext)?;
    String::from_utf8(value).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid local credential")
    })
}

pub(super) fn migrate_v4(connection: &Connection) -> DbResult<()> {
    connection
        .pragma_update(None, "synchronous", "FULL")
        .map_err(|error| DbError::sqlite("make credential migration durable", error))?;
    connection
        .pragma_update(None, "secure_delete", true)
        .map_err(|error| DbError::sqlite("enable SQLite secure deletion", error))?;
    let tx = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
        .map_err(|error| DbError::sqlite("begin credential migration", error))?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|error| DbError::sqlite("read schema version for credential migration", error))?;
    if version == super::schema::CURRENT_SCHEMA_VERSION {
        return Ok(());
    }
    if version != super::schema::V4_SCHEMA_VERSION {
        return Err(DbError::Invariant(
            "unexpected schema version for credential migration",
        ));
    }

    tx.execute_batch(
        "ALTER TABLE ncm_accounts ADD COLUMN cookie_ciphertext BLOB NOT NULL DEFAULT X''
             CHECK (typeof(cookie_ciphertext) = 'blob');
         ALTER TABLE webdav_sources ADD COLUMN password_ciphertext BLOB
             CHECK (password_ciphertext IS NULL OR typeof(password_ciphertext) = 'blob');",
    )
    .map_err(|error| DbError::sqlite("add protected credential columns", error))?;

    migrate_rows(
        &tx,
        "SELECT user_id, cookie FROM ncm_accounts WHERE cookie <> ''",
        "UPDATE ncm_accounts SET cookie_ciphertext = ?2 WHERE user_id = ?1",
    )?;
    migrate_rows(
        &tx,
        "SELECT rowid, password FROM webdav_sources WHERE password IS NOT NULL",
        "UPDATE webdav_sources SET password_ciphertext = ?2 WHERE rowid = ?1",
    )?;
    tx.execute_batch(
        "ALTER TABLE ncm_accounts DROP COLUMN cookie;
         ALTER TABLE webdav_sources DROP COLUMN password;
         CREATE TABLE credential_cleanup_pending (pending INTEGER);",
    )
    .map_err(|error| DbError::sqlite("remove plaintext credential columns", error))?;
    tx.pragma_update(None, "user_version", super::schema::CURRENT_SCHEMA_VERSION)
        .map_err(|error| DbError::sqlite("record credential migration version", error))?;
    tx.commit()
        .map_err(|error| DbError::sqlite("commit credential migration", error))
}

fn migrate_rows(tx: &Transaction<'_>, read: &str, write: &str) -> DbResult<()> {
    let mut reader = tx
        .prepare(read)
        .map_err(|error| DbError::sqlite("prepare legacy credential query", error))?;
    let rows = reader
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| DbError::sqlite("query legacy credentials", error))?;
    // Collect only ciphertext before updating the table being read.
    let protected = rows
        .map(|row| {
            let (id, value) =
                row.map_err(|error| DbError::sqlite("read legacy credential", error))?;
            Ok((id, seal_text(&value)?))
        })
        .collect::<DbResult<Vec<_>>>()?;
    let mut writer = tx
        .prepare(write)
        .map_err(|error| DbError::sqlite("prepare protected credential write", error))?;
    for (id, ciphertext) in protected {
        writer
            .execute(params![id, ciphertext])
            .map_err(|error| DbError::sqlite("write protected credential", error))?;
    }
    Ok(())
}

pub(super) fn finish_migration(connection: &Connection) -> DbResult<()> {
    let pending: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'credential_cleanup_pending')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| DbError::sqlite("check legacy credential cleanup", error))?;
    if !pending {
        return Ok(());
    }
    connection
        .pragma_update(None, "synchronous", "FULL")
        .map_err(|error| DbError::sqlite("make credential cleanup durable", error))?;
    // Rebuild the database to discard previously freed pages as well as old
    // row contents. If interrupted, the durable marker makes startup retry.
    connection
        .execute_batch("VACUUM")
        .map_err(|error| DbError::sqlite("compact database after credential migration", error))?;
    let busy: i64 = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .map_err(|error| DbError::sqlite("truncate credential migration WAL", error))?;
    if busy != 0 {
        return Err(DbError::Invariant(
            "legacy credential WAL is busy during cleanup",
        ));
    }
    connection
        .execute_batch("DROP TABLE IF EXISTS credential_cleanup_pending")
        .map_err(|error| DbError::sqlite("finish legacy credential cleanup", error))
}

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::{
    AppDatabase, DbError, DbResult, NcmAccountRecord, NcmAccountUpsert,
    credentials::{open_text, seal_text},
    now_epoch_millis_i64,
};

#[derive(Debug, thiserror::Error)]
pub enum NcmAccountError {
    #[error("NCM user id must be positive")]
    InvalidUserId,
    #[error("NCM account {user_id} not found")]
    NotFound { user_id: i64 },
    #[error(transparent)]
    Database(#[from] DbError),
}

fn ncm_account_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<NcmAccountRecord> {
    let ciphertext: Vec<u8> = row.get(3)?;
    // A profile copied to another Windows user can still list and replace
    // its accounts. An unreadable credential grants no signed-in access.
    let cookie = open_text(&ciphertext).unwrap_or_default();
    Ok(NcmAccountRecord {
        user_id: row.get(0)?,
        nickname: row.get(1)?,
        avatar_url: row.get(2)?,
        has_cookie: !cookie.trim().is_empty(),
        cookie,
        vip_type: row.get(4)?,
        level: row.get(5)?,
        signin_at_ms: row.get(6)?,
        added_at_ms: row.get(7)?,
        refreshed_at_ms: row.get(8)?,
    })
}

fn non_empty_string(value: String) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

fn read_ncm_account_from_conn(
    conn: &Connection,
    user_id: i64,
) -> Result<NcmAccountRecord, NcmAccountError> {
    conn.query_row(
        r#"
        SELECT user_id, nickname, avatar_url, cookie_ciphertext, vip_type, level,
               signin_at_ms, added_at_ms, refreshed_at_ms
        FROM ncm_accounts
        WHERE user_id = ?1
        "#,
        params![user_id],
        ncm_account_from_row,
    )
    .map_err(|source| match source {
        rusqlite::Error::QueryReturnedNoRows => NcmAccountError::NotFound { user_id },
        source => DbError::sqlite("read NCM account", source).into(),
    })
}

fn active_ncm_user_id_from_conn(conn: &Connection) -> DbResult<Option<i64>> {
    conn.query_row(
        "SELECT active_user_id FROM ncm_account_state WHERE state_key = 'active'",
        [],
        |row| row.get::<_, Option<i64>>(0),
    )
    .optional()
    .map(|value| value.flatten())
    .map_err(|source| DbError::sqlite("read active NCM account id", source))
}

fn set_active_ncm_user_id_in_conn(conn: &Connection, user_id: Option<i64>) -> DbResult<()> {
    conn.execute(
        r#"
        INSERT INTO ncm_account_state (state_key, active_user_id, updated_at_ms)
        VALUES ('active', ?1, ?2)
        ON CONFLICT(state_key) DO UPDATE SET
            active_user_id = excluded.active_user_id,
            updated_at_ms = excluded.updated_at_ms
        "#,
        params![user_id, now_epoch_millis_i64()],
    )
    .map_err(|source| DbError::sqlite("set active NCM account id", source))?;
    Ok(())
}

impl AppDatabase {
    pub fn list_ncm_accounts(
        &self,
    ) -> Result<(Vec<NcmAccountRecord>, Option<i64>), NcmAccountError> {
        let conn = self.read_snapshot("listing NCM accounts")?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT user_id, nickname, avatar_url, cookie_ciphertext, vip_type, level,
                       signin_at_ms, added_at_ms, refreshed_at_ms
                FROM ncm_accounts
                ORDER BY added_at_ms ASC, user_id ASC
                "#,
            )
            .map_err(|source| DbError::sqlite("prepare NCM account list", source))?;
        let accounts = stmt
            .query_map([], ncm_account_from_row)
            .map_err(|source| DbError::sqlite("query NCM accounts", source))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode NCM accounts", source))?;
        let active_user_id = active_ncm_user_id_from_conn(&conn)?;
        Ok((accounts, active_user_id))
    }

    pub fn active_ncm_account(&self) -> Result<Option<NcmAccountRecord>, NcmAccountError> {
        let conn = self.read_snapshot("reading active NCM account")?;
        let Some(user_id) = active_ncm_user_id_from_conn(&conn)? else {
            return Ok(None);
        };
        conn.query_row(
            r#"
            SELECT user_id, nickname, avatar_url, cookie_ciphertext, vip_type, level,
                   signin_at_ms, added_at_ms, refreshed_at_ms
            FROM ncm_accounts
            WHERE user_id = ?1
            "#,
            params![user_id],
            ncm_account_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("read active NCM account", source).into())
    }

    pub fn active_ncm_cookie(&self) -> Result<Option<String>, NcmAccountError> {
        Ok(self
            .active_ncm_account()?
            .and_then(|account| non_empty_string(account.cookie)))
    }

    pub fn upsert_ncm_account(
        &self,
        input: &NcmAccountUpsert,
    ) -> Result<NcmAccountRecord, NcmAccountError> {
        if input.user_id <= 0 {
            return Err(NcmAccountError::InvalidUserId);
        }
        let ciphertext = seal_text(&input.cookie)?;
        let mut connection = self.connection("upserting NCM account")?;
        let conn = connection
            .transaction()
            .map_err(|source| DbError::sqlite("begin NCM account upsert", source))?;
        let now = now_epoch_millis_i64();
        conn.execute(
            r#"
            INSERT INTO ncm_accounts (
                user_id, nickname, avatar_url, cookie_ciphertext, vip_type, level,
                signin_at_ms, added_at_ms, refreshed_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
            ON CONFLICT(user_id) DO UPDATE SET
                nickname = COALESCE(excluded.nickname, nickname),
                avatar_url = COALESCE(excluded.avatar_url, avatar_url),
                cookie_ciphertext = excluded.cookie_ciphertext,
                vip_type = COALESCE(excluded.vip_type, vip_type),
                level = COALESCE(excluded.level, level),
                signin_at_ms = COALESCE(excluded.signin_at_ms, signin_at_ms),
                refreshed_at_ms = excluded.refreshed_at_ms
            "#,
            params![
                input.user_id,
                input.nickname,
                input.avatar_url,
                ciphertext,
                input.vip_type,
                input.level,
                input.signin_at_ms,
                now,
            ],
        )
        .map_err(|source| DbError::sqlite("upsert NCM account", source))?;
        set_active_ncm_user_id_in_conn(&conn, Some(input.user_id))?;
        let account = read_ncm_account_from_conn(&conn, input.user_id)?;
        conn.commit()
            .map_err(|source| DbError::sqlite("commit NCM account upsert", source))?;
        Ok(account)
    }

    pub fn update_ncm_account_profile(
        &self,
        user_id: i64,
        nickname: Option<&str>,
        avatar_url: Option<&str>,
        vip_type: Option<i64>,
        level: Option<i64>,
    ) -> Result<Option<NcmAccountRecord>, NcmAccountError> {
        let conn = self.connection("updating NCM account profile")?;
        let now = now_epoch_millis_i64();
        let changed = conn
            .execute(
                r#"
                UPDATE ncm_accounts
                SET nickname = COALESCE(?2, nickname),
                    avatar_url = COALESCE(?3, avatar_url),
                    vip_type = COALESCE(?4, vip_type),
                    level = COALESCE(?5, level),
                    refreshed_at_ms = ?6
                WHERE user_id = ?1
                  AND (nickname IS NOT COALESCE(?2, nickname)
                    OR avatar_url IS NOT COALESCE(?3, avatar_url)
                    OR vip_type IS NOT COALESCE(?4, vip_type)
                    OR level IS NOT COALESCE(?5, level))
                "#,
                params![user_id, nickname, avatar_url, vip_type, level, now],
            )
            .map_err(|source| DbError::sqlite("update NCM account profile", source))?;
        if changed == 0 {
            return Ok(None);
        }
        read_ncm_account_from_conn(&conn, user_id).map(Some)
    }

    pub fn mark_ncm_account_signed_in(
        &self,
        user_id: i64,
    ) -> Result<Option<NcmAccountRecord>, NcmAccountError> {
        let conn = self.connection("marking NCM account signed in")?;
        let now = now_epoch_millis_i64();
        let changed = conn
            .execute(
                r#"
                UPDATE ncm_accounts
                SET signin_at_ms = ?2,
                    refreshed_at_ms = ?2
                WHERE user_id = ?1
                "#,
                params![user_id, now],
            )
            .map_err(|source| DbError::sqlite("mark NCM account signed in", source))?;
        if changed == 0 {
            return Ok(None);
        }
        read_ncm_account_from_conn(&conn, user_id).map(Some)
    }

    pub fn set_active_ncm_account(
        &self,
        user_id: i64,
    ) -> Result<NcmAccountRecord, NcmAccountError> {
        let conn = self.connection("selecting active NCM account")?;
        let account = read_ncm_account_from_conn(&conn, user_id)?;
        set_active_ncm_user_id_in_conn(&conn, Some(user_id))?;
        Ok(account)
    }

    pub fn clear_active_ncm_account(&self) -> Result<(), NcmAccountError> {
        let conn = self.connection("clearing active NCM account")?;
        set_active_ncm_user_id_in_conn(&conn, None).map_err(Into::into)
    }

    /// Match both the active identity and the credential captured by the request.
    /// Clearing the credential and active pointer is one transaction.
    pub(crate) fn update_active_ncm_cookie(
        &self,
        user_id: i64,
        current: &str,
        replacement: Option<&str>,
    ) -> Result<bool, NcmAccountError> {
        let mut writer = self.connection("updating active NCM credential")?;
        let conn = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|source| DbError::sqlite("begin NCM credential update", source))?;
        let stored = conn
            .query_row(
                "SELECT cookie_ciphertext FROM ncm_accounts WHERE user_id = ?1
                 AND user_id = (SELECT active_user_id FROM ncm_account_state WHERE state_key = 'active')",
                [user_id],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()
            .map_err(|source| DbError::sqlite("read active NCM credential for update", source))?;
        let Some(stored) = stored else {
            return Ok(false);
        };
        match open_text(&stored) {
            Ok(value) if value == current => {}
            // An unreadable credential is exposed as signed out. Explicit
            // logout may clear it, but it cannot serve as a renewal match.
            Err(_) if replacement.is_none() && current.is_empty() => {}
            _ => return Ok(false),
        }
        let ciphertext = seal_text(replacement.unwrap_or_default())?;
        conn.execute(
            "UPDATE ncm_accounts SET cookie_ciphertext = ?1 WHERE user_id = ?2",
            params![ciphertext, user_id],
        )
        .map_err(|source| DbError::sqlite("update active NCM credential", source))?;
        if replacement.is_none() {
            set_active_ncm_user_id_in_conn(&conn, None)?;
        }
        conn.commit()
            .map_err(|source| DbError::sqlite("commit NCM credential update", source))?;
        Ok(true)
    }

    pub fn delete_ncm_account(&self, user_id: i64) -> Result<(), NcmAccountError> {
        let mut connection = self.connection("deleting NCM account")?;
        let conn = connection
            .transaction()
            .map_err(|source| DbError::sqlite("begin NCM account deletion", source))?;
        conn.execute(
            "DELETE FROM ncm_accounts WHERE user_id = ?1",
            params![user_id],
        )
        .map_err(|source| DbError::sqlite("delete NCM account", source))?;
        if active_ncm_user_id_from_conn(&conn)? == Some(user_id) {
            set_active_ncm_user_id_in_conn(&conn, None)?;
        }
        conn.commit()
            .map_err(|source| DbError::sqlite("commit NCM account deletion", source))?;
        Ok(())
    }
}

#[cfg(test)]
mod atomic_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn unreadable_cookie_leaves_the_account_available_for_relogin() {
        let database = AppDatabase::in_memory().unwrap();
        let mut input = NcmAccountUpsert {
            user_id: 42,
            cookie: "MUSIC_U=fixture-before-relogin".into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        };
        database.upsert_ncm_account(&input).unwrap();
        let conn = database.connection("checking credential storage").unwrap();
        let ciphertext: Vec<u8> = conn
            .query_row(
                "SELECT cookie_ciphertext FROM ncm_accounts WHERE user_id = 42",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!ciphertext.is_empty());
        assert_ne!(ciphertext, input.cookie.as_bytes());
        conn.execute(
            "UPDATE ncm_accounts SET cookie_ciphertext = X'010203' WHERE user_id = 42",
            [],
        )
        .unwrap();
        drop(conn);
        assert!(database.active_ncm_cookie().unwrap().is_none());
        let (accounts, active_user_id) = database.list_ncm_accounts().unwrap();
        assert_eq!(active_user_id, Some(42));
        assert!(!accounts[0].has_cookie);
        input.cookie = "MUSIC_U=fixture-after-relogin".into();
        database.upsert_ncm_account(&input).unwrap();
        assert_eq!(
            database.active_ncm_cookie().unwrap().as_deref(),
            Some(input.cookie.as_str())
        );
    }

    #[test]
    fn account_and_active_identity_rollback_together_on_write_failure() {
        let database = AppDatabase::in_memory().unwrap();
        database.conn.lock().unwrap().execute_batch(
            "CREATE TRIGGER reject_identity BEFORE INSERT ON ncm_account_state BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;"
        ).unwrap();
        let input = NcmAccountUpsert {
            user_id: 42,
            cookie: "fixture".into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        };
        let error = database.upsert_ncm_account(&input).unwrap_err();
        assert!(matches!(
            error,
            NcmAccountError::Database(DbError::Sqlite {
                context: "set active NCM account id",
                ..
            })
        ));
        let (accounts, active) = database.list_ncm_accounts().unwrap();
        assert!(accounts.is_empty());
        assert!(active.is_none());
        database
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_identity;")
            .unwrap();
        database.upsert_ncm_account(&input).unwrap();
        database.conn.lock().unwrap().execute_batch(
            "CREATE TRIGGER reject_identity BEFORE INSERT ON ncm_account_state BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;"
        ).unwrap();
        let error = database.delete_ncm_account(42).unwrap_err();
        assert!(matches!(
            error,
            NcmAccountError::Database(DbError::Sqlite { .. })
        ));
        let (accounts, active) = database.list_ncm_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(active, Some(42));
    }

    #[test]
    fn invalid_user_and_missing_account_keep_their_semantic_errors() {
        let database = AppDatabase::in_memory().unwrap();
        let invalid = NcmAccountUpsert {
            user_id: 0,
            cookie: "fixture".into(),
            nickname: None,
            avatar_url: None,
            vip_type: None,
            level: None,
            signin_at_ms: None,
        };

        assert!(matches!(
            database.upsert_ncm_account(&invalid),
            Err(NcmAccountError::InvalidUserId)
        ));
        assert!(matches!(
            database.set_active_ncm_account(42),
            Err(NcmAccountError::NotFound { user_id: 42 })
        ));
        assert!(database.list_ncm_accounts().unwrap().0.is_empty());
    }
}

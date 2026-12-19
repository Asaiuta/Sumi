//! DPAPI-protected persistence for third-party provider accounts (QQ Music / Kugou).
//!
//! Each provider owns an independent active-account pointer and monotonically
//! increasing revision so changing a QQ or Kugou account never invalidates NCM
//! sessions or queues.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{
    AppDatabase, DbError, DbResult,
    credentials::{open_text, seal_text},
    now_epoch_millis_i64,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountProvider {
    Qq,
    Kugou,
}

impl AccountProvider {
    pub const ALL: [Self; 2] = [Self::Qq, Self::Kugou];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Qq => "qq",
            Self::Kugou => "kugou",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "qq" => Some(Self::Qq),
            "kugou" => Some(Self::Kugou),
            _ => None,
        }
    }
}

/// Redacted public summary safe to cross service boundaries and UI snapshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAccountSummary {
    pub provider: AccountProvider,
    pub account_id: String,
    pub edition: String,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub vip_type: Option<i64>,
    pub has_credentials: bool,
    pub expires_at_ms: Option<i64>,
    pub added_at_ms: i64,
    pub refreshed_at_ms: i64,
}

/// Full internal record including decrypted secret payload (never serialized to UI).
#[derive(Clone)]
pub struct ProviderAccountRecord {
    pub summary: ProviderAccountSummary,
    pub secret_json: String,
}

impl std::fmt::Debug for ProviderAccountRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderAccountRecord")
            .field("summary", &self.summary)
            .field("secret_json", &"<redacted>")
            .finish()
    }
}

#[derive(Clone)]
pub struct ProviderAccountUpsert {
    pub provider: AccountProvider,
    pub account_id: String,
    pub edition: String,
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
    pub vip_type: Option<i64>,
    pub secret_json: String,
    pub expires_at_ms: Option<i64>,
    pub set_active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProviderAccounts {
    pub provider: AccountProvider,
    pub revision: u64,
    pub accounts: Vec<ProviderAccountSummary>,
    pub active_account_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderAccountError {
    #[error("Provider account id must be 1..=256 non-blank bytes")]
    InvalidAccountId,
    #[error("Provider edition must be 1..=64 non-blank bytes")]
    InvalidEdition,
    #[error("Provider account {provider}:{account_id} not found")]
    NotFound {
        provider: &'static str,
        account_id: String,
    },
    #[error(transparent)]
    Database(#[from] DbError),
}

fn validate_account_id(account_id: &str) -> Result<&str, ProviderAccountError> {
    let trimmed = account_id.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed != account_id {
        return Err(ProviderAccountError::InvalidAccountId);
    }
    Ok(trimmed)
}

fn validate_edition(edition: &str) -> Result<&str, ProviderAccountError> {
    let trimmed = edition.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(ProviderAccountError::InvalidEdition);
    }
    Ok(trimmed)
}

fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProviderAccountRecord> {
    let provider_str: String = row.get(0)?;
    let provider = AccountProvider::parse(&provider_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("Invalid provider '{provider_str}'").into(),
        )
    })?;
    let ciphertext: Vec<u8> = row.get(6)?;
    // A profile moved to another Windows user can still list and replace its
    // accounts; unreadable DPAPI ciphertext grants no signed-in access.
    let secret_json = open_text(&ciphertext).unwrap_or_default();
    let has_credentials = !secret_json.trim().is_empty();
    Ok(ProviderAccountRecord {
        summary: ProviderAccountSummary {
            provider,
            account_id: row.get(1)?,
            edition: row.get(2)?,
            nickname: row.get(3)?,
            avatar_url: row.get(4)?,
            vip_type: row.get(5)?,
            has_credentials,
            expires_at_ms: row.get(7)?,
            added_at_ms: row.get(8)?,
            refreshed_at_ms: row.get(9)?,
        },
        secret_json,
    })
}

fn read_state(conn: &Connection, provider: AccountProvider) -> DbResult<(Option<String>, u64)> {
    let row = conn
        .query_row(
            "SELECT active_account_id, revision FROM provider_account_state WHERE provider = ?1",
            params![provider.as_str()],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(|source| DbError::sqlite("read provider account state", source))?;
    Ok(match row {
        Some((active, revision)) => (active, revision.max(1) as u64),
        None => (None, 1),
    })
}

fn bump_state(
    conn: &Connection,
    provider: AccountProvider,
    active_account_id: Option<&str>,
) -> DbResult<u64> {
    let now = now_epoch_millis_i64();
    conn.execute(
        r#"
        INSERT INTO provider_account_state (provider, active_account_id, revision, updated_at_ms)
        VALUES (?1, ?2, 2, ?3)
        ON CONFLICT(provider) DO UPDATE SET
            active_account_id = excluded.active_account_id,
            revision = provider_account_state.revision + 1,
            updated_at_ms = excluded.updated_at_ms
        "#,
        params![provider.as_str(), active_account_id, now],
    )
    .map_err(|source| DbError::sqlite("update provider account state", source))?;
    let (_, revision) = read_state(conn, provider)?;
    Ok(revision)
}

impl AppDatabase {
    pub fn list_provider_accounts(
        &self,
        provider: AccountProvider,
    ) -> Result<StoredProviderAccounts, ProviderAccountError> {
        let conn = self.read_snapshot("listing provider accounts")?;
        let mut stmt = conn
            .prepare(
                r#"
                SELECT provider, account_id, edition, nickname, avatar_url, vip_type,
                       secret_ciphertext, expires_at_ms, added_at_ms, refreshed_at_ms
                FROM provider_accounts
                WHERE provider = ?1
                ORDER BY added_at_ms ASC, account_id ASC
                "#,
            )
            .map_err(|source| DbError::sqlite("prepare provider account list", source))?;
        let accounts = stmt
            .query_map(params![provider.as_str()], record_from_row)
            .map_err(|source| DbError::sqlite("query provider accounts", source))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode provider accounts", source))?
            .into_iter()
            .map(|record| record.summary)
            .collect();
        let (active_account_id, revision) = read_state(&conn, provider)?;
        Ok(StoredProviderAccounts {
            provider,
            revision,
            accounts,
            active_account_id,
        })
    }

    pub fn active_provider_account(
        &self,
        provider: AccountProvider,
    ) -> Result<(Option<ProviderAccountRecord>, u64), ProviderAccountError> {
        let conn = self.read_snapshot("reading active provider account")?;
        let (active_id, revision) = read_state(&conn, provider)?;
        let Some(account_id) = active_id else {
            return Ok((None, revision));
        };
        let record = conn
            .query_row(
                r#"
                SELECT provider, account_id, edition, nickname, avatar_url, vip_type,
                       secret_ciphertext, expires_at_ms, added_at_ms, refreshed_at_ms
                FROM provider_accounts
                WHERE provider = ?1 AND account_id = ?2
                "#,
                params![provider.as_str(), account_id],
                record_from_row,
            )
            .optional()
            .map_err(|source| DbError::sqlite("read active provider account", source))?;
        Ok((record, revision))
    }

    pub fn upsert_provider_account(
        &self,
        input: &ProviderAccountUpsert,
    ) -> Result<StoredProviderAccounts, ProviderAccountError> {
        let account_id = validate_account_id(&input.account_id)?;
        let edition = validate_edition(&input.edition)?;
        let ciphertext = seal_text(&input.secret_json)?;
        let mut connection = self.connection("upserting provider account")?;
        let tx = connection
            .transaction()
            .map_err(|source| DbError::sqlite("begin provider account upsert", source))?;
        let now = now_epoch_millis_i64();
        tx.execute(
            r#"
            INSERT INTO provider_accounts (
                provider, account_id, edition, nickname, avatar_url, vip_type,
                secret_ciphertext, expires_at_ms, added_at_ms, refreshed_at_ms
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
            ON CONFLICT(provider, account_id) DO UPDATE SET
                edition = excluded.edition,
                nickname = COALESCE(excluded.nickname, provider_accounts.nickname),
                avatar_url = COALESCE(excluded.avatar_url, provider_accounts.avatar_url),
                vip_type = COALESCE(excluded.vip_type, provider_accounts.vip_type),
                secret_ciphertext = CASE
                    WHEN length(excluded.secret_ciphertext) > 0 THEN excluded.secret_ciphertext
                    ELSE provider_accounts.secret_ciphertext
                END,
                expires_at_ms = COALESCE(excluded.expires_at_ms, provider_accounts.expires_at_ms),
                refreshed_at_ms = excluded.refreshed_at_ms
            "#,
            params![
                input.provider.as_str(),
                account_id,
                edition,
                input.nickname.as_deref(),
                input.avatar_url.as_deref(),
                input.vip_type,
                ciphertext,
                input.expires_at_ms,
                now,
            ],
        )
        .map_err(|source| DbError::sqlite("upsert provider account", source))?;

        let (current_active, _) = read_state(&tx, input.provider)?;
        if input.set_active || current_active.as_deref() == Some(account_id) {
            bump_state(&tx, input.provider, Some(account_id))?;
        }
        tx.commit()
            .map_err(|source| DbError::sqlite("commit provider account upsert", source))?;
        drop(connection);
        self.list_provider_accounts(input.provider)
    }

    pub fn select_provider_account(
        &self,
        provider: AccountProvider,
        account_id: &str,
    ) -> Result<StoredProviderAccounts, ProviderAccountError> {
        let account_id = validate_account_id(account_id)?;
        let mut connection = self.connection("selecting provider account")?;
        let tx = connection
            .transaction()
            .map_err(|source| DbError::sqlite("begin provider account select", source))?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM provider_accounts WHERE provider = ?1 AND account_id = ?2)",
                params![provider.as_str(), account_id],
                |row| row.get(0),
            )
            .map_err(|source| DbError::sqlite("check provider account existence", source))?;
        if !exists {
            return Err(ProviderAccountError::NotFound {
                provider: provider.as_str(),
                account_id: account_id.to_owned(),
            });
        }
        bump_state(&tx, provider, Some(account_id))?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit provider account select", source))?;
        drop(connection);
        self.list_provider_accounts(provider)
    }

    pub fn clear_active_provider_account(
        &self,
        provider: AccountProvider,
    ) -> Result<StoredProviderAccounts, ProviderAccountError> {
        let mut connection = self.connection("clearing active provider account")?;
        let tx = connection
            .transaction()
            .map_err(|source| DbError::sqlite("begin provider account clear", source))?;
        bump_state(&tx, provider, None)?;
        tx.commit()
            .map_err(|source| DbError::sqlite("commit provider account clear", source))?;
        drop(connection);
        self.list_provider_accounts(provider)
    }

    pub fn delete_provider_account(
        &self,
        provider: AccountProvider,
        account_id: &str,
    ) -> Result<StoredProviderAccounts, ProviderAccountError> {
        let account_id = validate_account_id(account_id)?;
        let mut connection = self.connection("deleting provider account")?;
        let tx = connection
            .transaction()
            .map_err(|source| DbError::sqlite("begin provider account delete", source))?;
        let deleted = tx
            .execute(
                "DELETE FROM provider_accounts WHERE provider = ?1 AND account_id = ?2",
                params![provider.as_str(), account_id],
            )
            .map_err(|source| DbError::sqlite("delete provider account", source))?;
        if deleted == 0 {
            return Err(ProviderAccountError::NotFound {
                provider: provider.as_str(),
                account_id: account_id.to_owned(),
            });
        }
        let (active, _) = read_state(&tx, provider)?;
        if active.as_deref() == Some(account_id) {
            bump_state(&tx, provider, None)?;
        }
        tx.commit()
            .map_err(|source| DbError::sqlite("commit provider account delete", source))?;
        drop(connection);
        self.list_provider_accounts(provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_accounts_round_trip_with_isolated_revisions_and_redacted_debug() {
        let db = AppDatabase::in_memory().unwrap();
        let initial_qq = db.list_provider_accounts(AccountProvider::Qq).unwrap();
        let initial_kg = db.list_provider_accounts(AccountProvider::Kugou).unwrap();
        assert_eq!(initial_qq.revision, 1);
        assert_eq!(initial_kg.revision, 1);

        let saved = db
            .upsert_provider_account(&ProviderAccountUpsert {
                provider: AccountProvider::Kugou,
                account_id: "123456".into(),
                edition: "lite".into(),
                nickname: Some("Kugou Tester".into()),
                avatar_url: Some("https://img.example/a.jpg".into()),
                vip_type: Some(6),
                secret_json: r#"{"token":"super-secret-token"}"#.into(),
                expires_at_ms: Some(9_999_999_999_000),
                set_active: true,
            })
            .unwrap();
        assert_eq!(saved.revision, 2);
        assert_eq!(saved.active_account_id.as_deref(), Some("123456"));
        assert_eq!(saved.accounts.len(), 1);
        assert!(saved.accounts[0].has_credentials);
        assert_eq!(saved.accounts[0].edition, "lite");

        // QQ revision stays isolated from Kugou mutations.
        assert_eq!(
            db.list_provider_accounts(AccountProvider::Qq)
                .unwrap()
                .revision,
            1
        );

        let (active, rev) = db.active_provider_account(AccountProvider::Kugou).unwrap();
        assert_eq!(rev, 2);
        let active = active.unwrap();
        assert!(active.secret_json.contains("super-secret-token"));
        assert!(!format!("{active:?}").contains("super-secret-token"));

        let cleared = db
            .clear_active_provider_account(AccountProvider::Kugou)
            .unwrap();
        assert_eq!(cleared.revision, 3);
        assert_eq!(cleared.active_account_id, None);

        let deleted = db
            .delete_provider_account(AccountProvider::Kugou, "123456")
            .unwrap();
        assert!(deleted.accounts.is_empty());
    }
}

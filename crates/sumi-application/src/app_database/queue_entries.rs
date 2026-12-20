use rand::seq::SliceRandom;
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

use super::{
    AppDatabase, DbError, DbResult, QueueEntryInput, QueueEntryRecord, QueueEntrySource,
    QueueEntryStatus, QueueMovePlacement, QueueMutationResult, QueueOnlineIdentity, QueuePlacement,
    QueueSourceAccess, QueueSourceSelection, media_id_for_path, now_epoch_secs_i64,
};

pub(super) const QUEUE_ORDER_KEY_STEP: i64 = 1_i64 << 32;

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredOnlineMetadata {
    #[serde(flatten)]
    provider: crate::track_metadata::ProviderTrackMetadata,
    display: crate::application::catalog::TrackDisplay,
}

#[derive(Debug, thiserror::Error)]
pub enum QueueEntryError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("Invalid queue input: {0}")]
    InvalidInput(String),
    #[error("Queue entry not found: {0}")]
    NotFound(String),
    #[error("Queue state conflict: {0}")]
    Conflict(String),
}

pub type QueueEntryResult<T> = Result<T, QueueEntryError>;

fn resolve_queue_source_access_tx(
    conn: &rusqlite::Connection,
    source: &QueueEntryInput,
) -> QueueEntryResult<QueueSourceAccess> {
    match source {
        QueueEntryInput::OnlinePending(_) => Ok(QueueSourceAccess::Public),
        QueueEntryInput::Path {
            selection:
                QueueSourceSelection::MediaServer {
                    server_id,
                    item_id,
                    revision,
                },
            online: None,
            ..
        } => {
            validate_media_server_queue_identity(server_id, item_id, *revision)?;
            let current_revision = conn
                .query_row(
                    "SELECT revision FROM media_servers WHERE server_id = ?1",
                    params![server_id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(|error| DbError::sqlite("validate queue media server", error))?
                .ok_or_else(|| {
                    QueueEntryError::NotFound(format!("Media server '{server_id}' does not exist"))
                })?;
            if current_revision <= 0 || current_revision as u64 != *revision {
                return Err(QueueEntryError::Conflict(format!(
                    "Media server '{server_id}' changed before queue insertion"
                )));
            }
            Ok(QueueSourceAccess::MediaServer {
                server_id: server_id.clone(),
                item_id: item_id.clone(),
                revision: *revision,
            })
        }
        QueueEntryInput::Path {
            selection: QueueSourceSelection::MediaServer { .. },
            online: Some(_),
            ..
        } => Err(QueueEntryError::InvalidInput(
            "Media-server queue identity cannot carry provider metadata".into(),
        )),
        QueueEntryInput::Path {
            path, selection, ..
        } => match selection {
            QueueSourceSelection::Public => Ok(QueueSourceAccess::Public),
            QueueSourceSelection::MediaServer { .. } => Err(QueueEntryError::InvalidInput(
                "Invalid media-server queue selection".into(),
            )),
            QueueSourceSelection::WebDavExplicit(source_key) => {
                let exists = conn
                    .query_row(
                        "SELECT 1 FROM webdav_sources WHERE source_key = ?1",
                        params![source_key],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|error| DbError::sqlite("validate queue WebDAV source", error))?
                    .is_some();
                if !exists {
                    return Err(QueueEntryError::NotFound(format!(
                        "WebDAV source '{source_key}' does not exist"
                    )));
                }
                Ok(QueueSourceAccess::WebDav {
                    source_key: source_key.clone(),
                })
            }
            QueueSourceSelection::WebDavInfer => {
                let source_keys =
                    super::webdav_sources::webdav_source_keys_for_media_path_tx(conn, path)
                        .map_err(QueueEntryError::from)?;
                match source_keys.as_slice() {
                    [] => Ok(QueueSourceAccess::Public),
                    [source_key] => Ok(QueueSourceAccess::WebDav {
                        source_key: source_key.clone(),
                    }),
                    _ => Err(QueueEntryError::InvalidInput(
                        "Queue entry has ambiguous WebDAV source ownership".into(),
                    )),
                }
            }
        },
    }
}

fn validate_media_server_queue_identity(
    server_id: &str,
    item_id: &str,
    revision: u64,
) -> QueueEntryResult<()> {
    if server_id.is_empty()
        || server_id.len() > 128
        || item_id.is_empty()
        || item_id.len() > 1024
        || revision == 0
        || revision > i64::MAX as u64
        || server_id.chars().any(char::is_control)
        || item_id.chars().any(char::is_control)
    {
        return Err(QueueEntryError::InvalidInput(
            "Media-server queue identity is invalid".into(),
        ));
    }
    Ok(())
}

type QueueSourceStorageFields<'a> = (
    Option<&'a str>,
    &'static str,
    Option<&'a str>,
    Option<&'a str>,
    Option<i64>,
);

fn queue_source_storage_fields(
    access: &QueueSourceAccess,
) -> QueueEntryResult<QueueSourceStorageFields<'_>> {
    match access {
        QueueSourceAccess::Public => Ok((None, "public", None, None, None)),
        QueueSourceAccess::WebDav { source_key } => {
            Ok((Some(source_key), "webdav", None, None, None))
        }
        QueueSourceAccess::MediaServer {
            server_id,
            item_id,
            revision,
        } => {
            validate_media_server_queue_identity(server_id, item_id, *revision)?;
            Ok((
                None,
                "media_server",
                Some(server_id),
                Some(item_id),
                Some(*revision as i64),
            ))
        }
        QueueSourceAccess::MissingWebDav => Err(QueueEntryError::InvalidInput(
            "A queue entry with a deleted WebDAV source cannot be inserted".into(),
        )),
    }
}

fn queue_entry_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueueEntryRecord> {
    let invalid = |column, message: String| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                message,
            )),
        )
    };
    let track_id: Option<crate::TrackId> = row.get(17)?;
    let user_id: Option<u64> = row.get(18)?;
    let metadata_json: Option<String> = row.get(19)?;
    let online = match track_id {
        Some(track_id) => {
            let StoredOnlineMetadata {
                provider: metadata,
                display,
            } = match metadata_json {
                Some(json) => {
                    serde_json::from_str::<StoredOnlineMetadata>(&json).map_err(|error| {
                        invalid(19, format!("Invalid queue provider metadata: {error}"))
                    })?
                }
                None => StoredOnlineMetadata {
                    provider: crate::track_metadata::ProviderTrackMetadata::for_track(track_id),
                    display: Default::default(),
                },
            };
            if !metadata.matches_track(track_id) || (user_id.is_some() && track_id.ncm().is_none())
            {
                return Err(invalid(
                    17,
                    "Queue provider identity does not match its metadata or account".into(),
                ));
            }
            Some(QueueOnlineIdentity {
                track_id,
                user_id,
                metadata,
                display,
            })
        }
        None if user_id.is_some() || metadata_json.is_some() => {
            return Err(invalid(
                17,
                "Queue provider metadata has no track identity".into(),
            ));
        }
        None => None,
    };
    let path: Option<String> = row.get(4)?;
    let source_key: Option<String> = row.get(5)?;
    let identity: String = row.get(6)?;
    let media_server_id: Option<String> = row.get(20)?;
    let media_server_item_id: Option<String> = row.get(21)?;
    let media_server_revision: Option<i64> = row.get(22)?;
    let access = match (identity.as_str(), source_key) {
        ("public", None)
            if media_server_id.is_none()
                && media_server_item_id.is_none()
                && media_server_revision.is_none() =>
        {
            QueueSourceAccess::Public
        }
        ("webdav", Some(source_key))
            if media_server_id.is_none()
                && media_server_item_id.is_none()
                && media_server_revision.is_none() =>
        {
            QueueSourceAccess::WebDav { source_key }
        }
        ("webdav", None)
            if media_server_id.is_none()
                && media_server_item_id.is_none()
                && media_server_revision.is_none() =>
        {
            QueueSourceAccess::MissingWebDav
        }
        ("media_server", None) => {
            let (Some(server_id), Some(item_id), Some(revision)) =
                (media_server_id, media_server_item_id, media_server_revision)
            else {
                return Err(invalid(20, "Incomplete media-server queue identity".into()));
            };
            if revision <= 0 {
                return Err(invalid(22, "Invalid media-server queue revision".into()));
            }
            validate_media_server_queue_identity(&server_id, &item_id, revision as u64)
                .map_err(|error| invalid(20, error.to_string()))?;
            QueueSourceAccess::MediaServer {
                server_id,
                item_id,
                revision: revision as u64,
            }
        }
        _ => return Err(invalid(6, "Invalid queue source access identity".into())),
    };
    let source = match (path, &access) {
        (None, QueueSourceAccess::MediaServer { .. }) if online.is_none() => {
            QueueEntrySource::MediaServer { access }
        }
        (Some(path), access) if !matches!(access, QueueSourceAccess::MediaServer { .. }) => {
            QueueEntrySource::Path {
                path,
                access: access.clone(),
                online,
            }
        }
        (None, QueueSourceAccess::Public) => QueueEntrySource::OnlinePending {
            online: online
                .ok_or_else(|| invalid(17, "Pending queue source has no track identity".into()))?,
        },
        _ => return Err(invalid(6, "Invalid pending queue source identity".into())),
    };
    Ok(QueueEntryRecord {
        source,
        queue_id: row.get(0)?,
        entry_id: row.get(1)?,
        position_index: row.get(2)?,
        shuffle_index: row.get(3)?,
        media_id: row.get(7)?,
        status: row.get(8)?,
        added_at_epoch_secs: row.get::<_, i64>(9)? as u64,
        updated_at_epoch_secs: row.get::<_, i64>(10)? as u64,
        title: row.get(11)?,
        artist: row.get(12)?,
        album: row.get(13)?,
        duration_secs: row.get(14)?,
        has_cover_art: row.get::<_, i64>(15)? != 0,
        external_artwork_url: row.get(16)?,
    })
}

const QUEUE_ENTRY_SELECT_WITH_METADATA: &str = r#"
    SELECT q.queue_id, q.entry_id, q.position_index, q.shuffle_index, q.source_path, q.source_key,
           q.source_identity, q.media_id, q.status, q.added_at, q.updated_at,
           COALESCE(m.title, q.online_title), COALESCE(m.artist, q.online_artist),
           COALESCE(m.album, q.online_album), COALESCE(m.duration_secs, q.online_duration),
           EXISTS (
               SELECT 1
               FROM cover_art_cache
               WHERE cover_art_cache.media_id = q.media_id
               LIMIT 1
           ) AS has_cover_art,
           COALESCE(m.external_artwork_url, q.online_artwork), q.track_id, q.online_user_id,
           q.online_provider_metadata, q.media_server_id, q.media_server_item_id,
           q.media_server_revision
    FROM playback_queue_entries q
    LEFT JOIN media_items m ON m.media_id = q.media_id
"#;

#[derive(Clone, Copy)]
enum QueueKeyPlacement {
    Start,
    Before(i64),
    After(i64),
    End,
}

fn queue_is_shuffled_tx(conn: &rusqlite::Connection, queue_id: &str) -> DbResult<bool> {
    conn.query_row(
        "SELECT COALESCE((SELECT shuffle_enabled FROM playback_queue_state WHERE queue_key = ?1), 0)",
        params![queue_id],
        |row| Ok(row.get::<_, i64>(0)? != 0),
    )
    .map_err(|source| DbError::sqlite("read queue shuffle state", source))
}

fn queue_cursor_tx(conn: &rusqlite::Connection, queue_id: &str) -> QueueEntryResult<Option<i64>> {
    conn.query_row(
        "SELECT current_entry_id FROM playback_queue_state WHERE queue_key = ?1",
        params![queue_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| DbError::sqlite("read queue cursor", error).into())
    .map(Option::flatten)
}

fn set_queue_shuffle_tx(
    tx: &rusqlite::Transaction<'_>,
    queue_id: &str,
    enabled: bool,
) -> QueueEntryResult<()> {
    tx.execute(
        "INSERT OR IGNORE INTO playback_queue_state (queue_key, updated_at) VALUES (?1, ?2)",
        params![queue_id, now_epoch_secs_i64()],
    )
    .map_err(|error| DbError::sqlite("create queue state", error))?;
    tx.execute(
        "UPDATE playback_queue_state SET shuffle_enabled = ?2, updated_at = ?3 WHERE queue_key = ?1",
        params![queue_id, enabled as i64, now_epoch_secs_i64()],
    )
    .map_err(|error| DbError::sqlite("persist queue shuffle state", error))?;
    Ok(())
}

fn queue_key_for_entry_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    entry_id: i64,
) -> QueueEntryResult<Option<i64>> {
    conn.query_row(
        &format!(
            "SELECT {column} FROM playback_queue_entries WHERE queue_id = ?1 AND entry_id = ?2"
        ),
        params![queue_id, entry_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| DbError::sqlite("find queue entry ordering key", error).into())
}

fn queue_key_extreme_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    aggregate: &str,
    excluded_entry_id: Option<i64>,
) -> QueueEntryResult<Option<i64>> {
    let exclusion = if excluded_entry_id.is_some() {
        " AND entry_id <> ?2"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {aggregate}({column}) FROM playback_queue_entries WHERE queue_id = ?1{exclusion}"
    );
    match excluded_entry_id {
        Some(entry_id) => conn.query_row(&sql, params![queue_id, entry_id], |row| row.get(0)),
        None => conn.query_row(&sql, params![queue_id], |row| row.get(0)),
    }
    .map_err(|error| DbError::sqlite("find queue key bound", error).into())
}

fn queue_key_neighbor_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    comparison: &str,
    anchor_key: i64,
    excluded_entry_id: Option<i64>,
) -> QueueEntryResult<Option<i64>> {
    let exclusion = if excluded_entry_id.is_some() {
        " AND entry_id <> ?3"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {}({column}) FROM playback_queue_entries WHERE queue_id = ?1 AND {column} {comparison} ?2{exclusion}",
        if comparison == "<" { "MAX" } else { "MIN" }
    );
    match excluded_entry_id {
        Some(entry_id) => conn.query_row(&sql, params![queue_id, anchor_key, entry_id], |row| {
            row.get(0)
        }),
        None => conn.query_row(&sql, params![queue_id, anchor_key], |row| row.get(0)),
    }
    .map_err(|error| DbError::sqlite("find adjacent queue key", error).into())
}

fn queue_key_bounds_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    placement: QueueKeyPlacement,
    excluded_entry_id: Option<i64>,
) -> QueueEntryResult<(Option<i64>, Option<i64>)> {
    match placement {
        QueueKeyPlacement::Start => Ok((
            None,
            queue_key_extreme_tx(conn, queue_id, column, "MIN", excluded_entry_id)?,
        )),
        QueueKeyPlacement::End => Ok((
            queue_key_extreme_tx(conn, queue_id, column, "MAX", excluded_entry_id)?,
            None,
        )),
        QueueKeyPlacement::Before(anchor_id) | QueueKeyPlacement::After(anchor_id) => {
            if Some(anchor_id) == excluded_entry_id {
                return Err(QueueEntryError::InvalidInput(
                    "Queue entry cannot be its own placement anchor".into(),
                ));
            }
            let anchor_key = queue_key_for_entry_tx(conn, queue_id, column, anchor_id)?
                .ok_or_else(|| {
                    QueueEntryError::NotFound(format!(
                        "Queue placement anchor {anchor_id} does not exist"
                    ))
                })?;
            if matches!(placement, QueueKeyPlacement::Before(_)) {
                let lower = queue_key_neighbor_tx(
                    conn,
                    queue_id,
                    column,
                    "<",
                    anchor_key,
                    excluded_entry_id,
                )?;
                Ok((lower, Some(anchor_key)))
            } else {
                let upper = queue_key_neighbor_tx(
                    conn,
                    queue_id,
                    column,
                    ">",
                    anchor_key,
                    excluded_entry_id,
                )?;
                Ok((Some(anchor_key), upper))
            }
        }
    }
}

fn reindex_queue_keys_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
) -> QueueEntryResult<()> {
    conn.execute(
        &format!(
            "WITH ranked AS MATERIALIZED (
                 SELECT entry_id,
                        (ROW_NUMBER() OVER (ORDER BY {column}, entry_id) - 1) * {QUEUE_ORDER_KEY_STEP} AS sparse_key
                 FROM playback_queue_entries WHERE queue_id = ?1
             )
             UPDATE playback_queue_entries
             SET {column} = (SELECT sparse_key FROM ranked WHERE ranked.entry_id = playback_queue_entries.entry_id),
                 updated_at = ?2
             WHERE queue_id = ?1"
        ),
        params![queue_id, now_epoch_secs_i64()],
    )
    .map_err(|error| DbError::sqlite("rebalance queue ordering keys", error))?;
    Ok(())
}

fn sparse_keys_between(lower: Option<i64>, upper: Option<i64>, count: usize) -> Option<Vec<i64>> {
    if count == 0 {
        return Some(Vec::new());
    }
    let count_wide = i128::try_from(count).ok()?;
    let step = i128::from(QUEUE_ORDER_KEY_STEP);
    let keys = match (lower, upper) {
        (Some(lower), Some(upper)) => {
            let distance = i128::from(upper) - i128::from(lower);
            if distance <= count_wide {
                return None;
            }
            (1..=count_wide)
                .map(|slot| i128::from(lower) + distance * slot / (count_wide + 1))
                .collect::<Vec<_>>()
        }
        (Some(lower), None) => (1..=count_wide)
            .map(|slot| i128::from(lower) + step * slot)
            .collect(),
        (None, Some(upper)) => (0..count_wide)
            .map(|slot| i128::from(upper) - step * (count_wide - slot))
            .collect(),
        (None, None) => (0..count_wide).map(|slot| step * slot).collect(),
    };
    keys.into_iter()
        .map(|key| i64::try_from(key).ok())
        .collect()
}

fn allocate_queue_keys_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    placement: QueueKeyPlacement,
    excluded_entry_id: Option<i64>,
    count: usize,
) -> QueueEntryResult<(Vec<i64>, bool)> {
    let mut rebalanced = false;
    for attempt in 0..=1 {
        let (lower, upper) =
            queue_key_bounds_tx(conn, queue_id, column, placement, excluded_entry_id)?;
        if let Some(keys) = sparse_keys_between(lower, upper, count) {
            return Ok((keys, rebalanced));
        }
        if attempt == 1 {
            break;
        }
        reindex_queue_keys_tx(conn, queue_id, column)?;
        rebalanced = true;
    }
    Err(DbError::Invariant("queue order-key gap remains exhausted after rebalance").into())
}

enum QueueNextAction<'entries> {
    Move(i64),
    Insert(&'entries QueueEntryInput),
}

/// Outcome of a single queue move inside a transaction.
#[derive(Clone, Copy, Debug)]
struct QueueMoveOutcome {
    rebalanced: bool,
    moved: bool,
}

fn queue_track_id_for_media_tx(
    conn: &rusqlite::Connection,
    media_id: &str,
) -> QueueEntryResult<Option<String>> {
    conn.query_row(
        "SELECT provider || ':' || track_id FROM online_track_sources WHERE media_id = ?1",
        params![media_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| DbError::sqlite("read queue track identity", error).into())
}

fn queue_entry_id_by_identity_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    order_column: &str,
    identity_column: &str,
    identity: &str,
    excluded_entry_id: Option<i64>,
) -> QueueEntryResult<Option<i64>> {
    let exclusion = excluded_entry_id
        .map(|_| " AND entry_id <> ?3")
        .unwrap_or_default();
    let sql = format!(
        "SELECT entry_id FROM playback_queue_entries
         WHERE queue_id = ?1 AND {identity_column} = ?2{exclusion}
         ORDER BY {order_column}, entry_id LIMIT 1"
    );
    let result = match excluded_entry_id {
        Some(entry_id) => conn.query_row(&sql, params![queue_id, identity, entry_id], |row| {
            row.get(0)
        }),
        None => conn.query_row(&sql, params![queue_id, identity], |row| row.get(0)),
    };
    result
        .optional()
        .map_err(|error| DbError::sqlite("find queued identity", error).into())
}

fn move_queue_entry_tx(
    tx: &rusqlite::Transaction<'_>,
    queue_id: &str,
    entry_id: i64,
    placement: QueueMovePlacement,
) -> QueueEntryResult<QueueMoveOutcome> {
    let shuffled = queue_is_shuffled_tx(tx, queue_id)?;
    let order_column = if shuffled {
        "shuffle_index"
    } else {
        "position_index"
    };
    let current_key =
        queue_key_for_entry_tx(tx, queue_id, order_column, entry_id)?.ok_or_else(|| {
            QueueEntryError::NotFound(format!("Queue entry {entry_id} does not exist"))
        })?;
    let current_entry_id = queue_cursor_tx(tx, queue_id)?;
    if placement == QueueMovePlacement::Next && current_entry_id == Some(entry_id) {
        return Err(QueueEntryError::Conflict(
            "Current queue entry cannot be moved to next".into(),
        ));
    }
    let key_placement = match placement {
        QueueMovePlacement::End => QueueKeyPlacement::End,
        QueueMovePlacement::Next => current_entry_id
            .map(QueueKeyPlacement::After)
            .unwrap_or(QueueKeyPlacement::Start),
        QueueMovePlacement::Before(anchor_id) => QueueKeyPlacement::Before(anchor_id),
    };
    let (keys, mut rebalanced) =
        allocate_queue_keys_tx(tx, queue_id, order_column, key_placement, Some(entry_id), 1)?;
    let key = keys[0];
    let position_key = if shuffled && placement == QueueMovePlacement::Next {
        let (keys, position_rebalanced) = allocate_queue_keys_tx(
            tx,
            queue_id,
            "position_index",
            current_entry_id
                .map(QueueKeyPlacement::After)
                .unwrap_or(QueueKeyPlacement::Start),
            Some(entry_id),
            1,
        )?;
        rebalanced |= position_rebalanced;
        Some(keys[0])
    } else if !shuffled {
        Some(key)
    } else {
        None
    };
    let already_at_position = if current_key == key {
        match position_key {
            Some(position) => {
                queue_key_for_entry_tx(tx, queue_id, "position_index", entry_id)? == Some(position)
            }
            None => true,
        }
    } else {
        false
    };
    tx.execute(
        &format!(
            "UPDATE playback_queue_entries
             SET {order_column} = ?3,
                 position_index = COALESCE(?4, position_index),
                 status = CASE
                     WHEN status = 'played'
                      AND entry_id <> COALESCE((SELECT current_entry_id FROM playback_queue_state WHERE queue_key = ?1), -1)
                      AND ?3 > COALESCE((
                          SELECT current.{order_column}
                          FROM playback_queue_state AS state
                          JOIN playback_queue_entries AS current
                            ON current.queue_id = state.queue_key
                           AND current.entry_id = state.current_entry_id
                          WHERE state.queue_key = ?1
                      ), ?3)
                     THEN 'queued'
                     ELSE status
                 END,
                 updated_at = ?5
             WHERE queue_id = ?1 AND entry_id = ?2"
        ),
        params![queue_id, entry_id, key, position_key, now_epoch_secs_i64()],
    )
    .map_err(|error| DbError::sqlite("move queue entry", error))?;
    Ok(QueueMoveOutcome {
        rebalanced,
        moved: !already_at_position,
    })
}

fn insert_queue_entries_tx(
    tx: &rusqlite::Transaction<'_>,
    queue_id: &str,
    entries: &[QueueEntryInput],
    placement: QueuePlacement,
) -> QueueEntryResult<QueueMutationResult> {
    if entries.is_empty() {
        return Ok(QueueMutationResult::default());
    }
    let shuffled = queue_is_shuffled_tx(tx, queue_id)?;
    let order_column = if shuffled {
        "shuffle_index"
    } else {
        "position_index"
    };
    let current_entry_id = if placement == QueuePlacement::Next {
        match queue_cursor_tx(tx, queue_id)? {
            Some(entry_id)
                if queue_key_for_entry_tx(tx, queue_id, "position_index", entry_id)?.is_some() =>
            {
                Some(entry_id)
            }
            _ => None,
        }
    } else {
        None
    };
    let insertion_placement = match placement {
        QueuePlacement::Next => current_entry_id
            .map(QueueKeyPlacement::After)
            .unwrap_or(QueueKeyPlacement::Start),
        QueuePlacement::End => QueueKeyPlacement::End,
        QueuePlacement::After(None) => QueueKeyPlacement::Start,
        QueuePlacement::After(Some(entry_id)) => QueueKeyPlacement::After(entry_id),
        QueuePlacement::Before(entry_id) => QueueKeyPlacement::Before(entry_id),
    };
    let key_placement = match placement {
        QueuePlacement::Next => insertion_placement,
        QueuePlacement::End => QueueKeyPlacement::End,
        QueuePlacement::After(None) => QueueKeyPlacement::Start,
        QueuePlacement::After(Some(entry_id)) => QueueKeyPlacement::After(entry_id),
        QueuePlacement::Before(entry_id) => QueueKeyPlacement::Before(entry_id),
    };
    let (order_keys, mut projection_requires_reload) = allocate_queue_keys_tx(
        tx,
        queue_id,
        order_column,
        key_placement,
        None,
        entries.len(),
    )?;
    let position_keys = if shuffled {
        let position_placement = if placement == QueuePlacement::Next {
            insertion_placement
        } else {
            QueueKeyPlacement::End
        };
        let (keys, position_rebalanced) = allocate_queue_keys_tx(
            tx,
            queue_id,
            "position_index",
            position_placement,
            None,
            entries.len(),
        )?;
        projection_requires_reload |= position_rebalanced;
        keys
    } else {
        order_keys.clone()
    };
    let now = now_epoch_secs_i64();
    let mut entry_ids = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let (source_path, online) = match entry {
            QueueEntryInput::Path {
                selection: QueueSourceSelection::MediaServer { .. },
                ..
            } => (None, None),
            QueueEntryInput::Path { path, online, .. } => (Some(path.as_str()), online.as_ref()),
            QueueEntryInput::OnlinePending(track) => (None, Some(track)),
        };
        let source_access = resolve_queue_source_access_tx(tx, entry)?;
        let (
            source_key,
            source_identity,
            media_server_id,
            media_server_item_id,
            media_server_revision,
        ) = queue_source_storage_fields(&source_access)?;
        let media_id = entry.media_path().map(media_id_for_path);
        let provider_metadata = online
            .map(|track| {
                if !track.provider_metadata.matches_track(track.track_id)
                    || (track.user_id.is_some() && track.track_id.ncm().is_none())
                {
                    return Err(QueueEntryError::InvalidInput(
                        "Queue provider identity does not match its metadata or account".into(),
                    ));
                }
                serde_json::to_string(&StoredOnlineMetadata {
                    provider: track.provider_metadata.clone(),
                    display: track.display.clone(),
                })
                .map_err(|error| {
                    QueueEntryError::Database(DbError::json(
                        "encode queue provider metadata",
                        error,
                    ))
                })
            })
            .transpose()?;
        tx.execute(
            r#"
            INSERT INTO playback_queue_entries
                (queue_id, position_index, shuffle_index, source_path, source_key,
                 source_identity, media_id, track_id, status, added_at, updated_at,
                 online_user_id, online_title, online_artist, online_album, online_duration, online_artwork,
                 online_provider_metadata, media_server_id, media_server_item_id, media_server_revision)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    COALESCE(?9, (SELECT provider || ':' || track_id
                     FROM online_track_sources WHERE media_id = ?7)),
                    'queued', ?8, ?8, COALESCE(?10, (SELECT active_user_id FROM ncm_account_state
                        WHERE state_key = 'active' AND EXISTS (SELECT 1 FROM online_track_sources WHERE media_id = ?7 AND provider = 'ncm'))),
                    ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
            "#,
            params![
                queue_id,
                position_keys[index],
                shuffled.then_some(order_keys[index]),
                source_path,
                source_key,
                source_identity,
                media_id,
                now,
                online.map(|track| track.track_id.to_string()),
                online.and_then(|track| track.user_id),
                online.map(|track| &track.title),
                online.map(|track| &track.artist),
                online.map(|track| &track.album),
                online.map(|track| track.duration_secs),
                online.and_then(|track| track.artwork_url.as_deref()),
                provider_metadata,
                media_server_id,
                media_server_item_id,
                media_server_revision,
            ],
        )
        .map_err(|error| DbError::sqlite("insert queue entry", error))?;
        entry_ids.push(tx.last_insert_rowid());
    }
    Ok(QueueMutationResult {
        entry_ids,
        projection_requires_reload,
    })
}

impl AppDatabase {
    pub fn queue_entry_by_id(
        &self,
        queue_id: &str,
        entry_id: i64,
    ) -> DbResult<Option<QueueEntryRecord>> {
        let conn = self.read_snapshot("reading queue entry by ID")?;
        let sql =
            format!("{QUEUE_ENTRY_SELECT_WITH_METADATA} WHERE q.queue_id = ?1 AND q.entry_id = ?2");
        conn.query_row(&sql, params![queue_id, entry_id], queue_entry_from_row)
            .optional()
            .map_err(|source| DbError::sqlite("read queue entry by ID", source))
    }

    /// Unordered projection for distinct occurrence IDs in a single read snapshot.
    pub(crate) fn queue_entries_by_ids(
        &self,
        queue_id: &str,
        ids: &[i64],
    ) -> DbResult<Vec<QueueEntryRecord>> {
        let conn = self.read_snapshot("reading changed queue entries")?;
        let mut entries = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "{QUEUE_ENTRY_SELECT_WITH_METADATA} WHERE q.queue_id = ? AND q.entry_id IN ({placeholders})"
            );
            let mut statement = conn
                .prepare_cached(&sql)
                .map_err(|error| DbError::sqlite("prepare changed queue entries", error))?;
            let params = std::iter::once(&queue_id as &dyn rusqlite::ToSql)
                .chain(chunk.iter().map(|id| id as &dyn rusqlite::ToSql));
            let rows = statement
                .query_map(rusqlite::params_from_iter(params), queue_entry_from_row)
                .map_err(|error| DbError::sqlite("read changed queue entries", error))?;
            for row in rows {
                entries.push(
                    row.map_err(|error| DbError::sqlite("decode changed queue entry", error))?,
                );
            }
        }
        Ok(entries)
    }

    pub fn queue_entry_exists(&self, queue_id: &str, entry_id: i64) -> DbResult<bool> {
        let conn = self.read_snapshot("checking whether a queue entry exists")?;
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM playback_queue_entries WHERE queue_id = ?1 AND entry_id = ?2)",
            params![queue_id, entry_id],
            |row| Ok(row.get::<_, i64>(0)? != 0),
        )
        .map_err(|source| DbError::sqlite("check whether a queue entry exists", source))
    }

    pub fn refresh_queue_entry_source(
        &self,
        queue_id: &str,
        entry_id: i64,
        expected_source_path: Option<&str>,
        source_path: &str,
    ) -> QueueEntryResult<bool> {
        let media_id = media_id_for_path(source_path);
        let updated_at = now_epoch_secs_i64();
        let conn = self.connection("refreshing queue entry source")?;
        let updated = conn
            .execute(
                r#"
                UPDATE playback_queue_entries
                SET source_path = ?3,
                    media_id = ?4,
                    track_id = COALESCE(track_id, (SELECT provider || ':' || track_id
                                FROM online_track_sources WHERE media_id = ?4)),
                    updated_at = ?5
                WHERE queue_id = ?1 AND entry_id = ?2 AND source_path IS ?6
                "#,
                params![
                    queue_id,
                    entry_id,
                    source_path,
                    media_id,
                    updated_at,
                    expected_source_path
                ],
            )
            .map_err(|error| DbError::sqlite("refresh queue entry source", error))?;
        Ok(updated != 0)
    }

    pub fn queue_entry_at_position(
        &self,
        queue_id: &str,
        position_index: i64,
    ) -> QueueEntryResult<Option<QueueEntryRecord>> {
        let conn = self.read_snapshot("reading queue entry at position")?;
        let order_column = if queue_is_shuffled_tx(&conn, queue_id)? {
            "shuffle_index"
        } else {
            "position_index"
        };
        let sql = format!(
            r#"
            {}
            WHERE q.queue_id = ?1
            ORDER BY q.{order_column} ASC, q.entry_id ASC
            LIMIT 1 OFFSET ?2
            "#,
            QUEUE_ENTRY_SELECT_WITH_METADATA
        );
        conn.query_row(
            &sql,
            params![queue_id, position_index],
            queue_entry_from_row,
        )
        .optional()
        .map_err(|error| DbError::sqlite("read queue entry at position", error).into())
    }

    pub fn replace_queue_entries(
        &self,
        queue_id: &str,
        entries: &[String],
    ) -> QueueEntryResult<()> {
        let inputs = entries
            .iter()
            .cloned()
            .map(|source_path| {
                QueueEntryInput::path(source_path, QueueSourceSelection::WebDavInfer)
            })
            .collect::<Vec<_>>();
        self.replace_queue_entries_with_sources(queue_id, &inputs)
    }

    pub fn replace_queue_entries_with_sources(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
    ) -> QueueEntryResult<()> {
        self.replace_online_queue(queue_id, entries, None)
            .map(|_| ())
    }

    pub fn replace_online_queue(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
        heartbeat_user: Option<u64>,
    ) -> QueueEntryResult<Vec<i64>> {
        let mut conn = self.connection("replacing queue entries")?;
        let tx = conn
            .transaction()
            .map_err(|error| DbError::sqlite("start queue replacement transaction", error))?;
        tx.execute(
            "DELETE FROM playback_queue_entries WHERE queue_id = ?1",
            params![queue_id],
        )
        .map_err(|error| DbError::sqlite("clear queue entries before replacement", error))?;
        tx.execute(
            "UPDATE playback_queue_state SET current_entry_id = NULL, heartbeat_user_id = NULL WHERE queue_key = ?1",
            params![queue_id],
        )
        .map_err(|error| DbError::sqlite("clear queue cursor before replacement", error))?;
        if heartbeat_user.is_some() {
            set_queue_shuffle_tx(&tx, queue_id, false)?;
        }
        let inserted = insert_queue_entries_tx(&tx, queue_id, entries, QueuePlacement::End)?;

        tx.execute(
            "UPDATE playback_queue_state SET heartbeat_user_id = ?2 WHERE queue_key = ?1",
            params![queue_id, heartbeat_user],
        )
        .map_err(|error| DbError::sqlite("set replacement queue account", error))?;

        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue replacement", error))?;
        Ok(inserted.entry_ids)
    }

    pub fn append_queue_entry(&self, queue_id: &str, source_path: &str) -> QueueEntryResult<()> {
        self.append_queue_entry_with_source(
            queue_id,
            &QueueEntryInput::path(source_path, QueueSourceSelection::WebDavInfer),
        )
    }

    pub fn append_queue_entry_with_source(
        &self,
        queue_id: &str,
        entry: &QueueEntryInput,
    ) -> QueueEntryResult<()> {
        self.append_queue_entries_with_sources(queue_id, std::slice::from_ref(entry))
    }

    pub fn append_queue_entries(&self, queue_id: &str, entries: &[String]) -> QueueEntryResult<()> {
        let inputs = entries
            .iter()
            .cloned()
            .map(|source_path| {
                QueueEntryInput::path(source_path, QueueSourceSelection::WebDavInfer)
            })
            .collect::<Vec<_>>();
        self.append_queue_entries_with_sources(queue_id, &inputs)
    }

    pub fn append_queue_entries_with_sources(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
    ) -> QueueEntryResult<()> {
        let mut conn = self.connection("appending queue entries")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue append transaction", error))?;
        insert_queue_entries_tx(&tx, queue_id, entries, QueuePlacement::End)?;

        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue append", error))?;
        Ok(())
    }

    pub fn insert_queue_entries_with_sources(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
        placement: QueuePlacement,
    ) -> QueueEntryResult<QueueMutationResult> {
        let mut conn = self.connection("inserting queue entries")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue insertion transaction", error))?;
        let result = insert_queue_entries_tx(&tx, queue_id, entries, placement)?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue insertion", error))?;
        Ok(result)
    }

    pub fn insert_or_move_queue_entries_next_with_sources(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
        move_single_existing: bool,
    ) -> QueueEntryResult<QueueMutationResult> {
        if entries.is_empty() {
            return Ok(QueueMutationResult::default());
        }
        let mut conn = self.connection("inserting or moving queue entries")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue insertion transaction", error))?;
        let shuffled = queue_is_shuffled_tx(&tx, queue_id)?;
        let order_column = if shuffled {
            "shuffle_index"
        } else {
            "position_index"
        };
        let cursor = queue_cursor_tx(&tx, queue_id)?;
        let mut seen = HashSet::with_capacity(entries.len());
        let mut actions = Vec::with_capacity(entries.len());
        for entry in entries {
            resolve_queue_source_access_tx(&tx, entry)?;
            let (identity_column, identity) = match entry {
                QueueEntryInput::OnlinePending(track)
                | QueueEntryInput::Path {
                    online: Some(track),
                    ..
                } => ("track_id", track.track_id.to_string()),
                QueueEntryInput::Path {
                    selection:
                        QueueSourceSelection::MediaServer {
                            server_id, item_id, ..
                        },
                    ..
                } => (
                    "length(CAST(media_server_id AS BLOB)) || ':' || media_server_id || ':' || media_server_item_id",
                    format!("{}:{}:{}", server_id.len(), server_id, item_id),
                ),
                QueueEntryInput::Path {
                    path, online: None, ..
                } => {
                    let media_id = media_id_for_path(path);
                    match queue_track_id_for_media_tx(&tx, &media_id)? {
                        Some(track_id) => ("track_id", track_id),
                        None => ("media_id", media_id),
                    }
                }
            };
            if !seen.insert(format!("{identity_column}:{identity}")) {
                continue;
            }
            let existing = queue_entry_id_by_identity_tx(
                &tx,
                queue_id,
                order_column,
                identity_column,
                &identity,
                None,
            )?;
            if let Some(existing) = existing {
                if move_single_existing {
                    let movable = match cursor {
                        Some(cursor) => queue_entry_id_by_identity_tx(
                            &tx,
                            queue_id,
                            order_column,
                            identity_column,
                            &identity,
                            Some(cursor),
                        )?,
                        None => Some(existing),
                    };
                    if let Some(entry_id) = movable {
                        actions.push(QueueNextAction::Move(entry_id));
                    }
                }
            } else {
                actions.push(QueueNextAction::Insert(entry));
            }
        }
        let mut result = QueueMutationResult {
            entry_ids: Vec::with_capacity(actions.len()),
            projection_requires_reload: false,
        };
        for action in actions.into_iter().rev() {
            let entry_id = match action {
                QueueNextAction::Move(entry_id) => {
                    let outcome =
                        move_queue_entry_tx(&tx, queue_id, entry_id, QueueMovePlacement::Next)?;
                    // An entry that already occupies the next slot stays there; the move is a no-op
                    // and only a rebalance may still require a projection reload.
                    result.projection_requires_reload |= outcome.rebalanced;
                    entry_id
                }
                QueueNextAction::Insert(entry) => {
                    let inserted = insert_queue_entries_tx(
                        &tx,
                        queue_id,
                        std::slice::from_ref(entry),
                        QueuePlacement::Next,
                    )?;
                    result.projection_requires_reload |= inserted.projection_requires_reload;
                    inserted.entry_ids[0]
                }
            };
            result.entry_ids.push(entry_id);
        }
        result.entry_ids.reverse();
        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue insertion", error))?;
        Ok(result)
    }

    pub fn move_queue_entry(
        &self,
        queue_id: &str,
        entry_id: i64,
        placement: QueueMovePlacement,
    ) -> QueueEntryResult<bool> {
        let mut conn = self.connection("moving queue entry")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue move transaction", error))?;
        let outcome = move_queue_entry_tx(&tx, queue_id, entry_id, placement)?;
        if !outcome.moved {
            // Dropping the transaction rolls back any rebalance, matching the rejected-move contract.
            return Err(QueueEntryError::Conflict(
                "Queue entry is already at the requested position".into(),
            ));
        }
        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue move", error))?;
        Ok(outcome.rebalanced)
    }

    pub fn remove_queue_entry(&self, queue_id: &str, entry_id: i64) -> QueueEntryResult<()> {
        let mut conn = self.connection("removing queue entry")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue removal transaction", error))?;
        tx.execute(
            "DELETE FROM playback_queue_entries WHERE queue_id = ?1 AND entry_id = ?2",
            params![queue_id, entry_id],
        )
        .map_err(|error| DbError::sqlite("remove queue entry", error))?;
        tx.execute(
            "UPDATE playback_queue_state SET current_entry_id = NULL, heartbeat_user_id = NULL WHERE queue_key = ?1 AND current_entry_id = ?2",
            params![queue_id, entry_id],
        )
        .map_err(|error| DbError::sqlite("clear removed queue cursor", error))?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue removal", error))?;
        Ok(())
    }

    pub fn clear_queue(&self, queue_id: &str) -> QueueEntryResult<()> {
        let mut conn = self.connection("clearing queue")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue clear transaction", error))?;
        tx.execute(
            "DELETE FROM playback_queue_entries WHERE queue_id = ?1",
            params![queue_id],
        )
        .map_err(|error| DbError::sqlite("clear queue entries", error))?;
        tx.execute(
            "UPDATE playback_queue_state SET current_entry_id = NULL, heartbeat_user_id = NULL WHERE queue_key = ?1",
            params![queue_id],
        )
        .map_err(|error| DbError::sqlite("clear queue cursor", error))?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue clear", error))?;
        Ok(())
    }

    pub fn list_queue_entries(&self, queue_id: &str) -> DbResult<Vec<QueueEntryRecord>> {
        let conn = self.read_snapshot("listing queue entries")?;
        let order_column = if queue_is_shuffled_tx(&conn, queue_id)? {
            "shuffle_index"
        } else {
            "position_index"
        };
        let sql = format!(
            r#"
            {}
            WHERE q.queue_id = ?1
            ORDER BY q.{order_column} ASC, q.entry_id ASC
            "#,
            QUEUE_ENTRY_SELECT_WITH_METADATA
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|source| DbError::sqlite("prepare queue entries query", source))?;

        let rows = stmt
            .query_map(params![queue_id], queue_entry_from_row)
            .map_err(|source| DbError::sqlite("query queue entries", source))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|source| DbError::sqlite("decode queue entries", source))
    }

    pub(crate) fn first_queue_entry_for_path(
        &self,
        queue_id: &str,
        source_path: &str,
    ) -> DbResult<Option<QueueEntryRecord>> {
        let conn = self.read_snapshot("finding queue entry by path")?;
        let order_column = if queue_is_shuffled_tx(&conn, queue_id)? {
            "shuffle_index"
        } else {
            "position_index"
        };
        let sql = format!(
            "{QUEUE_ENTRY_SELECT_WITH_METADATA}
             WHERE q.entry_id = (
                 SELECT candidate.entry_id
                 FROM playback_queue_entries candidate
                 INDEXED BY idx_cleanup_playback_queue_entries_source_path
                 WHERE candidate.queue_id = ?1
                   AND candidate.source_path COLLATE MEDIA_PATH = ?2
                 ORDER BY candidate.{order_column}, candidate.entry_id
                 LIMIT 1
             )"
        );
        conn.query_row(&sql, params![queue_id, source_path], queue_entry_from_row)
            .optional()
            .map_err(|source| DbError::sqlite("find queue entry by path", source))
    }

    pub fn peek_next_queue_entry(
        &self,
        queue_id: &str,
        after_entry_id: Option<i64>,
    ) -> DbResult<Option<QueueEntryRecord>> {
        let conn = self.read_snapshot("peeking next queue entry")?;
        let order_column = if queue_is_shuffled_tx(&conn, queue_id)? {
            "shuffle_index"
        } else {
            "position_index"
        };

        let query_with_cursor = format!(
            r#"
            {}
            WHERE q.queue_id = ?1
              AND q.status IN ('queued', 'preloading')
              AND q.{order_column} > (
                  SELECT q2.{order_column}
                  FROM playback_queue_entries q2
                  WHERE q2.queue_id = ?1 AND q2.entry_id = ?2
              )
            ORDER BY q.{order_column} ASC, q.entry_id ASC
            LIMIT 1
            "#,
            QUEUE_ENTRY_SELECT_WITH_METADATA
        );

        let query_without_cursor = format!(
            r#"
            {}
            WHERE q.queue_id = ?1
              AND q.status IN ('queued', 'preloading')
            ORDER BY q.{order_column} ASC, q.entry_id ASC
            LIMIT 1
            "#,
            QUEUE_ENTRY_SELECT_WITH_METADATA
        );

        let result = if let Some(entry_id) = after_entry_id {
            conn.query_row(
                &query_with_cursor,
                params![queue_id, entry_id],
                queue_entry_from_row,
            )
        } else {
            conn.query_row(
                &query_without_cursor,
                params![queue_id],
                queue_entry_from_row,
            )
        };

        result
            .optional()
            .map_err(|source| DbError::sqlite("peek next queue entry", source))
    }

    pub fn peek_previous_queue_entry(
        &self,
        queue_id: &str,
        before_entry_id: Option<i64>,
    ) -> DbResult<Option<QueueEntryRecord>> {
        let Some(entry_id) = before_entry_id else {
            return Ok(None);
        };

        let conn = self.read_snapshot("peeking previous queue entry")?;
        let order_column = if queue_is_shuffled_tx(&conn, queue_id)? {
            "shuffle_index"
        } else {
            "position_index"
        };
        conn.query_row(
            &format!(
                r#"
            {QUEUE_ENTRY_SELECT_WITH_METADATA}
            WHERE q.queue_id = ?1
              AND q.{order_column} < (
                  SELECT q2.{order_column}
                  FROM playback_queue_entries q2
                  WHERE q2.queue_id = ?1 AND q2.entry_id = ?2
              )
            ORDER BY q.{order_column} DESC, q.entry_id DESC
            LIMIT 1
            "#
            ),
            params![queue_id, entry_id],
            queue_entry_from_row,
        )
        .optional()
        .map_err(|source| DbError::sqlite("peek previous queue entry", source))
    }

    pub fn shuffle_entries(&self, queue_id: &str) -> QueueEntryResult<()> {
        self.shuffle_entries_with_current(queue_id, None)
    }

    pub fn shuffle_entries_with_current(
        &self,
        queue_id: &str,
        current_entry_id: Option<i64>,
    ) -> QueueEntryResult<()> {
        let mut conn = self.connection("shuffling queue entries")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue shuffle transaction", error))?;

        let mut entries = {
            let mut stmt = tx
                .prepare(
                    r#"
                    SELECT entry_id
                    FROM playback_queue_entries
                    WHERE queue_id = ?1
                    ORDER BY position_index ASC, entry_id ASC
                    "#,
                )
                .map_err(|error| DbError::sqlite("prepare queue shuffle query", error))?;

            stmt.query_map(params![queue_id], |row| row.get::<_, i64>(0))
                .map_err(|error| DbError::sqlite("query queue entries for shuffle", error))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| DbError::sqlite("decode queue entries for shuffle", error))?
        };

        let cursor = current_entry_id.or(queue_cursor_tx(&tx, queue_id)?);
        let current = cursor.and_then(|entry_id| {
            entries
                .iter()
                .position(|candidate| *candidate == entry_id)
                .map(|index| entries.remove(index))
        });
        let original = entries.clone();
        entries.shuffle(&mut rand::thread_rng());
        if entries.len() > 1 && entries == original {
            entries.swap(0, 1);
        }
        if let Some(current) = current {
            entries.insert(0, current);
        }

        let now = now_epoch_secs_i64();
        for (index, entry_id) in entries.iter().enumerate() {
            let shuffle_key = i64::try_from(index)
                .ok()
                .and_then(|index| index.checked_mul(QUEUE_ORDER_KEY_STEP))
                .ok_or_else(|| {
                    QueueEntryError::InvalidInput(
                        "Queue is too large for sparse shuffle keys".into(),
                    )
                })?;
            tx.execute(
                r#"
                UPDATE playback_queue_entries
                SET shuffle_index = ?3,
                    updated_at = ?4
                WHERE queue_id = ?1 AND entry_id = ?2
                "#,
                params![queue_id, entry_id, shuffle_key, now],
            )
            .map_err(|error| DbError::sqlite("update queue shuffle index", error))?;
        }
        set_queue_shuffle_tx(&tx, queue_id, true)?;

        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue shuffle", error))?;
        Ok(())
    }

    pub fn unshuffle_entries(&self, queue_id: &str) -> QueueEntryResult<()> {
        let mut conn = self.connection("unshuffling queue entries")?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| DbError::sqlite("start queue unshuffle transaction", error))?;
        tx.execute(
            r#"
            UPDATE playback_queue_entries
            SET shuffle_index = NULL,
                updated_at = ?2
            WHERE queue_id = ?1
            "#,
            params![queue_id, now_epoch_secs_i64()],
        )
        .map_err(|error| DbError::sqlite("clear queue shuffle indexes", error))?;
        set_queue_shuffle_tx(&tx, queue_id, false)?;
        tx.commit()
            .map_err(|error| DbError::sqlite("commit queue unshuffle", error))?;
        Ok(())
    }

    pub fn reset_queue_cycle_for_repeat_all(
        &self,
        queue_id: &str,
    ) -> DbResult<Option<QueueEntryRecord>> {
        let conn = self.connection("resetting queue cycle for repeat all")?;
        conn.execute(
            r#"
            UPDATE playback_queue_entries
            SET status = 'queued',
                updated_at = ?2
            WHERE queue_id = ?1
              AND status IN ('played', 'playing', 'preloading')
            "#,
            params![queue_id, now_epoch_secs_i64()],
        )
        .map_err(|source| DbError::sqlite("reset queue cycle for repeat all", source))?;
        drop(conn);

        self.peek_next_queue_entry(queue_id, None)
    }

    pub fn mark_queue_entry_status(
        &self,
        queue_id: &str,
        entry_id: i64,
        status: QueueEntryStatus,
    ) -> DbResult<()> {
        let conn = self.connection("updating queue entry status")?;
        conn.execute(
            r#"
            UPDATE playback_queue_entries
            SET status = ?3,
                updated_at = ?4
            WHERE queue_id = ?1 AND entry_id = ?2
            "#,
            params![queue_id, entry_id, status.as_db_str(), now_epoch_secs_i64()],
        )
        .map_err(|source| DbError::sqlite("update queue entry status", source))?;
        Ok(())
    }

    pub fn requeue_preloading_entry(&self, queue_id: &str, entry_id: i64) -> DbResult<bool> {
        let conn = self.connection("requeueing preloading queue entry")?;
        let updated = conn
            .execute(
                r#"
                UPDATE playback_queue_entries
                SET status = 'queued', updated_at = ?3
                WHERE queue_id = ?1 AND entry_id = ?2 AND status = 'preloading'
                "#,
                params![queue_id, entry_id, now_epoch_secs_i64()],
            )
            .map_err(|source| DbError::sqlite("requeue failed preload entry", source))?;
        Ok(updated > 0)
    }

    pub fn mark_queue_entry_playing(&self, queue_id: &str, entry_id: i64) -> DbResult<()> {
        let mut conn = self.connection("marking queue entry as playing")?;
        let tx = conn
            .transaction()
            .map_err(|source| DbError::sqlite("start queue status transaction", source))?;
        let now = now_epoch_secs_i64();

        tx.execute(
            r#"
            UPDATE playback_queue_entries
            SET status = 'queued',
                updated_at = ?3
            WHERE queue_id = ?1
              AND entry_id <> ?2
              AND status IN ('playing', 'preloading')
            "#,
            params![queue_id, entry_id, now],
        )
        .map_err(|source| DbError::sqlite("clear active queue entries", source))?;

        tx.execute(
            r#"
            UPDATE playback_queue_entries
            SET status = 'playing',
                updated_at = ?3
            WHERE queue_id = ?1 AND entry_id = ?2
            "#,
            params![queue_id, entry_id, now],
        )
        .map_err(|source| DbError::sqlite("mark queue entry as playing", source))?;

        tx.commit()
            .map_err(|source| DbError::sqlite("commit queue status transaction", source))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{AppDatabase, QueueEntryError, QueueEntryInput, QueueSourceSelection};

    #[test]
    fn changed_queue_entries_span_batches_and_filter_by_queue() {
        let db = AppDatabase::in_memory().unwrap();
        let paths = (0..1001).map(|i| format!("{i}.wav")).collect::<Vec<_>>();
        db.append_queue_entries("active", &paths).unwrap();
        let mut ids = db
            .list_queue_entries("active")
            .unwrap()
            .into_iter()
            .map(|e| e.entry_id)
            .collect::<Vec<_>>();
        ids.reverse();
        let mut rows = db
            .queue_entries_by_ids("active", &ids)
            .unwrap()
            .into_iter()
            .map(|e| e.entry_id)
            .collect::<Vec<_>>();
        ids.sort();
        rows.sort();
        assert_eq!(rows, ids);
        assert!(db.queue_entries_by_ids("other", &ids).unwrap().is_empty());
    }

    #[test]
    fn queue_mutations_distinguish_database_errors_from_queue_semantics() {
        let db = AppDatabase::in_memory().unwrap();
        let entry = QueueEntryInput::path(
            "song.flac",
            QueueSourceSelection::WebDavExplicit("missing-source".into()),
        );

        assert!(matches!(
            db.append_queue_entry_with_source("active", &entry),
            Err(QueueEntryError::NotFound(_))
        ));

        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE playback_queue_state")
            .unwrap();
        assert!(matches!(
            db.append_queue_entry("active", "song.flac"),
            Err(QueueEntryError::Database(super::DbError::Sqlite { .. }))
        ));
    }
}

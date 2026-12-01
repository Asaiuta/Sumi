use rand::seq::SliceRandom;
use rusqlite::{params, OptionalExtension};
use std::collections::HashSet;

use super::{
    media_id_for_path, now_epoch_secs_i64, AppDatabase, DbError, DbResult, QueueEntryInput,
    QueueEntryRecord, QueueEntrySource, QueueEntryStatus, QueueMovePlacement, QueueMutationResult,
    QueueOnlineIdentity, QueuePlacement, QueueSourceAccess, QueueSourceSelection,
};

pub(super) const QUEUE_ORDER_KEY_STEP: i64 = 1_i64 << 32;

fn resolve_queue_source_key_tx(
    conn: &rusqlite::Connection,
    source: &QueueEntryInput,
) -> Result<(Option<String>, &'static str), String> {
    match source {
        QueueEntryInput::OnlinePending(_) => Ok((None, "public")),
        QueueEntryInput::Path {
            path, selection, ..
        } => match selection {
            QueueSourceSelection::Public => Ok((None, "public")),
            QueueSourceSelection::WebDavExplicit(source_key) => {
                let exists = conn
                    .query_row(
                        "SELECT 1 FROM webdav_sources WHERE source_key = ?1",
                        params![source_key],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|error| format!("Failed to validate queue WebDAV source: {error}"))?
                    .is_some();
                if !exists {
                    return Err(format!("WebDAV source '{}' does not exist", source_key));
                }
                Ok((Some(source_key.clone()), "webdav"))
            }
            QueueSourceSelection::WebDavInfer => {
                let source_keys =
                    super::webdav_sources::webdav_source_keys_for_media_path_tx(conn, path)?;
                match source_keys.as_slice() {
                    [] => Ok((None, "infer")),
                    [source_key] => Ok((Some(source_key.clone()), "webdav")),
                    _ => Err("Queue entry has ambiguous WebDAV source ownership".to_string()),
                }
            }
        },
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
            let metadata = match metadata_json {
                Some(json) => {
                    serde_json::from_str::<crate::track_metadata::ProviderTrackMetadata>(&json)
                        .map_err(|error| {
                            invalid(19, format!("Invalid queue provider metadata: {error}"))
                        })?
                }
                None => crate::track_metadata::ProviderTrackMetadata::for_track(track_id),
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
    let path: String = row.get(4)?;
    let source_key: Option<String> = row.get(5)?;
    let identity: String = row.get(6)?;
    let access = match (identity.as_str(), source_key) {
        ("public", None) => QueueSourceAccess::Public,
        ("infer", None) => QueueSourceAccess::InferWebDav,
        ("webdav", Some(source_key)) => QueueSourceAccess::WebDav { source_key },
        ("webdav", None) => QueueSourceAccess::MissingWebDav,
        _ => return Err(invalid(6, "Invalid queue source access identity".into())),
    };
    let source = if path.is_empty() {
        if access != QueueSourceAccess::Public {
            return Err(invalid(
                6,
                "Pending online queue source must use public access".into(),
            ));
        }
        QueueEntrySource::OnlinePending {
            online: online
                .ok_or_else(|| invalid(17, "Pending queue source has no track identity".into()))?,
        }
    } else {
        QueueEntrySource::Path {
            path,
            access,
            online,
        }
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
           q.online_provider_metadata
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

fn queue_cursor_tx(conn: &rusqlite::Connection, queue_id: &str) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT current_entry_id FROM playback_queue_state WHERE queue_key = ?1",
        params![queue_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| format!("Failed to read queue cursor: {error}"))
    .map(Option::flatten)
}

fn set_queue_shuffle_tx(
    tx: &rusqlite::Transaction<'_>,
    queue_id: &str,
    enabled: bool,
) -> Result<(), String> {
    tx.execute(
        "INSERT OR IGNORE INTO playback_queue_state (queue_key, updated_at) VALUES (?1, ?2)",
        params![queue_id, now_epoch_secs_i64()],
    )
    .map_err(|error| format!("Failed to create queue state: {error}"))?;
    tx.execute(
        "UPDATE playback_queue_state SET shuffle_enabled = ?2, updated_at = ?3 WHERE queue_key = ?1",
        params![queue_id, enabled as i64, now_epoch_secs_i64()],
    )
    .map_err(|error| format!("Failed to persist queue shuffle state: {error}"))?;
    Ok(())
}

fn queue_key_for_entry_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    entry_id: i64,
) -> Result<Option<i64>, String> {
    conn.query_row(
        &format!(
            "SELECT {column} FROM playback_queue_entries WHERE queue_id = ?1 AND entry_id = ?2"
        ),
        params![queue_id, entry_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| format!("Failed to find queue entry {entry_id}: {error}"))
}

fn queue_key_extreme_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    aggregate: &str,
    excluded_entry_id: Option<i64>,
) -> Result<Option<i64>, String> {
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
    .map_err(|error| format!("Failed to find queue key bound: {error}"))
}

fn queue_key_neighbor_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    comparison: &str,
    anchor_key: i64,
    excluded_entry_id: Option<i64>,
) -> Result<Option<i64>, String> {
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
    .map_err(|error| format!("Failed to find adjacent queue key: {error}"))
}

fn queue_key_bounds_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    column: &str,
    placement: QueueKeyPlacement,
    excluded_entry_id: Option<i64>,
) -> Result<(Option<i64>, Option<i64>), String> {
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
                return Err("Queue entry cannot be its own placement anchor".to_string());
            }
            let anchor_key = queue_key_for_entry_tx(conn, queue_id, column, anchor_id)?
                .ok_or_else(|| format!("Queue placement anchor {anchor_id} does not exist"))?;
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
) -> Result<(), String> {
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
    .map_err(|error| format!("Failed to rebalance queue order keys: {error}"))?;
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
) -> Result<(Vec<i64>, bool), String> {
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
    Err("Queue order-key gap is still exhausted after rebalance".to_string())
}

enum QueueNextAction<'entries> {
    Move(i64),
    Insert(&'entries QueueEntryInput),
}

fn queue_track_id_for_media_tx(
    conn: &rusqlite::Connection,
    media_id: &str,
) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT provider || ':' || track_id FROM online_track_sources WHERE media_id = ?1",
        params![media_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| format!("Failed to read queue track identity: {error}"))
}

fn queue_entry_id_by_identity_tx(
    conn: &rusqlite::Connection,
    queue_id: &str,
    order_column: &str,
    identity_column: &str,
    identity: &str,
    excluded_entry_id: Option<i64>,
) -> Result<Option<i64>, String> {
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
        .map_err(|error| format!("Failed to find queued identity: {error}"))
}

fn move_queue_entry_tx(
    tx: &rusqlite::Transaction<'_>,
    queue_id: &str,
    entry_id: i64,
    placement: QueueMovePlacement,
) -> Result<bool, String> {
    let shuffled = queue_is_shuffled_tx(tx, queue_id).map_err(|error| error.to_string())?;
    let order_column = if shuffled {
        "shuffle_index"
    } else {
        "position_index"
    };
    let current_key = queue_key_for_entry_tx(tx, queue_id, order_column, entry_id)?
        .ok_or_else(|| format!("Queue entry {entry_id} does not exist"))?;
    let current_entry_id = queue_cursor_tx(tx, queue_id)?;
    if placement == QueueMovePlacement::Next && current_entry_id == Some(entry_id) {
        return Err("Current queue entry cannot be moved to next".to_string());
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
    if current_key == key
        && position_key.is_none_or(|position| {
            queue_key_for_entry_tx(tx, queue_id, "position_index", entry_id)
                .ok()
                .flatten()
                == Some(position)
        })
    {
        return Err("Queue entry is already at the requested position".to_string());
    }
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
    .map_err(|error| format!("Failed to move queue entry {entry_id}: {error}"))?;
    Ok(rebalanced)
}

fn insert_queue_entries_tx(
    tx: &rusqlite::Transaction<'_>,
    queue_id: &str,
    entries: &[QueueEntryInput],
    placement: QueuePlacement,
) -> Result<QueueMutationResult, String> {
    if entries.is_empty() {
        return Ok(QueueMutationResult::default());
    }
    let shuffled = queue_is_shuffled_tx(tx, queue_id).map_err(|error| error.to_string())?;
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
            QueueEntryInput::Path { path, online, .. } => (path.as_str(), online.as_ref()),
            QueueEntryInput::OnlinePending(track) => ("", Some(track)),
        };
        let (source_key, source_identity) = resolve_queue_source_key_tx(tx, entry)?;
        let media_id = entry.media_path().map(media_id_for_path);
        let provider_metadata = online
            .map(|track| {
                if !track.provider_metadata.matches_track(track.track_id)
                    || (track.user_id.is_some() && track.track_id.ncm().is_none())
                {
                    return Err(
                        "Queue provider identity does not match its metadata or account"
                            .to_string(),
                    );
                }
                serde_json::to_string(&track.provider_metadata)
                    .map_err(|error| format!("Could not encode queue provider metadata: {error}"))
            })
            .transpose()?;
        tx.execute(
            r#"
            INSERT INTO playback_queue_entries
                (queue_id, position_index, shuffle_index, source_path, source_key,
                 source_identity, media_id, track_id, status, added_at, updated_at,
                 online_user_id, online_title, online_artist, online_album, online_duration, online_artwork,
                 online_provider_metadata)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    COALESCE(?9, (SELECT provider || ':' || track_id
                     FROM online_track_sources WHERE media_id = ?7)),
                    'queued', ?8, ?8, COALESCE(?10, (SELECT active_user_id FROM ncm_account_state
                        WHERE state_key = 'active' AND EXISTS (SELECT 1 FROM online_track_sources WHERE media_id = ?7 AND provider = 'ncm'))),
                    ?11, ?12, ?13, ?14, ?15, ?16)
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
            ],
        )
        .map_err(|error| format!("Failed to insert queue entry: {error}"))?;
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
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "reading queue entry by ID",
        })?;
        let sql =
            format!("{QUEUE_ENTRY_SELECT_WITH_METADATA} WHERE q.queue_id = ?1 AND q.entry_id = ?2");
        conn.query_row(&sql, params![queue_id, entry_id], queue_entry_from_row)
            .optional()
            .map_err(|source| DbError::sqlite("read queue entry by ID", source))
    }

    pub fn queue_entry_exists(&self, queue_id: &str, entry_id: i64) -> DbResult<bool> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "checking whether a queue entry exists",
        })?;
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
    ) -> Result<bool, String> {
        let media_id = media_id_for_path(source_path);
        let updated_at = now_epoch_secs_i64();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let updated = conn
            .execute(
                r#"
                UPDATE playback_queue_entries
                SET source_path = ?3,
                    media_id = ?4,
                    track_id = COALESCE(track_id, (SELECT provider || ':' || track_id
                                FROM online_track_sources WHERE media_id = ?4)),
                    updated_at = ?5
                WHERE queue_id = ?1 AND entry_id = ?2 AND source_path = ?6
                "#,
                params![
                    queue_id,
                    entry_id,
                    source_path,
                    media_id,
                    updated_at,
                    expected_source_path.unwrap_or_default()
                ],
            )
            .map_err(|error| format!("Failed to refresh queue entry {entry_id}: {error}"))?;
        Ok(updated != 0)
    }

    pub fn queue_entry_at_position(
        &self,
        queue_id: &str,
        position_index: i64,
    ) -> Result<Option<QueueEntryRecord>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let order_column =
            if queue_is_shuffled_tx(&conn, queue_id).map_err(|error| error.to_string())? {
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
        .map_err(|e| {
            format!(
                "Failed to read queue entry at position {}: {}",
                position_index, e
            )
        })
    }

    pub fn replace_queue_entries(&self, queue_id: &str, entries: &[String]) -> Result<(), String> {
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
    ) -> Result<(), String> {
        self.replace_online_queue(queue_id, entries, None)
            .map(|_| ())
    }

    pub fn replace_online_queue(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
        heartbeat_user: Option<u64>,
    ) -> Result<Vec<i64>, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start queue transaction: {}", e))?;
        tx.execute(
            "DELETE FROM playback_queue_entries WHERE queue_id = ?1",
            params![queue_id],
        )
        .map_err(|e| format!("Failed to clear queue entries: {}", e))?;
        tx.execute(
            "UPDATE playback_queue_state SET current_entry_id = NULL, heartbeat_user_id = NULL WHERE queue_key = ?1",
            params![queue_id],
        )
        .map_err(|e| format!("Failed to clear queue cursor: {e}"))?;
        if heartbeat_user.is_some() {
            set_queue_shuffle_tx(&tx, queue_id, false)?;
        }
        let inserted = insert_queue_entries_tx(&tx, queue_id, entries, QueuePlacement::End)?;

        tx.execute(
            "UPDATE playback_queue_state SET heartbeat_user_id = ?2 WHERE queue_key = ?1",
            params![queue_id, heartbeat_user],
        )
        .map_err(|e| e.to_string())?;

        tx.commit()
            .map_err(|e| format!("Failed to commit queue transaction: {}", e))?;
        Ok(inserted.entry_ids)
    }

    pub fn append_queue_entry(&self, queue_id: &str, source_path: &str) -> Result<(), String> {
        self.append_queue_entry_with_source(
            queue_id,
            &QueueEntryInput::path(source_path, QueueSourceSelection::WebDavInfer),
        )
    }

    pub fn append_queue_entry_with_source(
        &self,
        queue_id: &str,
        entry: &QueueEntryInput,
    ) -> Result<(), String> {
        self.append_queue_entries_with_sources(queue_id, std::slice::from_ref(entry))
    }

    pub fn append_queue_entries(&self, queue_id: &str, entries: &[String]) -> Result<(), String> {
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
    ) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| format!("Failed to start queue append transaction: {}", e))?;
        insert_queue_entries_tx(&tx, queue_id, entries, QueuePlacement::End)?;

        tx.commit()
            .map_err(|e| format!("Failed to commit queue append transaction: {}", e))?;
        Ok(())
    }

    pub fn insert_queue_entries_with_sources(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
        placement: QueuePlacement,
    ) -> Result<QueueMutationResult, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start queue insertion transaction: {error}"))?;
        let result = insert_queue_entries_tx(&tx, queue_id, entries, placement)?;
        tx.commit()
            .map_err(|error| format!("Failed to commit queue insertion: {error}"))?;
        Ok(result)
    }

    pub fn insert_or_move_queue_entries_next_with_sources(
        &self,
        queue_id: &str,
        entries: &[QueueEntryInput],
        move_single_existing: bool,
    ) -> Result<QueueMutationResult, String> {
        if entries.is_empty() {
            return Ok(QueueMutationResult::default());
        }
        let mut conn = self.conn.lock().map_err(|error| error.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start queue insertion transaction: {error}"))?;
        let shuffled = queue_is_shuffled_tx(&tx, queue_id).map_err(|error| error.to_string())?;
        let order_column = if shuffled {
            "shuffle_index"
        } else {
            "position_index"
        };
        let cursor = queue_cursor_tx(&tx, queue_id)?;
        let mut seen = HashSet::with_capacity(entries.len());
        let mut actions = Vec::with_capacity(entries.len());
        for entry in entries {
            resolve_queue_source_key_tx(&tx, entry)?;
            let (identity_column, identity) = match entry {
                QueueEntryInput::OnlinePending(track)
                | QueueEntryInput::Path {
                    online: Some(track),
                    ..
                } => ("track_id", track.track_id.to_string()),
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
                    result.projection_requires_reload |=
                        move_queue_entry_tx(&tx, queue_id, entry_id, QueueMovePlacement::Next)?;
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
            .map_err(|error| format!("Failed to commit queue insertion: {error}"))?;
        Ok(result)
    }

    pub fn move_queue_entry(
        &self,
        queue_id: &str,
        entry_id: i64,
        placement: QueueMovePlacement,
    ) -> Result<bool, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start queue move transaction: {error}"))?;
        let rebalanced = move_queue_entry_tx(&tx, queue_id, entry_id, placement)?;
        tx.commit()
            .map_err(|error| format!("Failed to commit queue move: {error}"))?;
        Ok(rebalanced)
    }

    pub fn remove_queue_entry(&self, queue_id: &str, entry_id: i64) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start queue remove transaction: {error}"))?;
        tx.execute(
            "DELETE FROM playback_queue_entries WHERE queue_id = ?1 AND entry_id = ?2",
            params![queue_id, entry_id],
        )
        .map_err(|e| format!("Failed to remove queue entry: {}", e))?;
        tx.execute(
            "UPDATE playback_queue_state SET current_entry_id = NULL, heartbeat_user_id = NULL WHERE queue_key = ?1 AND current_entry_id = ?2",
            params![queue_id, entry_id],
        )
        .map_err(|e| format!("Failed to clear removed queue cursor: {e}"))?;
        tx.commit()
            .map_err(|error| format!("Failed to commit queue remove: {error}"))?;
        Ok(())
    }

    pub fn clear_queue(&self, queue_id: &str) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start queue clear transaction: {error}"))?;
        tx.execute(
            "DELETE FROM playback_queue_entries WHERE queue_id = ?1",
            params![queue_id],
        )
        .map_err(|e| format!("Failed to clear queue: {}", e))?;
        tx.execute(
            "UPDATE playback_queue_state SET current_entry_id = NULL, heartbeat_user_id = NULL WHERE queue_key = ?1",
            params![queue_id],
        )
        .map_err(|error| format!("Failed to clear queue cursor: {error}"))?;
        tx.commit()
            .map_err(|error| format!("Failed to commit queue clear: {error}"))?;
        Ok(())
    }

    pub fn list_queue_entries(&self, queue_id: &str) -> DbResult<Vec<QueueEntryRecord>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "listing queue entries",
        })?;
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
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "finding queue entry by path",
        })?;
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
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "peeking next queue entry",
        })?;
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

        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "peeking previous queue entry",
        })?;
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

    pub fn shuffle_entries(&self, queue_id: &str) -> Result<(), String> {
        self.shuffle_entries_with_current(queue_id, None)
    }

    pub fn shuffle_entries_with_current(
        &self,
        queue_id: &str,
        current_entry_id: Option<i64>,
    ) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| format!("Failed to start shuffle transaction: {}", e))?;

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
                .map_err(|e| format!("Failed to prepare shuffle query: {}", e))?;
            let rows = stmt
                .query_map(params![queue_id], |row| row.get::<_, i64>(0))
                .map_err(|e| format!("Failed to query shuffle entries: {}", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("Failed to decode shuffle entries: {}", e))?;
            rows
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
                .ok_or_else(|| "Queue is too large for sparse shuffle keys".to_string())?;
            tx.execute(
                r#"
                UPDATE playback_queue_entries
                SET shuffle_index = ?3,
                    updated_at = ?4
                WHERE queue_id = ?1 AND entry_id = ?2
                "#,
                params![queue_id, entry_id, shuffle_key, now],
            )
            .map_err(|e| format!("Failed to update shuffle index: {}", e))?;
        }
        set_queue_shuffle_tx(&tx, queue_id, true)?;

        tx.commit()
            .map_err(|e| format!("Failed to commit shuffle transaction: {}", e))?;
        Ok(())
    }

    pub fn unshuffle_entries(&self, queue_id: &str) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| format!("Failed to start unshuffle transaction: {error}"))?;
        tx.execute(
            r#"
            UPDATE playback_queue_entries
            SET shuffle_index = NULL,
                updated_at = ?2
            WHERE queue_id = ?1
            "#,
            params![queue_id, now_epoch_secs_i64()],
        )
        .map_err(|e| format!("Failed to clear shuffle indexes: {}", e))?;
        set_queue_shuffle_tx(&tx, queue_id, false)?;
        tx.commit()
            .map_err(|error| format!("Failed to commit unshuffle: {error}"))?;
        Ok(())
    }

    pub fn reset_queue_cycle_for_repeat_all(
        &self,
        queue_id: &str,
    ) -> DbResult<Option<QueueEntryRecord>> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "resetting queue cycle for repeat all",
        })?;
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
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "updating queue entry status",
        })?;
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
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "requeueing preloading queue entry",
        })?;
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
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned {
            context: "marking queue entry as playing",
        })?;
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

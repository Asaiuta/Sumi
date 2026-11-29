use rusqlite::{params, Connection};

use super::{
    cleanup_execute, media_id_for_path, now_epoch_secs_i64, LibraryCleanupReport,
    LibraryCleanupTarget,
};

pub(super) fn stage_cleanup_dependencies(
    conn: &Connection,
    unique_targets: &[LibraryCleanupTarget],
) -> Result<Vec<i64>, String> {
    {
        let mut identity_insert = conn
            .prepare("INSERT OR IGNORE INTO temp.library_cleanup_identities(identity) VALUES (?1)")
            .map_err(|error| {
                format!("Failed to prepare library cleanup identity insert: {error}")
            })?;
        let mut media_id_insert = conn
            .prepare("INSERT OR IGNORE INTO temp.library_cleanup_media_ids(media_id) VALUES (?1)")
            .map_err(|error| format!("Failed to prepare library cleanup media insert: {error}"))?;

        for target in unique_targets {
            identity_insert
                .execute([media_id_for_path(&target.media_id)])
                .map_err(|error| {
                    format!(
                        "Failed to stage cleanup identity for '{}': {error}",
                        target.media_id
                    )
                })?;
            identity_insert
                .execute([media_id_for_path(&target.source_path)])
                .map_err(|error| {
                    format!(
                        "Failed to stage cleanup path for '{}': {error}",
                        target.source_path
                    )
                })?;
            media_id_insert
                .execute([target.media_id.as_str()])
                .map_err(|error| {
                    format!(
                        "Failed to stage cleanup media ID '{}': {error}",
                        target.media_id
                    )
                })?;
        }
    }

    cleanup_execute(
        conn,
        r#"
        INSERT OR IGNORE INTO temp.library_cleanup_session_ids(session_id)
        SELECT session_id
        FROM playback_sessions INDEXED BY idx_cleanup_playback_sessions_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        UNION
        SELECT session_id
        FROM playback_sessions INDEXED BY idx_cleanup_playback_sessions_source_path
        WHERE source_path COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        UNION
        SELECT session_id
        FROM playback_history INDEXED BY idx_cleanup_playback_history_media_id
        WHERE session_id IS NOT NULL
          AND media_id COLLATE MEDIA_PATH IN (
              SELECT identity FROM temp.library_cleanup_identities
          )
        UNION
        SELECT session_id
        FROM playback_history INDEXED BY idx_cleanup_playback_history_source_path
        WHERE session_id IS NOT NULL
          AND source_path COLLATE MEDIA_PATH IN (
              SELECT identity FROM temp.library_cleanup_identities
          )
        "#,
        "Failed to stage playback sessions for cleanup",
    )?;

    cleanup_execute(
        conn,
        r#"
        INSERT OR IGNORE INTO temp.library_cleanup_removed_queue_entries(queue_id, entry_id)
        SELECT queue_id, entry_id
        FROM playback_queue_entries INDEXED BY idx_cleanup_playback_queue_entries_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        UNION
        SELECT queue_id, entry_id
        FROM playback_queue_entries INDEXED BY idx_cleanup_playback_queue_entries_source_path
        WHERE source_path COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to stage playback queue entries for cleanup",
    )?;

    cleanup_execute(
        conn,
        r#"
        INSERT OR IGNORE INTO temp.library_cleanup_playlist_ids(playlist_id)
        SELECT playlist_id
        FROM local_playlist_items INDEXED BY idx_cleanup_local_playlist_items_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        UNION
        SELECT playlist_id
        FROM local_playlists INDEXED BY idx_cleanup_local_playlists_cover_media_id
        WHERE cover_media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to stage local playlists for cleanup",
    )?;

    cleanup_execute(
        conn,
        r#"
        INSERT OR IGNORE INTO temp.library_cleanup_queue_state_keys(queue_key)
        SELECT queue_key
        FROM playback_queue_state INDEXED BY idx_cleanup_playback_queue_state_current_path
        WHERE current_track_path COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        UNION
        SELECT queue_key
        FROM playback_queue_state INDEXED BY idx_cleanup_playback_queue_state_pending_path
        WHERE pending_track_path COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        UNION
        SELECT state.queue_key
        FROM temp.library_cleanup_removed_queue_entries AS removed
        JOIN playback_queue_state AS state
          ON state.queue_key = removed.queue_id
         AND state.current_entry_id = removed.entry_id
        "#,
        "Failed to stage playback queue state for cleanup",
    )?;

    let removed_session_ids = {
        let mut statement = conn
            .prepare(
                r#"
                SELECT session_id
                FROM playback_sessions
                WHERE session_id IN (
                    SELECT session_id FROM temp.library_cleanup_session_ids
                )
                ORDER BY session_id
                "#,
            )
            .map_err(|error| format!("Failed to prepare removed session lookup: {error}"))?;
        let session_ids = statement
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(|error| format!("Failed to query removed sessions: {error}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("Failed to decode removed sessions: {error}"))?;
        session_ids
    };
    Ok(removed_session_ids)
}

pub(super) fn remove_cleanup_playback_dependents(
    conn: &Connection,
    report: &mut LibraryCleanupReport,
    mut removed_session_ids: Vec<i64>,
) -> Result<(), String> {
    report.removed_analysis_task_count = cleanup_execute(
        conn,
        r#"
        DELETE FROM analysis_tasks INDEXED BY idx_cleanup_analysis_tasks_source_path
        WHERE source_path COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete analysis tasks",
    )?;

    for (sql, context) in [
        (
            r#"
            DELETE FROM playback_history INDEXED BY idx_cleanup_playback_history_media_id
            WHERE media_id COLLATE MEDIA_PATH IN (
                SELECT identity FROM temp.library_cleanup_identities
            )
            "#,
            "Failed to delete playback history by media ID",
        ),
        (
            r#"
            DELETE FROM playback_history INDEXED BY idx_cleanup_playback_history_source_path
            WHERE source_path COLLATE MEDIA_PATH IN (
                SELECT identity FROM temp.library_cleanup_identities
            )
            "#,
            "Failed to delete playback history by source path",
        ),
        (
            r#"
            DELETE FROM playback_history INDEXED BY idx_cleanup_playback_history_session_id
            WHERE session_id IN (
                SELECT session_id FROM temp.library_cleanup_session_ids
            )
            "#,
            "Failed to delete history for matched sessions",
        ),
    ] {
        report.removed_history_count += cleanup_execute(conn, sql, context)?;
    }

    report.removed_session_count = cleanup_execute(
        conn,
        r#"
        DELETE FROM playback_sessions
        WHERE session_id IN (
            SELECT session_id FROM temp.library_cleanup_session_ids
        )
        "#,
        "Failed to delete playback sessions",
    )?;
    report.removed_session_ids.append(&mut removed_session_ids);

    report.removed_queue_entry_count = cleanup_execute(
        conn,
        r#"
        DELETE FROM playback_queue_entries INDEXED BY idx_cleanup_playback_queue_entries_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete playback queue entries by media ID",
    )?;
    report.removed_queue_entry_count += cleanup_execute(
        conn,
        r#"
        DELETE FROM playback_queue_entries INDEXED BY idx_cleanup_playback_queue_entries_source_path
        WHERE source_path COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete playback queue entries by source path",
    )?;

    report.cleared_queue_state_count =
        conn.execute(
            r#"
            UPDATE playback_queue_state
            SET current_entry_id = CASE
                    WHEN current_track_path COLLATE MEDIA_PATH IN (
                        SELECT identity FROM temp.library_cleanup_identities
                    ) OR EXISTS (
                        SELECT 1
                        FROM temp.library_cleanup_removed_queue_entries AS removed
                        WHERE removed.queue_id = playback_queue_state.queue_key
                          AND removed.entry_id = playback_queue_state.current_entry_id
                    ) THEN NULL
                    ELSE current_entry_id
                END,
                current_track_path = CASE
                    WHEN current_track_path COLLATE MEDIA_PATH IN (
                        SELECT identity FROM temp.library_cleanup_identities
                    ) OR EXISTS (
                        SELECT 1
                        FROM temp.library_cleanup_removed_queue_entries AS removed
                        WHERE removed.queue_id = playback_queue_state.queue_key
                          AND removed.entry_id = playback_queue_state.current_entry_id
                    ) THEN NULL
                    ELSE current_track_path
                END,
                pending_track_path = CASE
                    WHEN pending_track_path COLLATE MEDIA_PATH IN (
                        SELECT identity FROM temp.library_cleanup_identities
                    ) THEN NULL
                    ELSE pending_track_path
                END,
                needs_preload = CASE
                    WHEN current_track_path COLLATE MEDIA_PATH IN (
                        SELECT identity FROM temp.library_cleanup_identities
                    ) OR pending_track_path COLLATE MEDIA_PATH IN (
                        SELECT identity FROM temp.library_cleanup_identities
                    ) OR EXISTS (
                        SELECT 1
                        FROM temp.library_cleanup_removed_queue_entries AS removed
                        WHERE removed.queue_id = playback_queue_state.queue_key
                          AND removed.entry_id = playback_queue_state.current_entry_id
                    ) THEN 0
                    ELSE needs_preload
                END,
                pending_ready = CASE
                    WHEN pending_track_path COLLATE MEDIA_PATH IN (
                        SELECT identity FROM temp.library_cleanup_identities
                    ) THEN 0
                    ELSE pending_ready
                END,
                updated_at = ?1
            WHERE queue_key IN (
                SELECT queue_key FROM temp.library_cleanup_queue_state_keys
            )
            "#,
            params![now_epoch_secs_i64()],
        )
        .map_err(|error| format!("Failed to clear matching queue state: {error}"))? as u64;

    report.removed_playlist_item_count = cleanup_execute(
        conn,
        r#"
        DELETE FROM local_playlist_items INDEXED BY idx_cleanup_local_playlist_items_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete local playlist items",
    )?;
    report.cleared_playlist_cover_count =
        conn.execute(
            r#"
            UPDATE local_playlists INDEXED BY idx_cleanup_local_playlists_cover_media_id
            SET cover_media_id = NULL
            WHERE cover_media_id COLLATE MEDIA_PATH IN (
                SELECT identity FROM temp.library_cleanup_identities
            )
            "#,
            [],
        )
        .map_err(|error| format!("Failed to clear local playlist covers: {error}"))? as u64;

    cleanup_execute(
        conn,
        r#"
        WITH ordered_items AS MATERIALIZED (
            SELECT item.rowid AS row_id,
                   ROW_NUMBER() OVER (
                       PARTITION BY item.playlist_id
                       ORDER BY item.position_index ASC, item.added_at DESC, item.media_id ASC
                   ) - 1 AS new_position
            FROM local_playlist_items AS item
            WHERE item.playlist_id IN (
                SELECT playlist_id FROM temp.library_cleanup_playlist_ids
            )
        )
        UPDATE local_playlist_items
        SET position_index = (
            SELECT ordered_items.new_position
            FROM ordered_items
            WHERE ordered_items.row_id = local_playlist_items.rowid
        )
        WHERE rowid IN (SELECT row_id FROM ordered_items)
          AND position_index <> (
              SELECT ordered_items.new_position
              FROM ordered_items
              WHERE ordered_items.row_id = local_playlist_items.rowid
          )
        "#,
        "Failed to reindex affected local playlists",
    )?;
    conn.execute(
        r#"
        UPDATE local_playlists
        SET updated_at = ?1
        WHERE playlist_id IN (
            SELECT playlist_id FROM temp.library_cleanup_playlist_ids
        )
        "#,
        params![now_epoch_secs_i64()],
    )
    .map_err(|error| format!("Failed to update cleaned local playlists: {error}"))?;

    Ok(())
}

pub(super) fn remove_cleanup_library_dependents(
    conn: &Connection,
    report: &mut LibraryCleanupReport,
) -> Result<(), String> {
    report.removed_ncm_source_count = cleanup_execute(
        conn,
        r#"
        DELETE FROM online_track_sources INDEXED BY idx_cleanup_online_track_sources_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete NCM sources by media ID",
    )?;
    report.removed_ncm_source_count += cleanup_execute(
        conn,
        r#"
        DELETE FROM online_track_sources INDEXED BY idx_cleanup_online_track_sources_source_path
        WHERE source_path COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete NCM sources by source path",
    )?;

    report.removed_cover_art_count = cleanup_execute(
        conn,
        r#"
        DELETE FROM cover_art_cache INDEXED BY idx_cleanup_cover_art_cache_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete cover art cache entries",
    )?;

    cleanup_execute(
        conn,
        r#"
        DELETE FROM library_root_memberships INDEXED BY idx_cleanup_library_root_memberships_media_id
        WHERE media_id COLLATE MEDIA_PATH IN (
            SELECT identity FROM temp.library_cleanup_identities
        )
        "#,
        "Failed to delete library memberships",
    )?;

    report.removed_media_count = cleanup_execute(
        conn,
        r#"
        DELETE FROM media_items
        WHERE media_id IN (
            SELECT media_id FROM temp.library_cleanup_media_ids
        )
        "#,
        "Failed to delete media items",
    )?;

    Ok(())
}

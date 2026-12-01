use super::*;

#[test]
fn in_memory_database_initializes_schema_and_enforces_foreign_keys() {
    let db = AppDatabase::in_memory().unwrap();
    let conn = db.conn.lock().unwrap();
    // Exercise the public database constructor, including its connection settings.
    // Schema layout assertions belong to schema::tests.
    let error = conn
        .execute(
            "INSERT INTO local_playlist_items (playlist_id, media_id, position_index, added_at)
             VALUES ('missing-playlist', 'missing-media', 0, 0)",
            [],
        )
        .unwrap_err();
    assert!(
        matches!(
            &error,
            rusqlite::Error::SqliteFailure(code, _)
                if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
        ),
        "expected foreign-key rejection, got {error}"
    );
}

#[test]
fn startup_gc_removes_old_rows_and_marks_stale_sessions() {
    let db = AppDatabase::in_memory().unwrap();
    let now = now_epoch_secs_i64();
    let old = now - 31 * 24 * 3600;
    let recent = now - 60;
    let stale_started = now - 25 * 3600;

    let snapshot = PlaybackRuntimeSnapshot {
        position_secs: Some(0.0),
        duration_secs: Some(180.0),
        volume: Some(0.5),
        device_id: None,
        exclusive_mode: false,
    };
    let stale_session_id = db
        .start_playback_session("D:/music/stale.flac", "playing", &snapshot)
        .unwrap();
    db.append_playback_history(
        Some(stale_session_id),
        "D:/music/stale.flac",
        "play",
        Some(1.0),
        None,
    )
    .unwrap();

    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE playback_sessions SET started_at = ?1, updated_at = ?1 WHERE session_id = ?2",
            params![stale_started, stale_session_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE playback_history SET event_at = ?1 WHERE session_id = ?2",
            params![recent, stale_session_id],
        )
        .unwrap();
        conn.execute(
                r#"
                INSERT INTO playback_history (session_id, media_id, source_path, event_type, event_at, position_secs, payload_json)
                VALUES (NULL, NULL, 'D:/music/old.flac', 'old', ?1, NULL, NULL)
                "#,
                params![old],
            )
            .unwrap();
        conn.execute(
                r#"
                INSERT INTO analysis_tasks
                    (task_id, task_type, source_path, status, store_result, created_at, updated_at, result_json, error_text)
                VALUES
                    (1, 'scan_loudness', 'old-success.flac', 'success', 1, ?1, ?1, NULL, NULL),
                    (2, 'scan_loudness', 'old-running.flac', 'running', 1, ?1, ?1, NULL, NULL),
                    (3, 'scan_loudness', 'recent-error.flac', 'error', 1, ?2, ?2, NULL, NULL)
                "#,
                params![old, recent],
            )
            .unwrap();
        conn.execute(
                r#"
                INSERT INTO cover_art_cache (cover_art_id, media_id, mime_type, image_bytes, byte_len, created_at)
                VALUES ('orphan', 'missing-media', 'image/png', x'0102', 2, ?1)
                "#,
                params![old],
            )
            .unwrap_or_else(|_| {
                conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
                conn.execute(
                    r#"
                    INSERT INTO cover_art_cache (cover_art_id, media_id, mime_type, image_bytes, byte_len, created_at)
                    VALUES ('orphan', 'missing-media', 'image/png', x'0102', 2, ?1)
                    "#,
                    params![old],
                )
                .unwrap();
                conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
                1
            });
    }

    db.gc_on_startup().unwrap();

    let conn = db.conn.lock().unwrap();
    let old_history_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM playback_history WHERE source_path = 'D:/music/old.flac'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_history_count, 0);

    let referenced_history_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM playback_history WHERE session_id = ?1",
            params![stale_session_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(referenced_history_count, 1);

    let (status, ended_at): (String, Option<i64>) = conn
        .query_row(
            "SELECT status, ended_at FROM playback_sessions WHERE session_id = ?1",
            params![stale_session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "abandoned");
    assert!(ended_at.is_some());

    let old_terminal_tasks: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM analysis_tasks WHERE task_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_terminal_tasks, 0);
    let kept_tasks: i64 = conn
        .query_row("SELECT COUNT(*) FROM analysis_tasks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept_tasks, 2);

    let orphan_cover_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM cover_art_cache WHERE cover_art_id = 'orphan'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(orphan_cover_count, 0);
}

#[test]
fn file_backed_database_enables_wal_with_normal_synchronous_mode() {
    let db_path = std::env::temp_dir().join(format!(
        "audio_engine_app_db_wal_{}_{}.db",
        std::process::id(),
        now_epoch_secs_i64()
    ));
    let db = AppDatabase::open(&db_path).unwrap();
    let conn = db.conn.lock().unwrap();
    let mode: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode.to_lowercase(), "wal");
    let synchronous: i64 = conn
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap();
    assert_eq!(synchronous, 1);
    drop(conn);
    drop(db);
    let _ = fs::remove_file(&db_path);
    let _ = fs::remove_file(db_path.with_extension("db-wal"));
    let _ = fs::remove_file(db_path.with_extension("db-shm"));
}

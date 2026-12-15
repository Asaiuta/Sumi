use super::*;

#[test]
fn queue_entry_read_preserves_absence_and_sqlite_cause() {
    let db = AppDatabase::in_memory().unwrap();
    assert!(matches!(db.queue_entry_by_id("active", 999), Ok(None)));

    db.conn
        .lock()
        .unwrap()
        .execute_batch("ALTER TABLE playback_queue_entries RENAME TO broken_queue_entries")
        .unwrap();
    let error = db.queue_entry_by_id("active", 999).unwrap_err();
    match error {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "read queue entry by ID");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }
}

#[test]
fn queue_listing_preserves_empty_results_and_sqlite_source() {
    let db = AppDatabase::in_memory().unwrap();
    assert!(db.list_queue_entries("active").unwrap().is_empty());
    assert!(!db.queue_entry_exists("active", 999).unwrap());

    db.conn
        .lock()
        .unwrap()
        .execute_batch("ALTER TABLE playback_queue_entries RENAME TO broken_queue_entries")
        .unwrap();
    match db.list_queue_entries("active").unwrap_err() {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "prepare queue entries query");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }
    match db.queue_entry_exists("active", 999).unwrap_err() {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "check whether a queue entry exists");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }
}

#[test]
fn queue_snapshot_distinguishes_absence_stale_entry_and_database_failure() {
    let db = AppDatabase::in_memory().unwrap();
    assert!(db.get_queue_snapshot().unwrap().is_none());

    db.upsert_queue_snapshot(Some(999), Some("D:/missing.wav"), None, false, false)
        .unwrap();
    let snapshot = db.get_queue_snapshot().unwrap().unwrap();
    assert_eq!(snapshot.current_entry_id, Some(999));
    assert!(!db.queue_entry_exists("active", 999).unwrap());

    db.conn
        .lock()
        .unwrap()
        .execute_batch("ALTER TABLE playback_queue_state RENAME TO broken_queue_state")
        .unwrap();
    match db.get_queue_snapshot().unwrap_err() {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "read queue snapshot");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }
    match db
        .upsert_queue_snapshot(Some(1), None, None, false, false)
        .unwrap_err()
    {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "persist queue snapshot");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }
}

#[test]
fn queue_entry_read_reports_poisoned_database_lock() {
    let db = Arc::new(AppDatabase::in_memory().unwrap());
    let worker_db = Arc::clone(&db);
    let _ = std::thread::spawn(move || {
        let _connection = worker_db.conn.lock().unwrap();
        panic!("poison the database mutex for this isolated test");
    })
    .join();

    assert!(matches!(
        db.queue_entry_by_id("active", 7),
        Err(DbError::LockPoisoned {
            context: "reading queue entry by ID"
        })
    ));
}

#[test]
fn list_queue_entries_includes_media_display_metadata() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "https://music.example.test/queued-stream.mp3";
    db.record_external_media_metadata(
        path,
        Some("Queued Song"),
        Some("Queued Artist"),
        Some("Queued Album"),
        Some(199.5),
        Some("https://img.example.test/queued.jpg"),
    )
    .unwrap();
    db.append_queue_entry("active", path).unwrap();

    let queue = db.list_queue_entries("active").unwrap();

    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].title.as_deref(), Some("Queued Song"));
    assert_eq!(queue[0].artist.as_deref(), Some("Queued Artist"));
    assert_eq!(queue[0].album.as_deref(), Some("Queued Album"));
    assert_eq!(queue[0].duration_secs, Some(199.5));
    assert_eq!(
        queue[0].external_artwork_url.as_deref(),
        Some("https://img.example.test/queued.jpg")
    );
}

#[test]
fn sparse_queue_insert_and_move_preserve_identity_and_original_order() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
            "D:/music/d.flac".to_string(),
        ],
    )
    .unwrap();
    let original = db.list_queue_entries("active").unwrap();
    let inserted = db
        .insert_queue_entries_with_sources(
            "active",
            &[
                inferred_queue_path("D:/music/x.flac"),
                inferred_queue_path("D:/music/y.flac"),
            ],
            QueuePlacement::After(Some(original[0].entry_id)),
        )
        .unwrap();
    assert!(!inserted.projection_requires_reload);
    let after_insert = db.list_queue_entries("active").unwrap();
    assert_eq!(
        after_insert
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        [
            "D:/music/a.flac",
            "D:/music/x.flac",
            "D:/music/y.flac",
            "D:/music/b.flac",
            "D:/music/c.flac",
            "D:/music/d.flac"
        ]
    );
    assert_eq!(
        after_insert
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
        [
            original[0].entry_id,
            inserted.entry_ids[0],
            inserted.entry_ids[1],
            original[1].entry_id,
            original[2].entry_id,
            original[3].entry_id
        ]
    );
    assert!(
        after_insert
            .windows(2)
            .all(|pair| pair[0].position_index < pair[1].position_index)
    );

    db.move_queue_entry(
        "active",
        original[3].entry_id,
        QueueMovePlacement::Before(original[1].entry_id),
    )
    .unwrap();
    let moved = db.list_queue_entries("active").unwrap();
    assert_eq!(
        moved
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        [
            "D:/music/a.flac",
            "D:/music/x.flac",
            "D:/music/y.flac",
            "D:/music/d.flac",
            "D:/music/b.flac",
            "D:/music/c.flac"
        ]
    );
    for entry in &moved {
        let previous = after_insert
            .iter()
            .find(|candidate| candidate.entry_id == entry.entry_id)
            .unwrap();
        assert_eq!(entry.entry_id, previous.entry_id);
        if entry.entry_id == original[3].entry_id {
            assert_ne!(entry.position_index, previous.position_index);
        } else {
            assert_eq!(entry.position_index, previous.position_index);
        }
    }
}

#[test]
fn sparse_queue_insert_rebalances_exhausted_gap_and_rejects_missing_anchor_atomically() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
        ],
    )
    .unwrap();
    let before = db.list_queue_entries("active").unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE playback_queue_entries SET position_index = 1 WHERE entry_id = ?1",
            params![before[1].entry_id],
        )
        .unwrap();
    }
    let projection_requires_reload = db
        .move_queue_entry(
            "active",
            before[2].entry_id,
            QueueMovePlacement::Before(before[1].entry_id),
        )
        .unwrap();
    assert!(projection_requires_reload);
    let rebalanced = db.list_queue_entries("active").unwrap();
    assert_eq!(
        rebalanced
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
        [before[0].entry_id, before[2].entry_id, before[1].entry_id]
    );
    assert_eq!(rebalanced[0].position_index, 0);
    assert_eq!(rebalanced[1].position_index, 1_i64 << 31);
    assert_eq!(rebalanced[2].position_index, 1_i64 << 32);

    let before_invalid = db.list_queue_entries("active").unwrap();
    let error = db
        .insert_queue_entries_with_sources(
            "active",
            &[inferred_queue_path("D:/music/never-added.flac")],
            QueuePlacement::Before(i64::MAX),
        )
        .unwrap_err();
    assert!(error.to_string().contains("anchor"));
    assert_eq!(
        db.list_queue_entries("active").unwrap().len(),
        before_invalid.len()
    );
    assert_eq!(
        db.list_queue_entries("active").unwrap()[0].entry_id,
        before_invalid[0].entry_id
    );
}

#[test]
fn sparse_queue_insert_reports_projection_reload_after_rebalance() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &["D:/music/a.flac".to_string(), "D:/music/b.flac".to_string()],
    )
    .unwrap();
    let before = db.list_queue_entries("active").unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE playback_queue_entries SET position_index = 1 WHERE entry_id = ?1",
            params![before[1].entry_id],
        )
        .unwrap();
    }

    let inserted = db
        .insert_queue_entries_with_sources(
            "active",
            &[inferred_queue_path("D:/music/x.flac")],
            QueuePlacement::Before(before[1].entry_id),
        )
        .unwrap();

    assert!(inserted.projection_requires_reload);
    assert_eq!(inserted.entry_ids.len(), 1);
    assert_eq!(
        db.list_queue_entries("active")
            .unwrap()
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        ["D:/music/a.flac", "D:/music/x.flac", "D:/music/b.flac"]
    );
}

#[test]
fn sparse_queue_move_in_shuffle_changes_only_playback_order() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
        ],
    )
    .unwrap();
    db.shuffle_entries("active").unwrap();
    let shuffled = db.list_queue_entries("active").unwrap();
    db.move_queue_entry(
        "active",
        shuffled[2].entry_id,
        QueueMovePlacement::Before(shuffled[0].entry_id),
    )
    .unwrap();
    let moved = db.list_queue_entries("active").unwrap();
    assert_eq!(moved[0].entry_id, shuffled[2].entry_id);
    for entry in &moved {
        let previous = shuffled
            .iter()
            .find(|candidate| candidate.entry_id == entry.entry_id)
            .unwrap();
        assert_eq!(entry.position_index, previous.position_index);
        assert!(entry.shuffle_index.is_some());
    }
}

#[test]
fn sparse_queue_shuffle_rebalance_assigns_distinct_playback_keys() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
        ],
    )
    .unwrap();
    db.shuffle_entries("active").unwrap();
    let before = db.list_queue_entries("active").unwrap();
    let first_key = before[0].shuffle_index.unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE playback_queue_entries SET shuffle_index = ?1 WHERE entry_id = ?2",
            params![first_key + 1, before[1].entry_id],
        )
        .unwrap();
    }

    assert!(
        db.move_queue_entry(
            "active",
            before[2].entry_id,
            QueueMovePlacement::Before(before[1].entry_id),
        )
        .unwrap()
    );

    let rebalanced = db.list_queue_entries("active").unwrap();
    assert_eq!(
        rebalanced
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
        [before[0].entry_id, before[2].entry_id, before[1].entry_id]
    );
    assert!(
        rebalanced
            .windows(2)
            .all(|pair| { pair[0].shuffle_index.unwrap() < pair[1].shuffle_index.unwrap() })
    );
    for entry in &rebalanced {
        let previous = before
            .iter()
            .find(|candidate| candidate.entry_id == entry.entry_id)
            .unwrap();
        assert_eq!(entry.position_index, previous.position_index);
    }
}

#[test]
fn sparse_queue_next_insert_preserves_input_order_and_move_failures_are_atomic() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/current.flac".to_string(),
            "D:/music/after.flac".to_string(),
        ],
    )
    .unwrap();
    let before = db.list_queue_entries("active").unwrap();
    db.upsert_queue_snapshot(
        Some(before[0].entry_id),
        before[0].source.path(),
        None,
        false,
        false,
    )
    .unwrap();

    let inserted = db
        .insert_queue_entries_with_sources(
            "active",
            &[
                inferred_queue_path("D:/music/next-a.flac"),
                inferred_queue_path("D:/music/next-b.flac"),
            ],
            QueuePlacement::Next,
        )
        .unwrap();
    assert_eq!(inserted.entry_ids.len(), 2);
    let after = db.list_queue_entries("active").unwrap();
    assert_eq!(
        after
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        [
            "D:/music/current.flac",
            "D:/music/next-a.flac",
            "D:/music/next-b.flac",
            "D:/music/after.flac"
        ]
    );
    assert_eq!(after[1].entry_id, inserted.entry_ids[0]);
    assert_eq!(after[2].entry_id, inserted.entry_ids[1]);

    let before_invalid = after
        .iter()
        .map(|entry| (entry.entry_id, entry.position_index, entry.source.clone()))
        .collect::<Vec<_>>();
    assert!(
        db.move_queue_entry(
            "active",
            after[1].entry_id,
            QueueMovePlacement::Before(after[1].entry_id),
        )
        .is_err()
    );
    assert!(
        db.move_queue_entry(
            "active",
            after[1].entry_id,
            QueueMovePlacement::Before(i64::MAX),
        )
        .is_err()
    );
    let after_invalid = db.list_queue_entries("active").unwrap();
    assert_eq!(
        after_invalid
            .iter()
            .map(|entry| (entry.entry_id, entry.position_index, entry.source.clone()))
            .collect::<Vec<_>>(),
        before_invalid
    );
}

#[test]
fn sparse_queue_append_to_empty_shuffled_queue_keeps_input_order_and_complete_keys() {
    let db = AppDatabase::in_memory().unwrap();
    db.shuffle_entries_with_current("active", None).unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/first.flac".to_string(),
            "D:/music/second.flac".to_string(),
            "D:/music/third.flac".to_string(),
        ],
    )
    .unwrap();

    let entries = db.list_queue_entries("active").unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        [
            "D:/music/first.flac",
            "D:/music/second.flac",
            "D:/music/third.flac"
        ]
    );
    assert!(entries.iter().all(|entry| entry.shuffle_index.is_some()));
    assert!(db.get_queue_snapshot().unwrap().unwrap().shuffle_enabled);

    db.unshuffle_entries("active").unwrap();
    let unshuffled = db.list_queue_entries("active").unwrap();
    assert!(unshuffled.iter().all(|entry| entry.shuffle_index.is_none()));
    assert_eq!(
        unshuffled
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        [
            "D:/music/first.flac",
            "D:/music/second.flac",
            "D:/music/third.flac"
        ]
    );
}

#[test]
fn queue_next_keeps_an_existing_successor_and_requeues_a_played_entry() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/current.flac".to_string(),
            "D:/music/next.flac".to_string(),
            "D:/music/later.flac".to_string(),
        ],
    )
    .unwrap();
    let before = db.list_queue_entries("active").unwrap();
    db.upsert_queue_snapshot(
        Some(before[0].entry_id),
        before[0].source.path(),
        None,
        false,
        false,
    )
    .unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE playback_queue_entries SET status = 'played' WHERE entry_id = ?1",
            [before[1].entry_id],
        )
        .unwrap();
    }

    let result = db
        .insert_or_move_queue_entries_next_with_sources(
            "active",
            &[inferred_queue_path("D:/music/next.flac")],
            true,
        )
        .unwrap();
    let after = db.list_queue_entries("active").unwrap();

    assert_eq!(result.entry_ids, [before[1].entry_id]);
    assert_eq!(
        after.iter().map(|entry| entry.entry_id).collect::<Vec<_>>(),
        before
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
    );
    assert_eq!(after[1].status, QueueEntryStatus::Queued);
}

#[test]
fn sparse_queue_next_placement_moves_single_existing_and_skips_existing_batch_rows() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/current.flac".to_string(),
            "D:/music/next.flac".to_string(),
            "D:/music/later.flac".to_string(),
        ],
    )
    .unwrap();
    let initial = db.list_queue_entries("active").unwrap();
    db.upsert_queue_snapshot(
        Some(initial[0].entry_id),
        initial[0].source.path(),
        None,
        false,
        false,
    )
    .unwrap();

    let moved = db
        .insert_or_move_queue_entries_next_with_sources(
            "active",
            &[inferred_queue_path("D:/music/later.flac")],
            true,
        )
        .unwrap();
    assert_eq!(moved.entry_ids, [initial[2].entry_id]);
    assert_eq!(
        db.list_queue_entries("active")
            .unwrap()
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
        [
            initial[0].entry_id,
            initial[2].entry_id,
            initial[1].entry_id
        ]
    );

    let inserted = db
        .insert_or_move_queue_entries_next_with_sources(
            "active",
            &[
                inferred_queue_path("D:/music/next.flac"),
                inferred_queue_path("D:/music/new.flac"),
                inferred_queue_path("D:/music/new.flac"),
            ],
            false,
        )
        .unwrap();
    assert_eq!(inserted.entry_ids.len(), 1);
    let entries = db.list_queue_entries("active").unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].entry_id, initial[0].entry_id);
    assert_eq!(entries[1].entry_id, inserted.entry_ids[0]);
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.source.path() == Some("D:/music/new.flac"))
            .count(),
        1
    );
}

#[test]
fn queue_insert_persists_provider_qualified_track_identity() {
    let db = AppDatabase::in_memory().unwrap();
    let source_path = "https://stream.example.test/song.mp3";
    db.record_online_track_source(source_path, TrackId::Ncm(42), None)
        .unwrap();
    db.append_queue_entry("active", source_path).unwrap();

    let conn = db.conn.lock().unwrap();
    let track_id: String = conn
        .query_row(
            "SELECT track_id FROM playback_queue_entries WHERE queue_id = 'active'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(track_id, "ncm:42");
}

#[test]
fn refreshing_queue_source_preserves_entry_identity_order_and_duplicate_rows() {
    let db = AppDatabase::in_memory().unwrap();
    let old_path = "https://music.example.test/expired.flac";
    let fresh_path = "https://music.example.test/refreshed.flac";
    db.record_online_track_source(old_path, TrackId::Ncm(42), None)
        .unwrap();
    db.record_online_track_source(fresh_path, TrackId::Ncm(42), None)
        .unwrap();
    db.append_queue_entries("active", &[old_path.to_string(), old_path.to_string()])
        .unwrap();
    let entries = db.list_queue_entries("active").unwrap();
    let target_id = entries[0].entry_id;
    let duplicate_id = entries[1].entry_id;
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE playback_queue_entries SET shuffle_index = 17 WHERE entry_id = ?1",
            params![target_id],
        )
        .unwrap();
    }
    db.mark_queue_entry_status("active", target_id, QueueEntryStatus::Playing)
        .unwrap();

    assert!(
        db.refresh_queue_entry_source("active", target_id, Some(old_path), fresh_path)
            .unwrap()
    );

    let refreshed = db.queue_entry_by_id("active", target_id).unwrap().unwrap();
    let duplicate = db
        .queue_entry_by_id("active", duplicate_id)
        .unwrap()
        .unwrap();
    let fresh_media_id = media_id_for_path(fresh_path);
    let old_media_id = media_id_for_path(old_path);
    assert_eq!(refreshed.entry_id, target_id);
    assert_eq!(refreshed.source.path().unwrap(), fresh_path);
    assert_eq!(refreshed.media_id.as_deref(), Some(fresh_media_id.as_str()));
    assert_eq!(refreshed.position_index, entries[0].position_index);
    assert_eq!(refreshed.shuffle_index, Some(17));
    assert_eq!(refreshed.status, QueueEntryStatus::Playing);
    assert_eq!(duplicate.source.path().unwrap(), old_path);
    assert_eq!(duplicate.media_id.as_deref(), Some(old_media_id.as_str()));
    assert!(
        !db.refresh_queue_entry_source(
            "active",
            target_id,
            Some(old_path),
            "https://music.example.test/stale.flac"
        )
        .unwrap()
    );
    assert_eq!(
        db.queue_entry_by_id("active", target_id)
            .unwrap()
            .unwrap()
            .source
            .path()
            .unwrap(),
        fresh_path
    );
}

#[test]
fn queue_source_identity_survives_restart_for_multiple_webdav_sources() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let db_path = std::env::temp_dir().join(format!(
        "audio-player-queue-source-restart-{}-{nonce}.db",
        std::process::id()
    ));
    let first_path = "https://first.example.test/dav/music/first.flac";
    let second_path = "https://second.example.test/dav/music/second.flac";

    {
        let db = AppDatabase::open(&db_path).unwrap();
        for (source_key, base_url) in [
            ("first", "https://first.example.test/dav/music"),
            ("second", "https://second.example.test/dav/music"),
        ] {
            db.upsert_webdav_source(
                source_key,
                source_key,
                &WebDavConfig {
                    base_url: base_url.to_string(),
                    username: Some(source_key.to_string()),
                    password: Some(format!("{source_key}-secret")),
                },
                source_key == "first",
            )
            .unwrap();
        }

        let first_root = db
            .upsert_library_root(
                Some("first"),
                "/first",
                LibraryRootSourceKind::WebDav,
                "First",
                LibraryRootScanStatus::Completed,
            )
            .unwrap();
        let first_media = db.record_media_stub(first_path).unwrap();
        add_library_membership(&db, first_root, &first_media);

        db.replace_queue_entries_with_sources(
            "active",
            &[
                inferred_queue_path(first_path),
                QueueEntryInput::path(
                    second_path,
                    QueueSourceSelection::WebDavExplicit("second".into()),
                ),
            ],
        )
        .unwrap();
    }

    {
        let db = AppDatabase::open(&db_path).unwrap();
        let queue = db.list_queue_entries("active").unwrap();
        assert_eq!(queue.len(), 2);
        assert_eq!(queue[0].source.source_key(), Some("first"));
        assert_eq!(queue[1].source.source_key(), Some("second"));
        assert!(matches!(
            queue[0].source,
            QueueEntrySource::Path {
                access: QueueSourceAccess::WebDav { .. },
                ..
            }
        ));
        assert!(matches!(
            queue[1].source,
            QueueEntrySource::Path {
                access: QueueSourceAccess::WebDav { .. },
                ..
            }
        ));

        db.delete_webdav_source("first").unwrap();
        let queue = db.list_queue_entries("active").unwrap();
        assert!(matches!(
            queue[0].source,
            QueueEntrySource::Path {
                access: QueueSourceAccess::MissingWebDav,
                ..
            }
        ));
        assert_eq!(queue[1].source.source_key(), Some("second"));
    }

    let _ = fs::remove_file(&db_path);
    let _ = fs::remove_file(db_path.with_extension("db-wal"));
    let _ = fs::remove_file(db_path.with_extension("db-shm"));
}

#[test]
fn duplicate_url_queue_entries_keep_source_identity_across_restart_navigation_and_status() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let db_path = std::env::temp_dir().join(format!(
        "audio-player-queue-duplicate-url-{}-{nonce}.db",
        std::process::id()
    ));
    let shared_url = "https://shared.example.test/dav/music/song.flac";

    {
        let db = AppDatabase::open(&db_path).unwrap();
        for source_key in ["first", "second"] {
            db.upsert_webdav_source(
                source_key,
                source_key,
                &WebDavConfig {
                    base_url: "https://shared.example.test/dav/music".to_string(),
                    username: Some(format!("{source_key}-user")),
                    password: Some(format!("{source_key}-secret")),
                },
                source_key == "first",
            )
            .unwrap();
        }
        db.replace_queue_entries_with_sources(
            "active",
            &[
                QueueEntryInput::path(
                    shared_url,
                    QueueSourceSelection::WebDavExplicit("first".into()),
                ),
                QueueEntryInput::path(
                    shared_url,
                    QueueSourceSelection::WebDavExplicit("second".into()),
                ),
            ],
        )
        .unwrap();
    }

    {
        let db = AppDatabase::open(&db_path).unwrap();
        let queue = db.list_queue_entries("active").unwrap();
        assert_eq!(queue.len(), 2);
        assert_ne!(queue[0].entry_id, queue[1].entry_id);
        assert_eq!(queue[0].source.path().unwrap(), shared_url);
        assert_eq!(queue[1].source.path().unwrap(), shared_url);
        assert_eq!(queue[0].source.source_key(), Some("first"));
        assert_eq!(queue[1].source.source_key(), Some("second"));
        assert!(queue.iter().all(|entry| matches!(
            entry.source,
            QueueEntrySource::Path {
                access: QueueSourceAccess::WebDav { .. },
                ..
            }
        )));

        let first = db.peek_next_queue_entry("active", None).unwrap().unwrap();
        let second = db
            .peek_next_queue_entry("active", Some(first.entry_id))
            .unwrap()
            .unwrap();
        assert_eq!(first.entry_id, queue[0].entry_id);
        assert_eq!(second.entry_id, queue[1].entry_id);

        db.mark_queue_entry_status("active", first.entry_id, QueueEntryStatus::Played)
            .unwrap();
        let statuses = db.list_queue_entries("active").unwrap();
        assert_eq!(
            statuses
                .iter()
                .find(|entry| entry.entry_id == first.entry_id)
                .unwrap()
                .status,
            QueueEntryStatus::Played
        );
        assert_eq!(
            statuses
                .iter()
                .find(|entry| entry.entry_id == second.entry_id)
                .unwrap()
                .status,
            QueueEntryStatus::Queued
        );
        assert_eq!(
            db.peek_previous_queue_entry("active", Some(second.entry_id))
                .unwrap()
                .unwrap()
                .entry_id,
            first.entry_id
        );
    }

    let _ = fs::remove_file(&db_path);
    let _ = fs::remove_file(db_path.with_extension("db-wal"));
    let _ = fs::remove_file(db_path.with_extension("db-shm"));
}

#[test]
fn shuffle_order_changes_and_unshuffle_restores_natural_order() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
        ],
    )
    .unwrap();

    let natural = db.list_queue_entries("active").unwrap();
    assert!(natural.iter().all(|entry| entry.shuffle_index.is_none()));

    db.shuffle_entries("active").unwrap();
    let shuffled = db.list_queue_entries("active").unwrap();
    assert!(shuffled.iter().all(|entry| entry.shuffle_index.is_some()));
    assert_ne!(
        shuffled
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        natural
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
    );

    db.unshuffle_entries("active").unwrap();
    let restored = db.list_queue_entries("active").unwrap();
    assert!(restored.iter().all(|entry| entry.shuffle_index.is_none()));
    assert_eq!(
        restored
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
        natural
            .iter()
            .map(|entry| entry.source.path().unwrap())
            .collect::<Vec<_>>(),
    );
}

#[test]
fn peek_next_queue_entry_uses_effective_shuffle_order() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
        ],
    )
    .unwrap();

    db.shuffle_entries("active").unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
                "UPDATE playback_queue_entries SET shuffle_index = 2 WHERE source_path = 'D:/music/a.flac'",
                [],
            )
            .unwrap();
        conn.execute(
                "UPDATE playback_queue_entries SET shuffle_index = 0 WHERE source_path = 'D:/music/b.flac'",
                [],
            )
            .unwrap();
        conn.execute(
                "UPDATE playback_queue_entries SET shuffle_index = 1 WHERE source_path = 'D:/music/c.flac'",
                [],
            )
            .unwrap();
    }

    let first = db.peek_next_queue_entry("active", None).unwrap().unwrap();
    assert_eq!(first.source.path().unwrap(), "D:/music/b.flac");

    let next = db
        .peek_next_queue_entry("active", Some(first.entry_id))
        .unwrap()
        .unwrap();
    assert_eq!(next.source.path().unwrap(), "D:/music/c.flac");

    let previous = db
        .peek_previous_queue_entry("active", Some(next.entry_id))
        .unwrap()
        .unwrap();
    assert_eq!(previous.source.path().unwrap(), "D:/music/b.flac");
}

#[test]
fn queue_path_lookup_respects_identity_and_effective_order_regardless_of_status() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "D:/Music/Song.flac";
    db.append_queue_entries("active", &[path.into(), path.into()])
        .unwrap();
    let rows = db.list_queue_entries("active").unwrap();
    let lookup = || {
        db.first_queue_entry_for_path("active", r"D:\music\SONG.FLAC")
            .unwrap()
            .unwrap()
    };
    assert_eq!(lookup().entry_id, rows[0].entry_id);

    db.shuffle_entries("active").unwrap();
    let mut conn = db.conn.lock().unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "UPDATE playback_queue_entries SET shuffle_index = NULL WHERE queue_id = 'active'",
        [],
    )
    .unwrap();
    tx.execute(
        "UPDATE playback_queue_entries
         SET shuffle_index = CASE WHEN entry_id = ?1 THEN 0 ELSE 1 END,
             status = CASE WHEN entry_id = ?1 THEN 'played' ELSE 'queued' END
         WHERE queue_id = 'active'",
        params![rows[1].entry_id],
    )
    .unwrap();
    tx.commit().unwrap();
    drop(conn);
    let first_shuffled = lookup();
    assert_eq!(first_shuffled.entry_id, rows[1].entry_id);
    assert_eq!(first_shuffled.status, QueueEntryStatus::Played);
}

#[test]
fn repeat_all_reset_requeues_played_entries() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &["D:/music/a.flac".to_string(), "D:/music/b.flac".to_string()],
    )
    .unwrap();
    let entries = db.list_queue_entries("active").unwrap();
    db.mark_queue_entry_status("active", entries[0].entry_id, QueueEntryStatus::Played)
        .unwrap();
    db.mark_queue_entry_status("active", entries[1].entry_id, QueueEntryStatus::Playing)
        .unwrap();

    let first = db
        .reset_queue_cycle_for_repeat_all("active")
        .unwrap()
        .unwrap();
    assert_eq!(first.source.path().unwrap(), "D:/music/a.flac");
    let queue = db.list_queue_entries("active").unwrap();
    assert!(
        queue
            .iter()
            .all(|entry| entry.status == QueueEntryStatus::Queued)
    );
}

#[test]
fn queue_cursor_uses_exact_entry_id() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:\\Music\\a.flac".to_string(),
            "D:\\Music\\b.flac".to_string(),
            "D:\\Music\\c.flac".to_string(),
        ],
    )
    .unwrap();
    let queue = db.list_queue_entries("active").unwrap();

    let next = db
        .peek_next_queue_entry("active", Some(queue[0].entry_id))
        .unwrap()
        .unwrap();

    assert_eq!(next.source.path().unwrap(), "D:\\Music\\b.flac");

    let previous = db
        .peek_previous_queue_entry("active", Some(queue[2].entry_id))
        .unwrap()
        .unwrap();

    assert_eq!(previous.source.path().unwrap(), "D:\\Music\\b.flac");
}

#[test]
fn peek_next_queue_entry_can_advance_to_preloading_entry() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
        ],
    )
    .unwrap();
    let queue = db.list_queue_entries("active").unwrap();
    db.mark_queue_entry_status("active", queue[1].entry_id, QueueEntryStatus::Preloading)
        .unwrap();

    let next = db
        .peek_next_queue_entry("active", Some(queue[0].entry_id))
        .unwrap()
        .unwrap();

    assert_eq!(next.source.path().unwrap(), "D:/music/b.flac");
    assert_eq!(next.status, QueueEntryStatus::Preloading);
}

#[test]
fn mark_queue_entry_playing_keeps_single_active_entry() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &[
            "D:/music/a.flac".to_string(),
            "D:/music/b.flac".to_string(),
            "D:/music/c.flac".to_string(),
        ],
    )
    .unwrap();
    let queue = db.list_queue_entries("active").unwrap();

    db.mark_queue_entry_status("active", queue[0].entry_id, QueueEntryStatus::Playing)
        .unwrap();
    db.mark_queue_entry_status("active", queue[1].entry_id, QueueEntryStatus::Preloading)
        .unwrap();
    db.mark_queue_entry_playing("active", queue[2].entry_id)
        .unwrap();

    let queue = db.list_queue_entries("active").unwrap();
    assert_eq!(queue[0].status, QueueEntryStatus::Queued);
    assert_eq!(queue[1].status, QueueEntryStatus::Queued);
    assert_eq!(queue[2].status, QueueEntryStatus::Playing);
}

#[test]
fn queue_entry_status_updates_target_exact_duplicate_entry() {
    let db = AppDatabase::in_memory().unwrap();

    db.append_queue_entries(
        "active",
        &["D:/music/a.flac".to_string(), "D:/music/a.flac".to_string()],
    )
    .unwrap();
    let queue = db.list_queue_entries("active").unwrap();
    db.mark_queue_entry_status("active", queue[1].entry_id, QueueEntryStatus::Played)
        .unwrap();

    let updated = db.list_queue_entries("active").unwrap();
    assert_eq!(updated[0].status, QueueEntryStatus::Queued);
    assert_eq!(updated[1].status, QueueEntryStatus::Played);

    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE playback_queue_entries SET status = 'unknown' WHERE entry_id = ?1",
            [queue[1].entry_id],
        )
        .unwrap();
    let error = db.list_queue_entries("active").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Unknown queue entry status: unknown")
    );
}

#[test]
fn failed_preload_requeues_only_an_entry_still_marked_preloading() {
    let db = AppDatabase::in_memory().unwrap();
    db.append_queue_entries(
        "active",
        &["D:/music/a.flac".to_string(), "D:/music/b.flac".to_string()],
    )
    .unwrap();
    let queue = db.list_queue_entries("active").unwrap();
    db.mark_queue_entry_status("active", queue[1].entry_id, QueueEntryStatus::Preloading)
        .unwrap();

    assert!(
        db.requeue_preloading_entry("active", queue[1].entry_id)
            .unwrap()
    );
    assert!(
        !db.requeue_preloading_entry("active", queue[1].entry_id)
            .unwrap()
    );
    assert_eq!(
        db.list_queue_entries("active").unwrap()[1].status,
        QueueEntryStatus::Queued
    );

    db.mark_queue_entry_status("active", queue[1].entry_id, QueueEntryStatus::Playing)
        .unwrap();
    assert!(
        !db.requeue_preloading_entry("active", queue[1].entry_id)
            .unwrap()
    );
    assert_eq!(
        db.list_queue_entries("active").unwrap()[1].status,
        QueueEntryStatus::Playing
    );
}

#[test]
fn media_server_queue_identity_survives_restart_and_preserves_duplicate_entries() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let db_path = std::env::temp_dir().join(format!(
        "audio-player-media-server-queue-{}-{nonce}.db",
        std::process::id()
    ));
    {
        let db = AppDatabase::open(&db_path).unwrap();
        let server = db
            .upsert_media_server(&MediaServerUpsert {
                server_id: "library".into(),
                protocol: MediaServerProtocol::Subsonic,
                origin: "https://music.example.test".into(),
                base_path: String::new(),
                display_name: "Music".into(),
                username: Some("alice".into()),
                secret: Some("fixture-secret".into()),
                is_default: false,
            })
            .unwrap();
        let input = || QueueEntryInput::media_server("library", "song-42", server.revision);
        db.replace_queue_entries_with_sources("active", &[input(), input()])
            .unwrap();
    }

    {
        let db = AppDatabase::open(&db_path).unwrap();
        let rows = db.list_queue_entries("active").unwrap();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].entry_id, rows[1].entry_id);
        for row in rows {
            assert!(matches!(
                row.source,
                QueueEntrySource::MediaServer {
                    access: QueueSourceAccess::MediaServer {
                        ref server_id,
                        ref item_id,
                        revision: 1,
                    },
                } if server_id == "library" && item_id == "song-42"
            ));
        }
        let conn = db.conn.lock().unwrap();
        let stored = conn
            .query_row(
                "SELECT source_path, media_server_id, media_server_item_id, media_server_revision
                 FROM playback_queue_entries ORDER BY entry_id LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            stored,
            (
                None,
                Some("library".into()),
                Some("song-42".into()),
                Some(1)
            )
        );
    }

    let _ = fs::remove_file(&db_path);
    let _ = fs::remove_file(db_path.with_extension("db-wal"));
    let _ = fs::remove_file(db_path.with_extension("db-shm"));
}

#[test]
fn media_server_queue_insertion_rejects_missing_or_stale_configuration() {
    let db = AppDatabase::in_memory().unwrap();
    let input = |revision| QueueEntryInput::media_server("library", "song-42", revision);
    assert!(matches!(
        db.append_queue_entry_with_source("active", &input(1)),
        Err(QueueEntryError::NotFound(_))
    ));
    let server = db
        .upsert_media_server(&MediaServerUpsert {
            server_id: "library".into(),
            protocol: MediaServerProtocol::Navidrome,
            origin: "https://music.example.test".into(),
            base_path: String::new(),
            display_name: "Music".into(),
            username: None,
            secret: None,
            is_default: false,
        })
        .unwrap();
    assert!(matches!(
        db.append_queue_entry_with_source("active", &input(server.revision + 1)),
        Err(QueueEntryError::Conflict(_))
    ));
    assert!(db.list_queue_entries("active").unwrap().is_empty());
}

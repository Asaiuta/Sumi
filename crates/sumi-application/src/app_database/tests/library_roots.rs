use super::*;

#[test]
fn library_root_types_round_trip_database_and_serde_spellings() {
    let source_kinds = [
        (LibraryRootSourceKind::Local, "local"),
        (LibraryRootSourceKind::WebDav, "webdav"),
    ];
    for (kind, spelling) in source_kinds {
        assert_eq!(kind.as_db_str(), spelling);
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{spelling}\""));
        assert_eq!(
            serde_json::from_str::<LibraryRootSourceKind>(&json).unwrap(),
            kind
        );
    }

    let scan_statuses = [
        (LibraryRootScanStatus::Idle, "idle"),
        (LibraryRootScanStatus::Queued, "queued"),
        (LibraryRootScanStatus::Running, "running"),
        (LibraryRootScanStatus::Scanning, "scanning"),
        (LibraryRootScanStatus::Completed, "completed"),
        (LibraryRootScanStatus::Partial, "partial"),
        (LibraryRootScanStatus::Error, "error"),
        (LibraryRootScanStatus::Canceled, "canceled"),
    ];
    for (status, spelling) in scan_statuses {
        assert_eq!(status.as_db_str(), spelling);
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(json, format!("\"{spelling}\""));
        assert_eq!(
            serde_json::from_str::<LibraryRootScanStatus>(&json).unwrap(),
            status
        );
    }

    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Running,
        )
        .unwrap();
    let root = db.library_root(root_id).unwrap().unwrap();
    assert_eq!(root.source_kind, LibraryRootSourceKind::Local);
    assert_eq!(root.scan_status, LibraryRootScanStatus::Running);

    let stored: (String, String) = db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT source_kind, scan_status FROM library_roots WHERE root_id = ?1",
            params![root_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored, ("local".into(), "running".into()));
    let serialized = serde_json::to_value(root).unwrap();
    assert_eq!(serialized["source_kind"], "local");
    assert_eq!(serialized["scan_status"], "running");
}

#[test]
fn persists_library_roots_and_queue_entries() {
    let db = AppDatabase::in_memory().unwrap();

    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Idle,
        )
        .unwrap();
    db.update_library_root_scan_status(
        root_id,
        LibraryRootScanStatus::Completed,
        Some(12),
        Some(10),
        Some(20),
    )
    .unwrap();

    let remote_root_id = db
        .upsert_library_root(
            Some("archive"),
            "/library",
            LibraryRootSourceKind::WebDav,
            "Archive",
            LibraryRootScanStatus::Idle,
        )
        .unwrap();
    db.update_library_root_scan_status(
        remote_root_id,
        LibraryRootScanStatus::Scanning,
        None,
        Some(30),
        None,
    )
    .unwrap();

    let roots = db.list_library_roots().unwrap();
    assert_eq!(roots.len(), 2);
    let local_root = roots
        .iter()
        .find(|root| root.source_kind == LibraryRootSourceKind::Local)
        .unwrap();
    assert_eq!(local_root.track_count, 12);
    assert_eq!(local_root.scan_status, LibraryRootScanStatus::Completed);
    assert!(local_root.source_key.is_none());
    let remote_root = roots
        .iter()
        .find(|root| root.source_kind == LibraryRootSourceKind::WebDav)
        .unwrap();
    assert_eq!(remote_root.source_key.as_deref(), Some("archive"));
    assert_eq!(remote_root.source_path, "/library");
    assert_eq!(remote_root.scan_status, LibraryRootScanStatus::Scanning);

    let metadata = TrackMetadata {
        title: Some("Track A".to_string()),
        cover_art: Some(vec![1, 2, 3, 4]),
        cover_art_mime: Some("image/png".to_string()),
        ..TrackMetadata::default()
    };
    let media_id = db
        .record_media_metadata(
            "D:/music/a.flac",
            &metadata,
            Some(180.0),
            Some(44100),
            Some(2),
        )
        .unwrap();
    let cover = db
        .get_cover_art_for_media(&media_id)
        .unwrap()
        .expect("cover art record");
    assert_eq!(cover.0.media_id, media_id);
    assert_eq!(cover.0.mime_type.as_deref(), Some("image/png"));
    assert_eq!(cover.1, vec![1, 2, 3, 4]);
    assert_eq!(
        db.source_path_for_media_id(&media_id).unwrap().as_deref(),
        Some("D:/music/a.flac")
    );

    db.append_queue_entry("active", "D:/music/a.flac").unwrap();
    db.append_queue_entry("active", "D:/music/b.flac").unwrap();
    db.append_queue_entries(
        "active",
        &["D:/music/c.flac".to_string(), "D:/music/d.flac".to_string()],
    )
    .unwrap();
    let queue = db.list_queue_entries("active").unwrap();
    assert_eq!(queue.len(), 4);
    assert_eq!(
        queue
            .iter()
            .map(|entry| entry.position_index)
            .collect::<Vec<_>>(),
        (0..4)
            .map(|index| index * (1_i64 << 32))
            .collect::<Vec<_>>()
    );

    db.remove_queue_entry("active", queue[0].entry_id).unwrap();
    let queue = db.list_queue_entries("active").unwrap();
    assert_eq!(queue.len(), 3);
    assert_eq!(
        queue
            .iter()
            .map(|entry| entry.position_index)
            .collect::<Vec<_>>(),
        (1..4)
            .map(|index| index * (1_i64 << 32))
            .collect::<Vec<_>>()
    );

    db.clear_queue("active").unwrap();
    assert!(db.list_queue_entries("active").unwrap().is_empty());
}

#[test]
fn deleting_library_root_removes_local_media_and_playlist_refs() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let media_a = db.record_media_stub("D:/music/a.flac").unwrap();
    let media_b = db.record_media_stub("D:/music/nested/b.flac").unwrap();
    let outside_media = db.record_media_stub("D:/other/c.flac").unwrap();
    add_library_membership(&db, root_id, &media_a);
    add_library_membership(&db, root_id, &media_b);
    let playlist = db.create_local_playlist("Road", None).unwrap();

    db.add_media_to_local_playlist(
        &playlist.playlist_id,
        &[media_a.clone(), media_b.clone(), outside_media.clone()],
    )
    .unwrap();

    let deleted = db.delete_library_root(root_id).unwrap();

    let deleted = deleted.unwrap();
    assert_eq!(deleted.root_path, "D:/music");
    assert_eq!(deleted.cleanup.removed_media_count, 2);
    assert!(db.source_path_for_media_id(&media_a).unwrap().is_none());
    assert!(db.source_path_for_media_id(&media_b).unwrap().is_none());
    assert_eq!(
        db.source_path_for_media_id(&outside_media)
            .unwrap()
            .as_deref(),
        Some("D:/other/c.flac")
    );
    assert!(db.list_library_roots().unwrap().is_empty());

    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.playlist.track_count, 1);
    assert_eq!(detail.items[0].media_id, outside_media);
}

#[test]
fn local_scan_seen_set_deletes_only_unseen_media_under_root() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let metadata = TrackMetadata {
        title: Some("Kept".to_string()),
        ..TrackMetadata::default()
    };
    let kept_path = "D:/music/kept.flac";
    let stale_path = "D:/music/nested/stale.flac";
    let outside_path = "D:/other/outside.flac";
    let kept_media = db
        .record_media_metadata_with_scan_info(crate::app_database::MediaMetadataScanInput {
            source_path: kept_path,
            metadata: &metadata,
            duration_secs: Some(180.0),
            sample_rate: Some(44100),
            channels: Some(2),
            bitrate_bps: None,
            bits_per_sample: None,
            mtime: Some(10.0),
            created_at: None,
            size_bytes: Some(4096),
            codec: crate::app_database::MediaCodecUpdate::Unchanged,
            cover_art_file: None,
        })
        .unwrap();
    let stale_media = db.record_media_stub(stale_path).unwrap();
    let outside_media = db.record_media_stub(outside_path).unwrap();
    add_library_membership(&db, root_id, &kept_media);
    add_library_membership(&db, root_id, &stale_media);

    let stale_session_id = {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            r#"
                INSERT INTO playback_sessions
                    (media_id, source_path, status, started_at, updated_at, exclusive_mode)
                VALUES (?1, ?2, 'ended', 1, 1, 0)
                "#,
            params![stale_media, stale_path],
        )
        .unwrap();
        conn.last_insert_rowid()
    };

    db.begin_library_scan_seen_set(99).unwrap();
    db.mark_library_scan_seen_media_ids(99, std::slice::from_ref(&kept_media))
        .unwrap();
    let finalized = db.finalize_library_root_scan(root_id, 99, 10).unwrap();

    assert_eq!(finalized.cleanup.removed_media_count, 1);
    assert_eq!(
        db.source_path_for_media_id(&kept_media).unwrap().as_deref(),
        Some(kept_path)
    );
    assert!(db.source_path_for_media_id(&stale_media).unwrap().is_none());
    {
        let conn = db.conn.lock().unwrap();
        let remaining_sessions: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM playback_sessions WHERE session_id = ?1",
                params![stale_session_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining_sessions, 0);
    }
    assert_eq!(
        db.source_path_for_media_id(&outside_media)
            .unwrap()
            .as_deref(),
        Some(outside_path)
    );
}

#[test]
fn deleting_library_root_fully_cleans_legacy_media_references() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/Music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let actual_media_id = "//?/d:/music/legacy.flac";
    let canonical_media_id = "d:/music/legacy.flac";
    let source_path = r"\\?\D:\Music\Legacy.flac";
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            r#"
            INSERT INTO media_items
                (media_id, source_path, source_kind, added_at, updated_at)
            VALUES (?1, ?2, 'local', 1, 1)
            "#,
            params![actual_media_id, source_path],
        )
        .unwrap();
    }
    add_library_membership(&db, root_id, actual_media_id);

    let playlist = db.create_local_playlist("Legacy", None).unwrap();
    db.add_media_to_local_playlist(&playlist.playlist_id, &[actual_media_id.to_string()])
        .unwrap();
    let session_id = {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE local_playlists SET cover_media_id = ?1 WHERE playlist_id = ?2",
            params![actual_media_id, playlist.playlist_id],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO cover_art_cache
                (cover_art_id, media_id, mime_type, image_bytes, byte_len, created_at)
            VALUES ('legacy-cover', ?1, 'image/jpeg', X'0102', 2, 1)
            "#,
            params![actual_media_id],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO playback_sessions
                (media_id, source_path, status, started_at, updated_at, exclusive_mode)
            VALUES (?1, ?2, 'ended', 1, 1, 0)
            "#,
            params![actual_media_id, source_path],
        )
        .unwrap();
        let session_id = conn.last_insert_rowid();
        conn.execute(
            r#"
            INSERT INTO playback_history
                (session_id, media_id, source_path, event_type, event_at)
            VALUES (?1, ?2, 'D:/Music/Legacy.flac', 'load_requested', 1)
            "#,
            params![session_id, canonical_media_id],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO playback_queue_entries
                (queue_id, position_index, source_path, media_id, status, added_at, updated_at)
            VALUES ('active', 0, 'D:/Music/Legacy.flac', ?1, 'queued', 1, 1)
            "#,
            params![canonical_media_id],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO analysis_tasks
                (task_id, task_type, source_path, status, created_at, updated_at)
            VALUES (900, 'loudness', ?1, 'success', 1, 1)
            "#,
            params![source_path],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO online_track_sources
                (media_id, source_path, provider, track_id, resolved_at)
            VALUES (?1, ?2, 'ncm', '42', 1)
            "#,
            params![actual_media_id, source_path],
        )
        .unwrap();
        session_id
    };
    db.upsert_queue_snapshot(
        None,
        Some("D:/Music/Legacy.flac"),
        Some(r"\\?\D:\Music\Legacy.flac"),
        true,
        true,
    )
    .unwrap();
    let current_entry_id = {
        let conn = db.conn.lock().unwrap();
        let entry_id = conn
            .query_row(
                "SELECT entry_id FROM playback_queue_entries WHERE queue_id = 'active'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        conn.execute(
            "UPDATE playback_queue_state SET current_entry_id = ?1 WHERE queue_key = 'active'",
            params![entry_id],
        )
        .unwrap();
        entry_id
    };

    let deleted = db.delete_library_root(root_id).unwrap().unwrap();

    assert_eq!(deleted.root_path, "D:/Music");
    assert_eq!(deleted.cleanup.removed_media_count, 1);
    assert_eq!(deleted.cleanup.removed_analysis_task_count, 1);
    assert_eq!(deleted.cleanup.removed_history_count, 1);
    assert_eq!(deleted.cleanup.removed_session_count, 1);
    assert_eq!(deleted.cleanup.removed_queue_entry_count, 1);
    assert_eq!(deleted.cleanup.removed_playlist_item_count, 1);
    assert_eq!(deleted.cleanup.cleared_playlist_cover_count, 1);
    assert_eq!(deleted.cleanup.removed_cover_art_count, 1);
    assert_eq!(deleted.cleanup.removed_ncm_source_count, 1);
    assert_eq!(deleted.cleanup.cleared_queue_state_count, 1);
    assert_eq!(
        deleted.cleanup.removed_runtime_paths,
        vec![source_path.to_string()]
    );
    assert_eq!(deleted.cleanup.removed_session_ids, vec![session_id]);
    assert_eq!(table_row_count(&db, "media_items"), 0);
    assert_eq!(table_row_count(&db, "analysis_tasks"), 0);
    assert_eq!(table_row_count(&db, "playback_history"), 0);
    assert_eq!(table_row_count(&db, "playback_sessions"), 0);
    assert_eq!(table_row_count(&db, "playback_queue_entries"), 0);
    assert_eq!(table_row_count(&db, "local_playlist_items"), 0);
    assert_eq!(table_row_count(&db, "cover_art_cache"), 0);
    assert_eq!(table_row_count(&db, "online_track_sources"), 0);
    let snapshot = db.get_queue_snapshot().unwrap().unwrap();
    assert!(snapshot.current_track_path.is_none());
    assert!(snapshot.pending_track_path.is_none());
    let conn = db.conn.lock().unwrap();
    let persisted_cursor: Option<i64> = conn
        .query_row(
            "SELECT current_entry_id FROM playback_queue_state WHERE queue_key = 'active'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(persisted_cursor, None);
    assert!(current_entry_id > 0);
    let foreign_key_errors = conn
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |_| Ok(()))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(foreign_key_errors.is_empty());
    assert!(session_id > 0);
}

#[test]
fn clearing_failed_scan_seen_set_preserves_committed_memberships() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/Music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let old_media = db.record_media_stub("D:/Music/old.flac").unwrap();
    let new_media = db.record_media_stub("D:/Music/new.flac").unwrap();
    add_library_membership(&db, root_id, &old_media);

    db.begin_library_scan_seen_set(100).unwrap();
    db.mark_library_scan_seen_media_ids(100, std::slice::from_ref(&new_media))
        .unwrap();
    db.clear_library_scan_seen_set(100).unwrap();

    let summaries = catalog::tracks(&db).unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].media_id, old_media);

    db.begin_library_scan_seen_set(101).unwrap();
    db.mark_library_scan_seen_media_ids(101, std::slice::from_ref(&new_media))
        .unwrap();
    let finalized = db.finalize_library_root_scan(root_id, 101, 10).unwrap();
    assert_eq!(finalized.track_count, 1);
    assert_eq!(finalized.cleanup.removed_media_count, 1);
    let summaries = catalog::tracks(&db).unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].media_id, new_media);
}

#[test]
fn full_scan_finalize_cleans_large_stale_batch_but_preserves_shared_media() {
    let db = AppDatabase::in_memory().unwrap();
    let scanned_root = db
        .upsert_library_root(
            None,
            "D:/Music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let other_root = db
        .upsert_library_root(
            None,
            "D:/Music/Album",
            LibraryRootSourceKind::Local,
            "Album",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    let shared_path = "D:/Music/Album/shared.flac";
    let shared_media = db.record_media_stub(shared_path).unwrap();
    add_library_membership(&db, scanned_root, &shared_media);
    add_library_membership(&db, other_root, &shared_media);

    // More stale rows than the historical SQLite bind-parameter limit.
    const ORPHANS: u64 = 1024;
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            r#"
            WITH RECURSIVE numbers(n) AS (
                VALUES (1)
                UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1
            )
            INSERT INTO media_items (media_id, source_path, source_kind, added_at, updated_at)
            SELECT 'stale-' || n, 'D:/Music/stale-' || n || '.flac', 'local', 1, 1
            FROM numbers
            "#,
            [ORPHANS],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO library_root_memberships (root_id, media_id, created_at, updated_at)
            SELECT ?1, media_id, 1, 1 FROM media_items WHERE media_id LIKE 'stale-%'
            "#,
            [scanned_root],
        )
        .unwrap();
    }

    db.begin_library_scan_seen_set(300).unwrap();
    let finalized = db
        .finalize_library_root_scan(scanned_root, 300, 10)
        .unwrap();
    assert_eq!(finalized.track_count, 0);
    assert_eq!(finalized.cleanup.removed_media_count, ORPHANS);
    assert_eq!(
        finalized.cleanup.removed_runtime_paths.len(),
        ORPHANS as usize
    );
    assert_eq!(table_row_count(&db, "media_items"), 1);
    assert_eq!(table_row_count(&db, "library_root_memberships"), 1);
    assert_eq!(
        db.source_path_for_media_id(&shared_media)
            .unwrap()
            .as_deref(),
        Some(shared_path)
    );
}

#[test]
fn partial_scan_finalize_preserves_unseen_memberships() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/Music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let old_media = db.record_media_stub("D:/Music/old.flac").unwrap();
    let seen_media = db.record_media_stub("D:/Music/seen.flac").unwrap();
    add_library_membership(&db, root_id, &old_media);

    db.begin_library_scan_seen_set(102).unwrap();
    db.mark_library_scan_seen_media_ids(102, std::slice::from_ref(&seen_media))
        .unwrap();
    let finalized = db
        .finalize_partial_library_root_scan(root_id, 102, 20)
        .unwrap();

    assert_eq!(finalized.track_count, 2);
    assert_eq!(finalized.cleanup, LibraryCleanupReport::default());
    assert!(db.source_path_for_media_id(&old_media).unwrap().is_some());
    assert!(db.source_path_for_media_id(&seen_media).unwrap().is_some());
    let roots = db.list_library_roots().unwrap();
    let root = roots.iter().find(|root| root.root_id == root_id).unwrap();
    assert_eq!(root.scan_status, LibraryRootScanStatus::Partial);
    assert_eq!(root.track_count, 2);

    let seen_count = {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM temp.library_scan_seen WHERE task_id = ?1",
            params![102_i64],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(seen_count, 0);
}

#[test]
fn scan_finalize_enforces_root_source_kind_and_excludes_ncm_media() {
    let db = AppDatabase::in_memory().unwrap();
    let local_root = db
        .upsert_library_root(
            None,
            "D:/Music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let webdav_root = db
        .upsert_library_root(
            Some("primary"),
            "/albums",
            LibraryRootSourceKind::WebDav,
            "WebDAV",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let local_media = db.record_media_stub("D:/Music/local.flac").unwrap();
    let webdav_media = db
        .record_external_media_metadata(
            "https://dav.example.test/albums/remote.flac",
            Some("Remote"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let ncm_path = "https://dav.example.test/albums/ncm.flac";
    let ncm_media = db
        .record_external_media_metadata(ncm_path, Some("NCM"), None, None, None, None)
        .unwrap();
    db.record_online_track_source(ncm_path, TrackId::Ncm(42), None)
        .unwrap();

    db.begin_library_scan_seen_set(201).unwrap();
    db.mark_library_scan_seen_media_ids(201, &[local_media.clone(), webdav_media.clone()])
        .unwrap();
    let local_finalize = db.finalize_library_root_scan(local_root, 201, 10).unwrap();
    assert_eq!(local_finalize.track_count, 1);

    db.begin_library_scan_seen_set(202).unwrap();
    db.mark_library_scan_seen_media_ids(
        202,
        &[local_media.clone(), webdav_media.clone(), ncm_media.clone()],
    )
    .unwrap();
    let webdav_finalize = db.finalize_library_root_scan(webdav_root, 202, 10).unwrap();
    assert_eq!(webdav_finalize.track_count, 1);

    let summaries = catalog::tracks(&db).unwrap();
    let ids = summaries
        .iter()
        .map(|track| track.media_id.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(local_media.as_str()));
    assert!(ids.contains(webdav_media.as_str()));
    assert!(!ids.contains(ncm_media.as_str()));
    assert_eq!(
        db.source_path_for_media_id(&ncm_media).unwrap().as_deref(),
        Some(ncm_path)
    );
}

#[test]
fn deleting_scanning_library_root_is_rejected_without_mutation() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(
            None,
            "D:/Music",
            LibraryRootSourceKind::Local,
            "Music",
            LibraryRootScanStatus::Scanning,
        )
        .unwrap();
    let media_id = db.record_media_stub("D:/Music/track.flac").unwrap();
    add_library_membership(&db, root_id, &media_id);

    let error = db.delete_library_root(root_id).unwrap_err();

    assert!(matches!(error, LibraryRootDeleteError::ScanInProgress));
    assert_eq!(db.list_library_roots().unwrap().len(), 1);
    assert_eq!(catalog::tracks(&db).unwrap().len(), 1);
}

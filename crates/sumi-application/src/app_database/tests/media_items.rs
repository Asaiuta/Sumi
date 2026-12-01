use super::*;

#[test]
fn media_metadata_batch_row_error_preserves_sqlite_source() {
    let db = AppDatabase::in_memory().unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_media_metadata_update
             BEFORE UPDATE OF title ON media_items
             BEGIN SELECT RAISE(ABORT, 'forced media metadata failure'); END;",
        )
        .unwrap();

    let metadata = TrackMetadata {
        title: Some("Trigger failure".into()),
        ..Default::default()
    };
    let input = MediaMetadataScanInput {
        source_path: "D:/music/trigger-failure.flac",
        metadata: &metadata,
        codec: MediaCodecUpdate::Unchanged,
        duration_secs: None,
        sample_rate: None,
        channels: None,
        bitrate_bps: None,
        bits_per_sample: None,
        mtime: None,
        created_at: None,
        size_bytes: None,
        cover_art_file: None,
    };

    let results = db
        .record_media_metadata_batch_with_scan_info(&[input])
        .unwrap();
    let error = results[0].as_ref().unwrap_err();
    match error {
        MediaMetadataRecordError::Database(DbError::Sqlite {
            context, source, ..
        }) => {
            assert_eq!(*context, "update media metadata");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, Some(message))
                    if message == "forced media metadata failure"
            ));
        }
        other => panic!("expected source-bearing per-row SQLite error, got {other:?}"),
    }
}

#[test]
fn empty_stream_metadata_does_not_clear_external_metadata() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "https://music.example.test/transient-stream.mp3";
    db.record_external_media_metadata(
        path,
        Some("Online Song"),
        Some("Online Artist"),
        Some("Online Album"),
        Some(213.5),
        Some("https://img.example.test/song.jpg"),
    )
    .unwrap();

    db.record_media_metadata(
        path,
        &TrackMetadata::default(),
        Some(214.0),
        Some(44100),
        Some(2),
    )
    .unwrap();

    let item = db.media_metadata_for_path(path).unwrap().unwrap();
    assert_eq!(item.title.as_deref(), Some("Online Song"));
    assert_eq!(item.artist.as_deref(), Some("Online Artist"));
    assert_eq!(item.album.as_deref(), Some("Online Album"));
    assert_eq!(item.duration_secs, Some(214.0));
    assert_eq!(
        item.external_artwork_url.as_deref(),
        Some("https://img.example.test/song.jpg")
    );
}

#[test]
fn batch_media_metadata_preserves_external_display_metadata() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "https://music.example.test/batch-stream.mp3";
    db.record_external_media_metadata(
        path,
        Some("Batch Song"),
        Some("Batch Artist"),
        Some("Batch Album"),
        Some(200.0),
        Some("https://img.example.test/batch.jpg"),
    )
    .unwrap();

    let inputs = [MediaMetadataScanInput {
        codec: MediaCodecUpdate::Probed(Some("flac")),
        source_path: path,
        metadata: &TrackMetadata::default(),
        duration_secs: Some(201.0),
        sample_rate: Some(48_000),
        channels: Some(2),
        bitrate_bps: Some(900_000.0),
        bits_per_sample: Some(24),
        mtime: Some(10.0),
        created_at: None,
        size_bytes: Some(4096),
        cover_art_file: None,
    }];

    let results = db
        .record_media_metadata_batch_with_scan_info(&inputs)
        .unwrap();

    assert_eq!(results.len(), 1);
    assert!(matches!(
        results[0].as_deref(),
        Ok(value) if value == media_id_for_path(path).as_str()
    ));
    let item = db.media_metadata_for_path(path).unwrap().unwrap();
    assert_eq!(item.title.as_deref(), Some("Batch Song"));
    assert_eq!(item.artist.as_deref(), Some("Batch Artist"));
    assert_eq!(item.album.as_deref(), Some("Batch Album"));
    assert_eq!(item.duration_secs, Some(201.0));
    assert_eq!(item.sample_rate, Some(48_000));
    assert_eq!(item.channels, Some(2));
    assert_eq!(item.bitrate_bps, Some(900_000.0));
    assert_eq!(item.bits_per_sample, Some(24));
    let codec: Option<String> = db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT codec FROM media_items WHERE media_id = ?1",
            [media_id_for_path(path)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(codec.as_deref(), Some("flac"));
    assert_eq!(item.size_bytes, Some(4096));
    assert_eq!(
        item.external_artwork_url.as_deref(),
        Some("https://img.example.test/batch.jpg")
    );
}

#[test]
fn batch_media_metadata_merges_legacy_identity_like_single_write() {
    let db = AppDatabase::in_memory().unwrap();
    let canonical_path = "https://music.example.test/batch-merge.mp3";
    let legacy_path = "https://MUSIC.example.test/batch-merge.mp3";
    let canonical_media_id = media_id_for_path(canonical_path);
    let legacy_media_id = "legacy-batch-media-id";
    let now = now_epoch_secs_i64();

    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            r#"
            INSERT INTO media_items
                (media_id, source_path, source_kind, added_at, updated_at)
            VALUES (?1, ?2, 'remote', ?3, ?3)
            "#,
            params![canonical_media_id, canonical_path, now],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO media_items
                (media_id, source_path, source_kind, title, added_at, updated_at)
            VALUES (?1, ?2, 'remote', 'Legacy Batch Metadata', ?3, ?3)
            "#,
            params![legacy_media_id, legacy_path, now],
        )
        .unwrap();
    }

    let inputs = [MediaMetadataScanInput {
        codec: MediaCodecUpdate::Probed(Some("flac")),
        source_path: legacy_path,
        metadata: &TrackMetadata::default(),
        duration_secs: Some(123.0),
        sample_rate: Some(44_100),
        channels: Some(2),
        bitrate_bps: None,
        bits_per_sample: None,
        mtime: Some(20.0),
        created_at: None,
        size_bytes: Some(8192),
        cover_art_file: None,
    }];

    let results = db
        .record_media_metadata_batch_with_scan_info(&inputs)
        .unwrap();

    assert_eq!(results.len(), 1);
    assert!(matches!(
        results[0].as_deref(),
        Ok(value) if value == canonical_media_id.as_str()
    ));
    let item = db.media_metadata_for_path(legacy_path).unwrap().unwrap();
    assert_eq!(item.media_id, canonical_media_id);
    assert_eq!(item.source_path, legacy_path);
    assert_eq!(item.title.as_deref(), Some("Legacy Batch Metadata"));
    assert_eq!(item.duration_secs, Some(123.0));

    let conn = db.conn.lock().unwrap();
    let row_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM media_items WHERE media_id IN (?1, ?2)",
            params![item.media_id, legacy_media_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(row_count, 1);
}

#[test]
fn local_scan_metadata_fast_batch_writes_without_fallback() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "D:/Music/Artist/Album/Fast Local.flac";
    let media_id = media_id_for_path(path);
    let metadata = TrackMetadata {
        title: Some("Fast Local".to_string()),
        artist: Some("Scanner".to_string()),
        album: Some("Batch".to_string()),
        track_number: Some(7),
        disc_number: Some(1),
        genre: Some("Bench".to_string()),
        year: Some(2026),
        ..TrackMetadata::default()
    };
    let inputs = [MediaMetadataScanInput {
        codec: MediaCodecUpdate::Probed(Some("flac")),
        source_path: path,
        metadata: &metadata,
        duration_secs: Some(245.0),
        sample_rate: Some(96_000),
        channels: Some(2),
        bitrate_bps: Some(1_200_000.0),
        bits_per_sample: Some(24),
        mtime: Some(42.0),
        created_at: None,
        size_bytes: Some(65_536),
        cover_art_file: None,
    }];

    let report = db.record_local_scan_metadata_batch(&inputs).unwrap();

    assert_eq!(report.fallback_count, 0);
    assert_eq!(report.results.len(), 1);
    assert!(matches!(
        report.results[0].as_deref(),
        Ok(value) if value == media_id.as_str()
    ));
    let item = db.media_metadata_for_path(path).unwrap().unwrap();
    assert_eq!(item.media_id, media_id);
    assert_eq!(item.source_path, path);
    assert_eq!(item.source_kind, "local");
    assert_eq!(item.title.as_deref(), Some("Fast Local"));
    assert_eq!(item.artist.as_deref(), Some("Scanner"));
    assert_eq!(item.album.as_deref(), Some("Batch"));
    assert_eq!(item.duration_secs, Some(245.0));
    assert_eq!(item.sample_rate, Some(96_000));
    assert_eq!(item.channels, Some(2));
    assert_eq!(item.bitrate_bps, Some(1_200_000.0));
    assert_eq!(item.bits_per_sample, Some(24));
    assert_eq!(item.size_bytes, Some(65_536));

    let stored_codec = || {
        db.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT codec FROM media_items WHERE media_id = ?1",
                [&media_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
    };
    assert_eq!(stored_codec().as_deref(), Some("flac"));
    db.record_media_metadata(path, &metadata, None, None, None)
        .unwrap();
    assert_eq!(stored_codec().as_deref(), Some("flac"));

    let unknown = MediaMetadataScanInput {
        codec: MediaCodecUpdate::Probed(None),
        ..inputs[0]
    };
    let report = db.record_local_scan_metadata_batch(&[unknown]).unwrap();
    assert!(report.results[0].is_ok());
    assert_eq!(stored_codec(), None);

    // The identity-reconciling write path must apply the same probe semantics.
    db.record_media_metadata_batch_with_scan_info(&inputs)
        .unwrap()[0]
        .as_ref()
        .unwrap();
    assert_eq!(stored_codec().as_deref(), Some("flac"));
    db.record_media_metadata_batch_with_scan_info(&[unknown])
        .unwrap()[0]
        .as_ref()
        .unwrap();
    assert_eq!(stored_codec(), None);
}

#[test]
fn local_scan_metadata_can_store_file_backed_cover_art() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "D:/Music/Artist/Album/File Backed Cover.flac";
    let media_id = media_id_for_path(path);
    let temp_dir = std::env::temp_dir().join(format!(
        "audio_engine_cover_cache_{}_{}",
        std::process::id(),
        now_epoch_secs_i64()
    ));
    fs::create_dir_all(&temp_dir).unwrap();
    let cover_path = temp_dir.join("cover.jpg");
    fs::write(&cover_path, [9_u8, 8, 7, 6]).unwrap();
    let cover_path_string = cover_path.to_string_lossy().to_string();
    let metadata = TrackMetadata {
        title: Some("File Backed Cover".to_string()),
        ..TrackMetadata::default()
    };
    let inputs = [MediaMetadataScanInput {
        codec: MediaCodecUpdate::Probed(Some("flac")),
        source_path: path,
        metadata: &metadata,
        duration_secs: Some(180.0),
        sample_rate: Some(48_000),
        channels: Some(2),
        bitrate_bps: None,
        bits_per_sample: None,
        mtime: Some(70.0),
        created_at: None,
        size_bytes: Some(65_536),
        cover_art_file: Some(MediaMetadataCoverArtFileInput {
            path: &cover_path_string,
            mime_type: Some("image/jpeg"),
            byte_len: 4,
        }),
    }];

    let report = db.record_local_scan_metadata_batch(&inputs).unwrap();

    assert_eq!(report.fallback_count, 0);
    assert!(matches!(
        report.results[0].as_deref(),
        Ok(value) if value == media_id.as_str()
    ));
    let item = db.media_metadata_for_path(path).unwrap().unwrap();
    assert!(item.has_cover_art);
    let (image_is_null, stored_path): (i64, String) = {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT image_bytes IS NULL, file_path FROM cover_art_cache WHERE media_id = ?1",
            params![media_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(image_is_null, 1);
    assert_eq!(stored_path, cover_path_string);
    let cover = db
        .get_cover_art_for_media(&media_id)
        .unwrap()
        .expect("file backed cover");
    assert_eq!(cover.0.mime_type.as_deref(), Some("image/jpeg"));
    assert_eq!(cover.0.byte_len, 4);
    assert_eq!(cover.1, vec![9, 8, 7, 6]);

    fs::remove_file(&cover_path).unwrap();
    assert!(db.get_cover_art_for_media(&media_id).unwrap().is_none());
    let item = db.media_metadata_for_path(path).unwrap().unwrap();
    assert!(!item.has_cover_art);

    let _ = fs::remove_dir_all(temp_dir);
}

#[test]
fn local_scan_metadata_fast_batch_preserves_external_display_metadata() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "D:/Music/Artist/Album/Preserve Local.flac";
    db.record_external_media_metadata(
        path,
        Some("Existing Local Title"),
        Some("Existing Local Artist"),
        Some("Existing Local Album"),
        Some(200.0),
        Some("https://img.example.test/local.jpg"),
    )
    .unwrap();
    let inputs = [MediaMetadataScanInput {
        codec: MediaCodecUpdate::Probed(Some("flac")),
        source_path: path,
        metadata: &TrackMetadata::default(),
        duration_secs: Some(201.0),
        sample_rate: Some(48_000),
        channels: Some(2),
        bitrate_bps: None,
        bits_per_sample: None,
        mtime: Some(50.0),
        created_at: None,
        size_bytes: Some(8192),
        cover_art_file: None,
    }];

    let report = db.record_local_scan_metadata_batch(&inputs).unwrap();

    assert_eq!(report.fallback_count, 0);
    assert!(matches!(
        report.results[0].as_deref(),
        Ok(value) if value == media_id_for_path(path).as_str()
    ));
    let item = db.media_metadata_for_path(path).unwrap().unwrap();
    assert_eq!(item.title.as_deref(), Some("Existing Local Title"));
    assert_eq!(item.artist.as_deref(), Some("Existing Local Artist"));
    assert_eq!(item.album.as_deref(), Some("Existing Local Album"));
    assert_eq!(item.duration_secs, Some(201.0));
    assert_eq!(
        item.external_artwork_url.as_deref(),
        Some("https://img.example.test/local.jpg")
    );
}

#[test]
fn local_scan_metadata_fast_batch_fallback_reconciles_legacy_source_path_identity() {
    let db = AppDatabase::in_memory().unwrap();
    let canonical_path = "D:/Music/Artist/Album/Legacy Local.flac";
    let canonical_media_id = media_id_for_path(canonical_path);
    let legacy_media_id = "legacy-local-media-id";
    let now = now_epoch_secs_i64();

    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            r#"
            INSERT INTO media_items
                (media_id, source_path, source_kind, title, external_artwork_url, added_at, updated_at)
            VALUES (?1, ?2, 'local', 'Legacy Local Metadata', 'https://img.example.test/legacy-local.jpg', ?3, ?3)
            "#,
            params![legacy_media_id, canonical_path, now],
        )
        .unwrap();
    }

    let inputs = [MediaMetadataScanInput {
        codec: MediaCodecUpdate::Probed(Some("flac")),
        source_path: canonical_path,
        metadata: &TrackMetadata::default(),
        duration_secs: Some(321.0),
        sample_rate: Some(44_100),
        channels: Some(2),
        bitrate_bps: Some(800_000.0),
        bits_per_sample: Some(16),
        mtime: Some(60.0),
        created_at: None,
        size_bytes: Some(16_384),
        cover_art_file: None,
    }];

    let report = db.record_local_scan_metadata_batch(&inputs).unwrap();

    assert_eq!(report.fallback_count, 1);
    assert!(matches!(
        report.results[0].as_deref(),
        Ok(value) if value == canonical_media_id.as_str()
    ));
    let item = db.media_metadata_for_path(canonical_path).unwrap().unwrap();
    assert_eq!(item.media_id, canonical_media_id);
    assert_eq!(item.source_path, canonical_path);
    assert_eq!(item.source_kind, "local");
    assert_eq!(item.title.as_deref(), Some("Legacy Local Metadata"));
    assert_eq!(
        item.external_artwork_url.as_deref(),
        Some("https://img.example.test/legacy-local.jpg")
    );
    assert_eq!(item.duration_secs, Some(321.0));
    assert_eq!(item.sample_rate, Some(44_100));
    assert_eq!(item.channels, Some(2));
    assert_eq!(item.size_bytes, Some(16_384));

    let conn = db.conn.lock().unwrap();
    let row_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM media_items WHERE media_id IN (?1, ?2)",
            params![canonical_media_id, legacy_media_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(row_count, 1);
}

#[test]
fn media_item_queries_do_not_stat_files_when_size_is_missing() {
    let db = AppDatabase::in_memory().unwrap();
    let file_path = std::env::temp_dir().join(format!(
        "audio_engine_missing_size_{}_{}.flac",
        std::process::id(),
        now_epoch_secs_i64()
    ));
    fs::write(&file_path, [1_u8, 2, 3, 4]).unwrap();
    let source_path = file_path.to_string_lossy().to_string();

    let media_id = db.record_media_stub(&source_path).unwrap();
    let root_path = file_path.parent().unwrap().to_string_lossy().to_string();
    let root_id = db
        .upsert_library_root(
            None,
            &root_path,
            LibraryRootSourceKind::Local,
            "Temp",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();
    add_library_membership(&db, root_id, &media_id);

    let item = db.media_metadata_for_path(&source_path).unwrap().unwrap();
    assert_eq!(item.size_bytes, None);

    let list_item = db
        .list_media_items()
        .unwrap()
        .into_iter()
        .find(|item| item.source_path == source_path)
        .unwrap();
    assert_eq!(list_item.size_bytes, None);

    let summary = catalog::tracks(&db)
        .unwrap()
        .into_iter()
        .find(|track| track.media_id == item.media_id)
        .unwrap();
    assert_eq!(summary.size_bytes, None);

    let _ = fs::remove_file(file_path);
}

#[test]
fn record_media_stub_normalizes_legacy_media_id_for_existing_source_path() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "https://Music.Example.test/Stream.mp3";
    let canonical_media_id = media_id_for_path(path);
    let legacy_media_id = "https://music.example.test/stream.mp3?legacy";
    let now = now_epoch_secs_i64();
    let root_id = db
        .upsert_library_root(
            None,
            "https://music.example.test",
            LibraryRootSourceKind::WebDav,
            "Web",
            LibraryRootScanStatus::Completed,
        )
        .unwrap();

    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            r#"
                INSERT INTO media_items
                    (media_id, source_path, source_kind, title, artist, added_at, updated_at)
                VALUES (?1, ?2, 'remote', 'Legacy Title', 'Legacy Artist', ?3, ?3)
                "#,
            params![legacy_media_id, path, now],
        )
        .unwrap();
        conn.execute(
            r#"
            INSERT INTO library_root_memberships (root_id, media_id, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?3)
            "#,
            params![root_id, legacy_media_id, now],
        )
        .unwrap();
        conn.execute(
            r#"
                INSERT INTO playback_queue_entries
                    (queue_id, position_index, source_path, media_id, status, added_at, updated_at)
                VALUES ('active', 0, ?1, ?2, 'queued', ?3, ?3)
                "#,
            params![path, legacy_media_id, now],
        )
        .unwrap();
        conn.execute(
            r#"
                INSERT INTO playback_sessions
                    (media_id, source_path, status, started_at, updated_at, exclusive_mode)
                VALUES (?1, ?2, 'loaded', ?3, ?3, 0)
                "#,
            params![legacy_media_id, path, now],
        )
        .unwrap();
        conn.execute(
            r#"
                INSERT INTO playback_history
                    (media_id, source_path, event_type, event_at)
                VALUES (?1, ?2, 'load_requested', ?3)
                "#,
            params![legacy_media_id, path, now],
        )
        .unwrap();
    }

    let recorded_media_id = db.record_media_stub(path).unwrap();

    assert_eq!(recorded_media_id, canonical_media_id);
    let item = db.media_metadata_for_path(path).unwrap().unwrap();
    assert_eq!(item.media_id, canonical_media_id);
    assert_eq!(item.source_path, path);
    assert_eq!(item.title.as_deref(), Some("Legacy Title"));
    assert_eq!(item.artist.as_deref(), Some("Legacy Artist"));

    let queue = db.list_queue_entries("active").unwrap();
    assert_eq!(queue[0].media_id, Some(canonical_media_id.clone()));
    assert_eq!(queue[0].title.as_deref(), Some("Legacy Title"));

    let conn = db.conn.lock().unwrap();
    let legacy_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM media_items WHERE media_id = ?1",
            params![legacy_media_id],
            |row| row.get(0),
        )
        .unwrap();
    let session_media_id: Option<String> = conn
        .query_row(
            "SELECT media_id FROM playback_sessions WHERE source_path = ?1",
            params![path],
            |row| row.get(0),
        )
        .unwrap();
    let history_media_id: Option<String> = conn
        .query_row(
            "SELECT media_id FROM playback_history WHERE source_path = ?1",
            params![path],
            |row| row.get(0),
        )
        .unwrap();
    let membership_media_id: String = conn
        .query_row(
            "SELECT media_id FROM library_root_memberships WHERE root_id = ?1",
            params![root_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy_count, 0);
    assert_eq!(
        session_media_id.as_deref(),
        Some(canonical_media_id.as_str())
    );
    assert_eq!(
        history_media_id.as_deref(),
        Some(canonical_media_id.as_str())
    );
    assert_eq!(membership_media_id, canonical_media_id);
}

#[test]
fn record_media_stub_merges_duplicate_legacy_and_canonical_rows() {
    let db = AppDatabase::in_memory().unwrap();
    let canonical_path = "https://music.example.test/stream.mp3";
    let legacy_path = "https://MUSIC.example.test/stream.mp3";
    let canonical_media_id = media_id_for_path(canonical_path);
    let legacy_media_id = "legacy-media-id";
    let now = now_epoch_secs_i64();

    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            r#"
                INSERT INTO media_items
                    (media_id, source_path, source_kind, added_at, updated_at)
                VALUES (?1, ?2, 'remote', ?3, ?3)
                "#,
            params![canonical_media_id, canonical_path, now],
        )
        .unwrap();
        conn.execute(
                r#"
                INSERT INTO media_items
                    (media_id, source_path, source_kind, title, external_artwork_url, added_at, updated_at)
                VALUES (?1, ?2, 'remote', 'Legacy Metadata', 'https://img.example.test/cover.jpg', ?3, ?3)
                "#,
                params![legacy_media_id, legacy_path, now],
            )
            .unwrap();
        conn.execute(
            r#"
                INSERT INTO online_track_sources
                    (media_id, source_path, provider, track_id, resolved_at)
                VALUES (?1, ?2, 'ncm', '42', ?3)
                "#,
            params![legacy_media_id, legacy_path, now],
        )
        .unwrap();
    }

    let recorded_media_id = db.record_media_stub(legacy_path).unwrap();

    assert_eq!(recorded_media_id, canonical_media_id);
    let item = db.media_metadata_for_path(legacy_path).unwrap().unwrap();
    assert_eq!(item.media_id, canonical_media_id);
    assert_eq!(item.source_path, legacy_path);
    assert_eq!(item.title.as_deref(), Some("Legacy Metadata"));
    assert_eq!(
        item.external_artwork_url.as_deref(),
        Some("https://img.example.test/cover.jpg")
    );

    let track_source = db
        .online_track_source_for_path(legacy_path)
        .unwrap()
        .unwrap();
    assert_eq!(track_source.media_id, canonical_media_id);
    assert_eq!(track_source.track_id, TrackId::Ncm(42));

    let conn = db.conn.lock().unwrap();
    let row_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM media_items WHERE media_id IN (?1, ?2)",
            params![canonical_media_id, legacy_media_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(row_count, 1);
}

#[test]
fn media_id_normalizes_paths_for_state_exposure() {
    assert_eq!(
        media_id_for_path("D:\\Music\\Artist\\Track.FLAC"),
        "d:/music/artist/track.flac"
    );
    assert_eq!(
        media_id_for_path(r"\\?\D:\Music\Artist\Track.FLAC"),
        "d:/music/artist/track.flac"
    );
    assert_eq!(
        media_id_for_path("//?/D:/Music/Artist/Track.FLAC"),
        "d:/music/artist/track.flac"
    );
    assert_eq!(
        media_id_for_path("//?/UNC/Server/Share/Artist/Track.FLAC"),
        "server/share/artist/track.flac"
    );
}

#[test]
fn media_art_lookup_accepts_raw_and_normalized_identity() {
    let db = AppDatabase::in_memory().unwrap();
    let metadata = TrackMetadata {
        cover_art: Some(vec![9, 8, 7]),
        cover_art_mime: Some("image/jpeg".to_string()),
        ..TrackMetadata::default()
    };

    let media_id = db
        .record_media_metadata(
            r"D:\Music\Artist\Track.flac",
            &metadata,
            Some(120.0),
            Some(44100),
            Some(2),
        )
        .unwrap();

    assert_eq!(media_id, "d:/music/artist/track.flac");
    assert_eq!(
        db.source_path_for_media_id(r"\\?\D:\Music\Artist\Track.FLAC")
            .unwrap()
            .as_deref(),
        Some(r"D:\Music\Artist\Track.flac")
    );
    assert_eq!(
        db.get_cover_art_for_media(r"\\?\D:\Music\Artist\Track.FLAC")
            .unwrap()
            .expect("cover art")
            .1,
        vec![9, 8, 7]
    );
}

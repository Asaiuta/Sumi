use super::*;
use crate::decoder::TrackMetadata;
use crate::webdav::WebDavConfig;
use crate::TrackId;
use rusqlite::params;
use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

fn add_library_membership(db: &AppDatabase, root_id: i64, media_id: &str) {
    let conn = db.conn.lock().unwrap();
    conn.execute(
        r#"
        INSERT INTO library_root_memberships (root_id, media_id, created_at, updated_at)
        VALUES (?1, ?2, 1, 1)
        "#,
        params![root_id, media_id],
    )
    .unwrap();
}

fn table_row_count(db: &AppDatabase, table: &str) -> i64 {
    let conn = db.conn.lock().unwrap();
    conn.query_row(&format!("SELECT COUNT(*) FROM {}", table), [], |row| {
        row.get(0)
    })
    .unwrap()
}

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
        QueueEntryReadError::Sqlite { entry_id, source } => {
            assert_eq!(entry_id, 999);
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
        Err(QueueEntryReadError::LockPoisoned { entry_id: 7 })
    ));
}

#[test]
fn persists_webdav_and_history() {
    let db = AppDatabase::in_memory().unwrap();

    let cfg = WebDavConfig {
        base_url: "https://example.test/music".to_string(),
        username: Some("alice".to_string()),
        password: Some("secret".to_string()),
    };
    db.save_primary_webdav_source(&cfg).unwrap();
    let loaded = db.load_primary_webdav_source().unwrap().unwrap();
    assert_eq!(loaded.base_url, cfg.base_url);
    assert_eq!(loaded.username, cfg.username);
    assert_eq!(loaded.password, cfg.password);
    let sources = db.list_webdav_sources().unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].source_key, "primary");
    assert!(sources[0].is_default);
    assert_eq!(sources[0].base_url, cfg.base_url);

    let snapshot = PlaybackRuntimeSnapshot {
        position_secs: Some(1.5),
        duration_secs: Some(180.0),
        volume: Some(0.7),
        device_id: Some(1),
        exclusive_mode: true,
    };
    let session_id = db
        .start_playback_session("D:/music/test.flac", "loading", &snapshot)
        .unwrap();
    db.append_playback_history(
        Some(session_id),
        "D:/music/test.flac",
        "load_requested",
        Some(1.5),
        Some(&serde_json::json!({ "source": "test" })),
    )
    .unwrap();

    let history = db.recent_playback_history(10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].event_type, "load_requested");
}

#[test]
fn persists_ncm_accounts_without_serializing_cookie() {
    let db = AppDatabase::in_memory().unwrap();
    let record = db
        .upsert_ncm_account(&NcmAccountUpsert {
            user_id: 42,
            nickname: Some("Ada".to_string()),
            avatar_url: Some("https://example.test/a.jpg".to_string()),
            cookie: "MUSIC_U=secret".to_string(),
            vip_type: Some(11),
            level: Some(8),
            signin_at_ms: None,
        })
        .unwrap();

    assert!(record.has_cookie);
    assert_eq!(record.cookie, "MUSIC_U=secret");
    assert_eq!(
        db.active_ncm_cookie().unwrap().as_deref(),
        Some("MUSIC_U=secret")
    );

    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json.get("has_cookie").and_then(|v| v.as_bool()), Some(true));
    assert!(json.get("cookie").is_none());
}

#[test]
fn deleting_active_ncm_account_clears_active_state() {
    let db = AppDatabase::in_memory().unwrap();
    db.upsert_ncm_account(&NcmAccountUpsert {
        user_id: 7,
        nickname: None,
        avatar_url: None,
        cookie: "MUSIC_U=gone".to_string(),
        vip_type: None,
        level: None,
        signin_at_ms: None,
    })
    .unwrap();

    db.delete_ncm_account(7).unwrap();

    assert!(db.active_ncm_cookie().unwrap().is_none());
    let (accounts, active_user_id) = db.list_ncm_accounts().unwrap();
    assert!(accounts.is_empty());
    assert_eq!(active_user_id, None);
}

#[test]
fn clearing_active_ncm_account_keeps_saved_account() {
    let db = AppDatabase::in_memory().unwrap();
    db.upsert_ncm_account(&NcmAccountUpsert {
        user_id: 8,
        nickname: Some("Ada".to_string()),
        avatar_url: None,
        cookie: "MUSIC_U=saved".to_string(),
        vip_type: None,
        level: None,
        signin_at_ms: None,
    })
    .unwrap();

    db.clear_active_ncm_account().unwrap();

    assert!(db.active_ncm_cookie().unwrap().is_none());
    let (accounts, active_user_id) = db.list_ncm_accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].user_id, 8);
    assert_eq!(active_user_id, None);
}

#[test]
fn persists_ncm_track_source_and_scrobble_marker() {
    let db = AppDatabase::in_memory().unwrap();
    let source_path = "https://stream.example.test/song.mp3";

    let record = db
        .record_online_track_source(
            source_path,
            TrackId::Ncm(42),
            Some("https://music.163.com/#/song?id=42"),
        )
        .unwrap();

    assert_eq!(record.track_id, TrackId::Ncm(42));
    assert_eq!(record.source_path, source_path);
    assert_eq!(
        db.online_track_source_for_path(source_path)
            .unwrap()
            .unwrap(),
        record
    );

    db.mark_online_track_scrobbled(source_path, 37).unwrap();
    let updated = db
        .online_track_source_for_path(source_path)
        .unwrap()
        .unwrap();
    assert_eq!(updated.scrobble_secs, Some(37));
    assert!(updated.scrobbled_at_epoch_secs.is_some());
}

#[test]
fn playback_history_includes_media_metadata() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "https://music.example.test/song.mp3";
    db.record_external_media_metadata(
        path,
        Some("Online Song"),
        Some("Online Artist"),
        Some("Online Album"),
        Some(213.5),
        Some("https://img.example.test/song.jpg"),
    )
    .unwrap();
    db.append_playback_history(None, path, "play", Some(0.0), None)
        .unwrap();

    let history = db.recent_playback_history(10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].title.as_deref(), Some("Online Song"));
    assert_eq!(history[0].artist.as_deref(), Some("Online Artist"));
    assert_eq!(history[0].album.as_deref(), Some("Online Album"));
    assert_eq!(history[0].duration_secs, Some(213.5));
    assert_eq!(
        history[0].external_artwork_url.as_deref(),
        Some("https://img.example.test/song.jpg")
    );
}

#[test]
fn playback_history_includes_ncm_track_identity() {
    let db = AppDatabase::in_memory().unwrap();
    let path = "https://m701.music.126.net/song.mp3";
    db.record_external_media_metadata(
        path,
        Some("NCM Song"),
        Some("NCM Artist"),
        Some("NCM Album"),
        Some(187.0),
        Some("https://p1.music.126.net/cover.jpg"),
    )
    .unwrap();
    db.record_online_track_source(
        path,
        TrackId::Ncm(12345),
        Some("https://music.163.com/#/song?id=12345"),
    )
    .unwrap();
    db.append_playback_history(None, path, "play", Some(0.0), None)
        .unwrap();

    let history = db.recent_playback_history(10).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].track_id, Some(TrackId::Ncm(12345)));
    assert_eq!(
        history[0].ncm_source_page_url.as_deref(),
        Some("https://music.163.com/#/song?id=12345")
    );
    assert_eq!(
        history[0].external_artwork_url.as_deref(),
        Some("https://p1.music.126.net/cover.jpg")
    );
}

#[test]
fn recent_tracks_deduplicate_before_limiting_and_clear_only_history() {
    let db = AppDatabase::in_memory().unwrap();
    let local = "D:/Music/history-local.flac";
    db.record_media_stub(local).unwrap();
    db.append_playback_history(None, local, "load_requested", Some(0.0), None)
        .unwrap();
    for path in [
        "https://example.test/old.mp3",
        "https://example.test/new.mp3",
    ] {
        db.record_media_stub(path).unwrap();
        db.record_online_track_source(path, TrackId::Ncm(12345), None)
            .unwrap();
        db.append_playback_history(None, path, "play", Some(0.0), None)
            .unwrap();
    }
    // Hundreds of UI transport events must not evict older distinct tracks.
    for _ in 0..600 {
        db.append_playback_history(None, local, "seek", Some(20.0), None)
            .unwrap();
    }
    let rows = db.recent_playback_tracks(2).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].source_path, "https://example.test/new.mp3");
    assert_eq!(rows[0].track_id, Some(TrackId::Ncm(12345)));
    assert_eq!(rows[1].source_path, local);
    assert_eq!(db.recent_playback_tracks(1).unwrap().len(), 1);
    assert_eq!(db.clear_playback_history().unwrap(), 603);
    assert!(db.recent_playback_history(10).unwrap().is_empty());
    assert!(db.recent_playback_tracks(10).unwrap().is_empty());
    assert!(db.media_metadata_for_path(local).unwrap().is_some());
    assert!(db
        .online_track_source_for_path("https://example.test/new.mp3")
        .unwrap()
        .is_some());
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
    assert_eq!(results[0].as_deref(), Ok(media_id_for_path(path).as_str()));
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
    assert_eq!(results[0].as_deref(), Ok(canonical_media_id.as_str()));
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
    assert_eq!(report.results[0].as_deref(), Ok(media_id.as_str()));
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
    assert_eq!(report.results[0].as_deref(), Ok(media_id.as_str()));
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
    assert_eq!(
        report.results[0].as_deref(),
        Ok(media_id_for_path(path).as_str())
    );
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
    assert_eq!(
        report.results[0].as_deref(),
        Ok(canonical_media_id.as_str())
    );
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
        .upsert_library_root(None, &root_path, "local", "Temp", "completed")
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

    let summary = db
        .list_library_track_summaries()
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
            "webdav",
            "Web",
            "completed",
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
                QueueEntryInput::new("D:/music/x.flac"),
                QueueEntryInput::new("D:/music/y.flac"),
            ],
            QueuePlacement::After(Some(original[0].entry_id)),
        )
        .unwrap();
    assert!(!inserted.projection_requires_reload);
    let after_insert = db.list_queue_entries("active").unwrap();
    assert_eq!(
        after_insert
            .iter()
            .map(|entry| entry.source_path.as_str())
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
    assert!(after_insert
        .windows(2)
        .all(|pair| pair[0].position_index < pair[1].position_index));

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
            .map(|entry| entry.source_path.as_str())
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
            &[QueueEntryInput::new("D:/music/never-added.flac")],
            QueuePlacement::Before(i64::MAX),
        )
        .unwrap_err();
    assert!(error.contains("anchor"));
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
            &[QueueEntryInput::new("D:/music/x.flac")],
            QueuePlacement::Before(before[1].entry_id),
        )
        .unwrap();

    assert!(inserted.projection_requires_reload);
    assert_eq!(inserted.entry_ids.len(), 1);
    assert_eq!(
        db.list_queue_entries("active")
            .unwrap()
            .iter()
            .map(|entry| entry.source_path.as_str())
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

    assert!(db
        .move_queue_entry(
            "active",
            before[2].entry_id,
            QueueMovePlacement::Before(before[1].entry_id),
        )
        .unwrap());

    let rebalanced = db.list_queue_entries("active").unwrap();
    assert_eq!(
        rebalanced
            .iter()
            .map(|entry| entry.entry_id)
            .collect::<Vec<_>>(),
        [before[0].entry_id, before[2].entry_id, before[1].entry_id]
    );
    assert!(rebalanced
        .windows(2)
        .all(|pair| { pair[0].shuffle_index.unwrap() < pair[1].shuffle_index.unwrap() }));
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
        Some(&before[0].source_path),
        None,
        false,
        false,
    )
    .unwrap();

    let inserted = db
        .insert_queue_entries_with_sources(
            "active",
            &[
                QueueEntryInput::new("D:/music/next-a.flac"),
                QueueEntryInput::new("D:/music/next-b.flac"),
            ],
            QueuePlacement::Next,
        )
        .unwrap();
    assert_eq!(inserted.entry_ids.len(), 2);
    let after = db.list_queue_entries("active").unwrap();
    assert_eq!(
        after
            .iter()
            .map(|entry| entry.source_path.as_str())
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
        .map(|entry| {
            (
                entry.entry_id,
                entry.position_index,
                entry.source_path.clone(),
            )
        })
        .collect::<Vec<_>>();
    assert!(db
        .move_queue_entry(
            "active",
            after[1].entry_id,
            QueueMovePlacement::Before(after[1].entry_id),
        )
        .is_err());
    assert!(db
        .move_queue_entry(
            "active",
            after[1].entry_id,
            QueueMovePlacement::Before(i64::MAX),
        )
        .is_err());
    let after_invalid = db.list_queue_entries("active").unwrap();
    assert_eq!(
        after_invalid
            .iter()
            .map(|entry| (
                entry.entry_id,
                entry.position_index,
                entry.source_path.clone()
            ))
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
            .map(|entry| entry.source_path.as_str())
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
            .map(|entry| entry.source_path.as_str())
            .collect::<Vec<_>>(),
        [
            "D:/music/first.flac",
            "D:/music/second.flac",
            "D:/music/third.flac"
        ]
    );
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
        Some(&initial[0].source_path),
        None,
        false,
        false,
    )
    .unwrap();

    let moved = db
        .insert_or_move_queue_entries_next_with_sources(
            "active",
            &[QueueEntryInput::new("D:/music/later.flac")],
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
                QueueEntryInput::new("D:/music/next.flac"),
                QueueEntryInput::new("D:/music/new.flac"),
                QueueEntryInput::new("D:/music/new.flac"),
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
            .filter(|entry| entry.source_path == "D:/music/new.flac")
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
    db.mark_queue_entry_status("active", target_id, "playing")
        .unwrap();

    assert!(db
        .refresh_queue_entry_source("active", target_id, old_path, fresh_path)
        .unwrap());

    let refreshed = db.queue_entry_by_id("active", target_id).unwrap().unwrap();
    let duplicate = db
        .queue_entry_by_id("active", duplicate_id)
        .unwrap()
        .unwrap();
    let fresh_media_id = media_id_for_path(fresh_path);
    let old_media_id = media_id_for_path(old_path);
    assert_eq!(refreshed.entry_id, target_id);
    assert_eq!(refreshed.source_path, fresh_path);
    assert_eq!(refreshed.media_id.as_deref(), Some(fresh_media_id.as_str()));
    assert_eq!(refreshed.position_index, entries[0].position_index);
    assert_eq!(refreshed.shuffle_index, Some(17));
    assert_eq!(refreshed.status, "playing");
    assert_eq!(duplicate.source_path, old_path);
    assert_eq!(duplicate.media_id.as_deref(), Some(old_media_id.as_str()));
    assert!(!db
        .refresh_queue_entry_source(
            "active",
            target_id,
            old_path,
            "https://music.example.test/stale.flac"
        )
        .unwrap());
    assert_eq!(
        db.queue_entry_by_id("active", target_id)
            .unwrap()
            .unwrap()
            .source_path,
        fresh_path
    );
}

#[test]
fn manages_multiple_webdav_sources_and_default_switching() {
    let db = AppDatabase::in_memory().unwrap();

    let primary = WebDavConfig {
        base_url: "https://example.test/primary".to_string(),
        username: Some("alice".to_string()),
        password: Some("secret-a".to_string()),
    };
    let archive = WebDavConfig {
        base_url: "https://example.test/archive".to_string(),
        username: Some("bob".to_string()),
        password: Some("secret-b".to_string()),
    };

    db.upsert_webdav_source("primary", "Primary", &primary, true)
        .unwrap();
    db.upsert_webdav_source("archive", "Archive", &archive, false)
        .unwrap();

    let loaded = db.load_primary_webdav_source().unwrap().unwrap();
    assert_eq!(loaded.base_url, primary.base_url);

    let sources = db.list_webdav_sources().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].source_key, "primary");
    assert!(sources[0].is_default);
    assert_eq!(sources[1].source_key, "archive");
    assert!(!sources[1].is_default);

    let archive_loaded = db
        .load_webdav_source_config("archive")
        .unwrap()
        .expect("archive source");
    assert_eq!(archive_loaded.display_name, "Archive");
    assert_eq!(archive_loaded.config.base_url, archive.base_url);

    // Saving credentials without asking to promote a source must preserve the
    // existing default; switching the default is a separate operation.
    let updated_primary = WebDavConfig {
        password: Some("updated-secret".into()),
        ..primary.clone()
    };
    db.upsert_webdav_source("primary", "Primary", &updated_primary, false)
        .unwrap();
    assert!(db.get_webdav_source("primary").unwrap().unwrap().is_default);
    assert_eq!(
        db.load_primary_webdav_source().unwrap().unwrap().password,
        updated_primary.password
    );
    assert_eq!(
        db.list_webdav_sources()
            .unwrap()
            .iter()
            .filter(|source| source.is_default)
            .count(),
        1
    );

    let new_default = db
        .set_default_webdav_source("archive")
        .unwrap()
        .expect("archive default config");
    assert_eq!(new_default.base_url, archive.base_url);
    let loaded = db.load_primary_webdav_source().unwrap().unwrap();
    assert_eq!(loaded.base_url, archive.base_url);

    let fallback = db
        .delete_webdav_source("archive")
        .unwrap()
        .expect("fallback config");
    assert_eq!(fallback.base_url, primary.base_url);
    let loaded = db.load_primary_webdav_source().unwrap().unwrap();
    assert_eq!(loaded.base_url, primary.base_url);

    let deleted_non_default = db.delete_webdav_source("primary").unwrap();
    assert!(deleted_non_default.is_some());
    assert!(db.load_primary_webdav_source().unwrap().is_none());
}

#[test]
fn persists_analysis_tasks() {
    let db = AppDatabase::in_memory().unwrap();
    let result = serde_json::json!({ "integrated_lufs": -14.2 });

    db.upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
        task_id: 42,
        task_type: "scan_loudness",
        source_path: "D:/music/test.flac",
        status: "success",
        store_result: true,
        created_at_epoch_secs: 100,
        updated_at_epoch_secs: 101,
        result: Some(&result),
        error: None,
    })
    .unwrap();

    let stored = db.get_analysis_task(42).unwrap().unwrap();
    assert_eq!(stored.task_id, 42);
    assert_eq!(stored.status, "success");
    assert_eq!(stored.result.unwrap()["integrated_lufs"], -14.2);

    db.upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
        task_id: 43,
        task_type: "library_scan",
        source_path: "/library",
        status: "success",
        store_result: true,
        created_at_epoch_secs: 102,
        updated_at_epoch_secs: 103,
        result: Some(&serde_json::json!({ "indexed_files": 3 })),
        error: None,
    })
    .unwrap();
    let only_library_scans = db
        .recent_analysis_tasks_by_type(Some("library_scan"), 10)
        .unwrap();
    assert_eq!(only_library_scans.len(), 1);
    assert_eq!(only_library_scans[0].task_id, 43);
}

#[test]
fn persists_library_roots_and_queue_entries() {
    let db = AppDatabase::in_memory().unwrap();

    let root_id = db
        .upsert_library_root(None, "D:/music", "local", "Music", "idle")
        .unwrap();
    db.update_library_root_scan_status(root_id, "completed", Some(12), Some(10), Some(20))
        .unwrap();

    let remote_root_id = db
        .upsert_library_root(Some("archive"), "/library", "webdav", "Archive", "idle")
        .unwrap();
    db.update_library_root_scan_status(remote_root_id, "scanning", None, Some(30), None)
        .unwrap();

    let roots = db.list_library_roots().unwrap();
    assert_eq!(roots.len(), 2);
    let local_root = roots
        .iter()
        .find(|root| root.source_kind == "local")
        .unwrap();
    assert_eq!(local_root.track_count, 12);
    assert_eq!(local_root.scan_status, "completed");
    assert!(local_root.source_key.is_none());
    let remote_root = roots
        .iter()
        .find(|root| root.source_kind == "webdav")
        .unwrap();
    assert_eq!(remote_root.source_key.as_deref(), Some("archive"));
    assert_eq!(remote_root.source_path, "/library");
    assert_eq!(remote_root.scan_status, "scanning");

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
            .upsert_library_root(Some("first"), "/first", "webdav", "First", "completed")
            .unwrap();
        let first_media = db.record_media_stub(first_path).unwrap();
        add_library_membership(&db, first_root, &first_media);

        db.replace_queue_entries_with_sources(
            "active",
            &[
                QueueEntryInput::new(first_path),
                QueueEntryInput::with_source_key(second_path, "second"),
            ],
        )
        .unwrap();
    }

    {
        let db = AppDatabase::open(&db_path).unwrap();
        let queue = db.list_queue_entries("active").unwrap();
        assert_eq!(queue.len(), 2);
        assert_eq!(queue[0].source_key.as_deref(), Some("first"));
        assert_eq!(queue[1].source_key.as_deref(), Some("second"));
        assert_eq!(queue[0].source_identity, "webdav");
        assert_eq!(queue[1].source_identity, "webdav");

        db.delete_webdav_source("first").unwrap();
        let queue = db.list_queue_entries("active").unwrap();
        assert_eq!(queue[0].source_key, None);
        assert_eq!(queue[1].source_key.as_deref(), Some("second"));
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
                QueueEntryInput::with_source_key(shared_url, "first"),
                QueueEntryInput::with_source_key(shared_url, "second"),
            ],
        )
        .unwrap();
    }

    {
        let db = AppDatabase::open(&db_path).unwrap();
        let queue = db.list_queue_entries("active").unwrap();
        assert_eq!(queue.len(), 2);
        assert_ne!(queue[0].entry_id, queue[1].entry_id);
        assert_eq!(queue[0].source_path, shared_url);
        assert_eq!(queue[1].source_path, shared_url);
        assert_eq!(queue[0].source_key.as_deref(), Some("first"));
        assert_eq!(queue[1].source_key.as_deref(), Some("second"));
        assert!(queue.iter().all(|entry| entry.source_identity == "webdav"));

        let first = db.peek_next_queue_entry("active", None).unwrap().unwrap();
        let second = db
            .peek_next_queue_entry("active", Some(first.entry_id))
            .unwrap()
            .unwrap();
        assert_eq!(first.entry_id, queue[0].entry_id);
        assert_eq!(second.entry_id, queue[1].entry_id);

        db.mark_queue_entry_status("active", first.entry_id, "played")
            .unwrap();
        let statuses = db.list_queue_entries("active").unwrap();
        assert_eq!(
            statuses
                .iter()
                .find(|entry| entry.entry_id == first.entry_id)
                .unwrap()
                .status,
            "played"
        );
        assert_eq!(
            statuses
                .iter()
                .find(|entry| entry.entry_id == second.entry_id)
                .unwrap()
                .status,
            "queued"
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
fn local_playlists_prepend_remove_and_cascade_deleted_media() {
    let db = AppDatabase::in_memory().unwrap();
    let media_a = db.record_media_stub("D:/music/a.flac").unwrap();
    let media_b = db.record_media_stub("D:/music/b.flac").unwrap();
    let media_c = db.record_media_stub("D:/music/c.flac").unwrap();
    let playlist = db.create_local_playlist("Road", Some("drive")).unwrap();

    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, &[media_a.clone(), media_b.clone()])
            .unwrap(),
        2
    );
    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, std::slice::from_ref(&media_c))
            .unwrap(),
        1
    );
    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        vec![media_c.as_str(), media_a.as_str(), media_b.as_str()]
    );
    assert_eq!(detail.playlist.track_count, 3);

    assert_eq!(
        db.remove_media_from_local_playlist(&playlist.playlist_id, std::slice::from_ref(&media_a))
            .unwrap(),
        1
    );
    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        vec![media_c.as_str(), media_b.as_str()]
    );

    assert_eq!(
        db.delete_media_items(std::slice::from_ref(&media_c))
            .unwrap(),
        1
    );
    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        vec![media_b.as_str()]
    );
    assert_eq!(detail.playlist.track_count, 1);
}

#[test]
fn deleting_library_root_removes_local_media_and_playlist_refs() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(None, "D:/music", "local", "Music", "completed")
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
        .upsert_library_root(None, "D:/music", "local", "Music", "scanning")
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
fn local_playlist_batch_add_filters_invalid_ids_across_lookup_chunks() {
    let db = AppDatabase::in_memory().unwrap();
    let media_ids = (0..505)
        .map(|index| {
            db.record_media_stub(&format!("D:/music/batch-{}.flac", index))
                .unwrap()
        })
        .collect::<Vec<_>>();
    let playlist = db.create_local_playlist("Batch", None).unwrap();

    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, &[media_ids[0].clone()])
            .unwrap(),
        1
    );

    let mut requested = media_ids.clone();
    requested.push(media_ids[1].clone());
    requested.push("missing-media-id".to_string());
    requested.push("   ".to_string());

    assert_eq!(
        db.add_media_to_local_playlist(&playlist.playlist_id, &requested)
            .unwrap(),
        504
    );

    let detail = db
        .get_local_playlist(&playlist.playlist_id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.playlist.track_count, 505);
    assert_eq!(
        detail
            .items
            .iter()
            .map(|item| item.media_id.as_str())
            .collect::<Vec<_>>(),
        media_ids[1..]
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(media_ids[0].as_str()))
            .collect::<Vec<_>>()
    );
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
            .map(|entry| entry.source_path.as_str())
            .collect::<Vec<_>>(),
        natural
            .iter()
            .map(|entry| entry.source_path.as_str())
            .collect::<Vec<_>>(),
    );

    db.unshuffle_entries("active").unwrap();
    let restored = db.list_queue_entries("active").unwrap();
    assert!(restored.iter().all(|entry| entry.shuffle_index.is_none()));
    assert_eq!(
        restored
            .iter()
            .map(|entry| entry.source_path.as_str())
            .collect::<Vec<_>>(),
        natural
            .iter()
            .map(|entry| entry.source_path.as_str())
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
    assert_eq!(first.source_path, "D:/music/b.flac");

    let next = db
        .peek_next_queue_entry("active", Some(first.entry_id))
        .unwrap()
        .unwrap();
    assert_eq!(next.source_path, "D:/music/c.flac");

    let previous = db
        .peek_previous_queue_entry("active", Some(next.entry_id))
        .unwrap()
        .unwrap();
    assert_eq!(previous.source_path, "D:/music/b.flac");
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
    assert_eq!(first_shuffled.status, "played");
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
    db.mark_queue_entry_status("active", entries[0].entry_id, "played")
        .unwrap();
    db.mark_queue_entry_status("active", entries[1].entry_id, "playing")
        .unwrap();

    let first = db
        .reset_queue_cycle_for_repeat_all("active")
        .unwrap()
        .unwrap();
    assert_eq!(first.source_path, "D:/music/a.flac");
    let queue = db.list_queue_entries("active").unwrap();
    assert!(queue.iter().all(|entry| entry.status == "queued"));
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

    assert_eq!(next.source_path, "D:\\Music\\b.flac");

    let previous = db
        .peek_previous_queue_entry("active", Some(queue[2].entry_id))
        .unwrap()
        .unwrap();

    assert_eq!(previous.source_path, "D:\\Music\\b.flac");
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
    db.mark_queue_entry_status("active", queue[1].entry_id, "preloading")
        .unwrap();

    let next = db
        .peek_next_queue_entry("active", Some(queue[0].entry_id))
        .unwrap()
        .unwrap();

    assert_eq!(next.source_path, "D:/music/b.flac");
    assert_eq!(next.status, "preloading");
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

    db.mark_queue_entry_status("active", queue[0].entry_id, "playing")
        .unwrap();
    db.mark_queue_entry_status("active", queue[1].entry_id, "preloading")
        .unwrap();
    db.mark_queue_entry_playing("active", queue[2].entry_id)
        .unwrap();

    let queue = db.list_queue_entries("active").unwrap();
    assert_eq!(queue[0].status, "queued");
    assert_eq!(queue[1].status, "queued");
    assert_eq!(queue[2].status, "playing");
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

#[test]
fn queue_entry_status_updates_target_exact_duplicate_entry() {
    let db = AppDatabase::in_memory().unwrap();

    db.append_queue_entries(
        "active",
        &["D:/music/a.flac".to_string(), "D:/music/a.flac".to_string()],
    )
    .unwrap();
    let queue = db.list_queue_entries("active").unwrap();
    db.mark_queue_entry_status("active", queue[1].entry_id, "played")
        .unwrap();

    let updated = db.list_queue_entries("active").unwrap();
    assert_eq!(updated[0].status, "queued");
    assert_eq!(updated[1].status, "played");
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
    db.mark_queue_entry_status("active", queue[1].entry_id, "preloading")
        .unwrap();

    assert!(db
        .requeue_preloading_entry("active", queue[1].entry_id)
        .unwrap());
    assert!(!db
        .requeue_preloading_entry("active", queue[1].entry_id)
        .unwrap());
    assert_eq!(db.list_queue_entries("active").unwrap()[1].status, "queued");

    db.mark_queue_entry_status("active", queue[1].entry_id, "playing")
        .unwrap();
    assert!(!db
        .requeue_preloading_entry("active", queue[1].entry_id)
        .unwrap());
    assert_eq!(
        db.list_queue_entries("active").unwrap()[1].status,
        "playing"
    );
}

#[test]
fn library_track_key_lookup_preserves_order_and_keeps_summaries_light() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(None, "D:/music", "local", "Music", "completed")
        .unwrap();
    let media_a = db.record_media_stub("D:/music/a.flac").unwrap();
    let media_b = db.record_media_stub("D:/music/b.flac").unwrap();
    let media_c = db.record_media_stub("D:/music/nested/c.flac").unwrap();
    add_library_membership(&db, root_id, &media_a);
    add_library_membership(&db, root_id, &media_b);
    add_library_membership(&db, root_id, &media_c);

    let summaries = db.list_library_track_summaries().unwrap();
    let missing_media_id = "deadbeefcafebabe".to_string();

    let rows = db
        .source_paths_for_media_ids(&[
            media_b.clone(),
            missing_media_id,
            media_a.clone(),
            media_b.clone(),
        ])
        .unwrap();
    assert_eq!(
        rows,
        vec![
            (media_b.clone(), "D:/music/b.flac".to_string()),
            (media_a.clone(), "D:/music/a.flac".to_string()),
            (media_b.clone(), "D:/music/b.flac".to_string())
        ]
    );

    let folders = db.library_folder_summaries_for_tracks(&summaries);
    assert!(folders
        .iter()
        .any(|folder| folder.path == "D:/music" && folder.count == 2));
    let serialized = serde_json::to_value(&summaries[0]).unwrap();
    assert!(serialized.get("folder_path").is_none());
    assert!(serialized.get("media_id").is_some());
}

#[test]
fn library_track_view_filters_sorts_paginates_and_returns_media_ids() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(None, "D:/music", "local", "Music", "completed")
        .unwrap();
    let media_a = db
        .record_external_media_metadata(
            "D:/music/root/a.flac",
            Some("Gamma"),
            Some("Ada"),
            Some("First"),
            Some(210.0),
            None,
        )
        .unwrap();
    let media_b = db
        .record_external_media_metadata(
            "D:/music/root/b.flac",
            Some("Alpha"),
            Some("Ada"),
            Some("First"),
            Some(120.0),
            None,
        )
        .unwrap();
    let media_c = db
        .record_external_media_metadata(
            "D:/music/other/c.flac",
            Some("Beta"),
            Some("Bea"),
            Some("Second"),
            Some(180.0),
            None,
        )
        .unwrap();
    add_library_membership(&db, root_id, &media_a);
    add_library_membership(&db, root_id, &media_b);
    add_library_membership(&db, root_id, &media_c);

    let view = db
        .library_track_view(LibraryTrackViewQuery {
            queries: vec!["ada".to_string()],
            folder_path: Some("D:/music/root".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Asc,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 1 }),
            include_media_ids: true,
        })
        .unwrap();

    assert_eq!(view.library_total_count, 3);
    assert_eq!(view.total_count, 2);
    assert_eq!(view.rows.len(), 1);
    assert_eq!(view.rows[0].media_id, media_b);
    assert_eq!(
        view.media_ids.unwrap(),
        vec![media_b.clone(), media_a.clone()]
    );
    assert_eq!(view.folders.len(), 1);
    assert_eq!(view.folders[0].path, "D:/music/root");
    assert_eq!(view.folders[0].count, 2);

    let plain_page = db
        .library_track_view(LibraryTrackViewQuery {
            queries: vec!["  ".to_string()],
            folder_path: Some("  ".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 2 }),
            include_media_ids: false,
        })
        .unwrap();
    assert_eq!(plain_page.library_total_count, 3);
    assert_eq!(plain_page.library_total_size_bytes, 0);
    assert_eq!(plain_page.total_count, 3);
    assert_eq!(plain_page.total_size_bytes, 0);
    assert_eq!(plain_page.rows.len(), 2);
    assert_eq!(plain_page.rows[0].media_id, media_b);
    assert_eq!(plain_page.rows[1].media_id, media_c);
    assert_eq!(plain_page.folders.len(), 2);
    assert_eq!(plain_page.folders[0].count, 1);
    assert_eq!(plain_page.folders[1].count, 2);
    assert!(plain_page.media_ids.is_none());
}

#[test]
fn library_track_groups_split_artists_and_return_selected_rows() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(None, "D:/music", "local", "Music", "completed")
        .unwrap();
    let media_a = db
        .record_external_media_metadata(
            "D:/music/root/a.flac",
            Some("Gamma"),
            Some("Ada, Bea"),
            Some("First"),
            Some(210.0),
            None,
        )
        .unwrap();
    let media_b = db
        .record_external_media_metadata(
            "D:/music/root/b.flac",
            Some("Alpha"),
            Some("Ada"),
            None,
            Some(120.0),
            None,
        )
        .unwrap();
    let media_c = db
        .record_external_media_metadata(
            "D:/music/other/c.flac",
            Some("Beta"),
            None,
            Some("Second"),
            Some(180.0),
            None,
        )
        .unwrap();
    add_library_membership(&db, root_id, &media_a);
    add_library_membership(&db, root_id, &media_b);
    add_library_membership(&db, root_id, &media_c);

    let artists = db
        .library_track_groups(LibraryTrackGroupsQuery {
            kind: LibraryTrackGroupKind::Artists,
            queries: vec![],
            folder_path: Some("D:/music/root".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Asc,
            },
            selected_group_key: Some("Bea".to_string()),
        })
        .unwrap();

    assert_eq!(artists.total_count, 2);
    assert!(artists
        .groups
        .iter()
        .any(|group| group.key == "Ada" && group.count == 2));
    assert!(artists
        .groups
        .iter()
        .any(|group| group.key == "Bea" && group.count == 1));
    assert_eq!(artists.selected_group_key.as_deref(), Some("Bea"));
    assert_eq!(artists.rows.len(), 1);
    assert_eq!(artists.rows[0].media_id, media_a);

    let albums = db
        .library_track_groups(LibraryTrackGroupsQuery {
            kind: LibraryTrackGroupKind::Albums,
            queries: vec![],
            folder_path: Some("D:/music/root".to_string()),
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Title,
                order: LibraryTrackViewSortOrder::Asc,
            },
            selected_group_key: Some("__unknown_album".to_string()),
        })
        .unwrap();

    assert!(albums
        .groups
        .iter()
        .any(|group| group.key == "__unknown_album" && group.label.is_none()));
    assert_eq!(
        albums.selected_group_key.as_deref(),
        Some("__unknown_album")
    );
    assert_eq!(albums.rows.len(), 1);
    assert_eq!(albums.rows[0].title.as_deref(), Some("Alpha"));
}

#[test]
fn library_queries_are_empty_without_root_memberships() {
    let db = AppDatabase::in_memory().unwrap();
    let local_media = db.record_media_stub("D:/music/orphan.flac").unwrap();
    let remote_media = db
        .record_external_media_metadata(
            "https://stream.example.test/orphan.flac",
            Some("Remote orphan"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let local_track_key = {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT rowid FROM media_items WHERE media_id = ?1",
            params![local_media],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };

    assert_eq!(db.list_media_items().unwrap().len(), 2);
    assert_eq!(db.library_summary_stats().unwrap().total_count, 0);
    assert!(db.list_library_track_summaries().unwrap().is_empty());
    assert!(db.library_track_detail(local_track_key).unwrap().is_none());
    assert!(db
        .media_id_for_track_key(local_track_key)
        .unwrap()
        .is_none());
    assert!(db
        .source_paths_for_media_ids(&[local_media, remote_media])
        .unwrap()
        .is_empty());
}
#[test]
fn library_summary_stats_counts_visible_cue_tracks_once_per_physical_asset() {
    let db = AppDatabase::in_memory().unwrap();
    let root_with_cue = db
        .upsert_library_root(None, "D:/music", "local", "Music", "completed")
        .unwrap();
    let root_cue_only = db
        .upsert_library_root(None, "D:/archive", "local", "Archive", "completed")
        .unwrap();
    let root_physical_only = db
        .upsert_library_root(None, "D:/backup", "local", "Backup", "completed")
        .unwrap();
    let physical = db.record_media_stub("D:/music/album.flac").unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "UPDATE media_items SET size_bytes = 1000, duration_secs = 120, sample_rate = 44100 WHERE media_id = ?1",
            params![physical],
        )
        .unwrap();
    }
    let cue_id = "cue-summary";
    let cue_track_1 = format!("D:/music/album.flac#cue={cue_id}&track=1");
    let cue_track_2 = format!("D:/music/album.flac#cue={cue_id}&track=2");
    let media_1 = crate::app_database::media_id_for_path(&cue_track_1);
    let media_2 = crate::app_database::media_id_for_path(&cue_track_2);
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO cue_sheets (cue_id, source_path, encoding, created_at, updated_at) VALUES (?1, ?2, 'utf-8', 1, 1)",
            params![cue_id, "D:/music/album.cue"],
        )
        .unwrap();
        for (media_id, source_path, number) in [
            (&media_1, &cue_track_1, 1_i64),
            (&media_2, &cue_track_2, 2_i64),
        ] {
            conn.execute(
                "INSERT INTO media_items (media_id, source_path, source_kind, added_at, updated_at, size_bytes) VALUES (?1, ?2, 'local', 1, 1, NULL)",
                params![media_id, source_path],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cue_tracks (media_id, cue_id, track_number, source_path, physical_media_id, start_tick, file_index, title) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, ?6)",
                params![media_id, cue_id, number, source_path, physical, format!("Track {number}")],
            )
            .unwrap();
        }
    }
    let regular = db.record_media_stub("D:/music/bonus.wav").unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE media_items SET size_bytes = 500 WHERE media_id = ?1",
            params![regular],
        )
        .unwrap();

    add_library_membership(&db, root_with_cue, &physical);
    add_library_membership(&db, root_with_cue, &media_1);
    add_library_membership(&db, root_cue_only, &media_2);
    add_library_membership(&db, root_with_cue, &regular);
    let same_root_stats = db.library_summary_stats().unwrap();
    assert_eq!(same_root_stats.total_count, 3);
    assert_eq!(same_root_stats.total_size_bytes, 1500);

    add_library_membership(&db, root_physical_only, &physical);
    let cross_root_stats = db.library_summary_stats().unwrap();
    assert_eq!(cross_root_stats.total_count, 4);
    assert_eq!(cross_root_stats.total_size_bytes, 1500);

    let view = db
        .library_track_view(LibraryTrackViewQuery {
            queries: Vec::new(),
            folder_path: None,
            sort: LibraryTrackViewSort {
                field: LibraryTrackViewSortField::Default,
                order: LibraryTrackViewSortOrder::Default,
            },
            range: Some(LibraryTrackViewRange { start: 0, end: 10 }),
            include_media_ids: false,
        })
        .unwrap();
    assert_eq!(view.library_total_count, cross_root_stats.total_count);
    assert_eq!(
        view.library_total_size_bytes,
        cross_root_stats.total_size_bytes
    );
    assert_eq!(view.total_count, 4);
    assert_eq!(view.total_size_bytes, 1500);
    assert_eq!(view.rows.len(), 4);
    assert_eq!(cross_root_stats.total_size_bytes, 1500);
}

#[test]
fn explicit_memberships_include_webdav_media_but_not_ncm_metadata() {
    let db = AppDatabase::in_memory().unwrap();
    let local_root = db
        .upsert_library_root(None, "D:/music", "local", "Music", "completed")
        .unwrap();
    let webdav_root = db
        .upsert_library_root(Some("primary"), "/albums", "webdav", "WebDAV", "completed")
        .unwrap();
    let local_media = db.record_media_stub("D:/music/local.flac").unwrap();
    let webdav_media = db
        .record_external_media_metadata(
            "https://dav.example.test/music/albums/remote.flac",
            Some("WebDAV track"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let ncm_media = db
        .record_external_media_metadata(
            "https://music.example.test/song/42",
            Some("NCM track"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    db.record_online_track_source("https://music.example.test/song/42", TrackId::Ncm(42), None)
        .unwrap();
    add_library_membership(&db, local_root, &local_media);
    add_library_membership(&db, webdav_root, &webdav_media);

    let webdav_snapshot = db.load_library_scan_snapshot(webdav_root).unwrap();
    assert_eq!(
        webdav_snapshot
            .get("https://dav.example.test/music/albums/remote.flac")
            .map(|record| record.media_id.as_str()),
        Some(webdav_media.as_str())
    );

    let summaries = db.list_library_track_summaries().unwrap();
    let ids = summaries
        .iter()
        .map(|track| track.media_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(summaries.len(), 2);
    assert!(ids.contains(&local_media.as_str()));
    assert!(ids.contains(&webdav_media.as_str()));
    assert!(!ids.contains(&ncm_media.as_str()));
}

#[test]
fn deleting_library_root_fully_cleans_legacy_media_references() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(None, "D:/Music", "local", "Music", "completed")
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
fn deleting_overlapping_root_preserves_shared_media_and_cleans_orphans() {
    let db = AppDatabase::in_memory().unwrap();
    let parent_root = db
        .upsert_library_root(None, "D:/Music", "local", "Music", "completed")
        .unwrap();
    let child_root = db
        .upsert_library_root(None, "D:/Music/Album", "local", "Album", "completed")
        .unwrap();
    let shared_media = db.record_media_stub("D:/Music/Album/shared.flac").unwrap();
    let orphaned_media = db
        .record_media_stub("D:/Music/Album/orphaned.flac")
        .unwrap();
    add_library_membership(&db, parent_root, &shared_media);
    add_library_membership(&db, child_root, &shared_media);
    add_library_membership(&db, child_root, &orphaned_media);
    assert_eq!(db.list_library_track_summaries().unwrap().len(), 2);

    let child_delete = db.delete_library_root(child_root).unwrap().unwrap();
    assert_eq!(child_delete.cleanup.removed_media_count, 1);
    assert_eq!(
        db.source_path_for_media_id(&shared_media)
            .unwrap()
            .as_deref(),
        Some("D:/Music/Album/shared.flac")
    );
    assert!(db
        .source_path_for_media_id(&orphaned_media)
        .unwrap()
        .is_none());
    let remaining_parent_memberships = {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM library_root_memberships WHERE root_id = ?1 AND media_id = ?2",
            params![parent_root, shared_media],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(remaining_parent_memberships, 1);

    let parent_delete = db.delete_library_root(parent_root).unwrap().unwrap();
    assert_eq!(parent_delete.cleanup.removed_media_count, 1);
    assert!(db
        .source_path_for_media_id(&shared_media)
        .unwrap()
        .is_none());
}

#[test]
fn clearing_failed_scan_seen_set_preserves_committed_memberships() {
    let db = AppDatabase::in_memory().unwrap();
    let root_id = db
        .upsert_library_root(None, "D:/Music", "local", "Music", "completed")
        .unwrap();
    let old_media = db.record_media_stub("D:/Music/old.flac").unwrap();
    let new_media = db.record_media_stub("D:/Music/new.flac").unwrap();
    add_library_membership(&db, root_id, &old_media);

    db.begin_library_scan_seen_set(100).unwrap();
    db.mark_library_scan_seen_media_ids(100, std::slice::from_ref(&new_media))
        .unwrap();
    db.clear_library_scan_seen_set(100).unwrap();

    let summaries = db.list_library_track_summaries().unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].media_id, old_media);

    db.begin_library_scan_seen_set(101).unwrap();
    db.mark_library_scan_seen_media_ids(101, std::slice::from_ref(&new_media))
        .unwrap();
    let finalized = db.finalize_library_root_scan(root_id, 101, 10).unwrap();
    assert_eq!(finalized.track_count, 1);
    assert_eq!(finalized.cleanup.removed_media_count, 1);
    let summaries = db.list_library_track_summaries().unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].media_id, new_media);
}

#[test]
fn full_scan_finalize_cleans_large_stale_batch_but_preserves_shared_media() {
    let db = AppDatabase::in_memory().unwrap();
    let scanned_root = db
        .upsert_library_root(None, "D:/Music", "local", "Music", "scanning")
        .unwrap();
    let other_root = db
        .upsert_library_root(None, "D:/Music/Album", "local", "Album", "completed")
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
        .upsert_library_root(None, "D:/Music", "local", "Music", "scanning")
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
    assert_eq!(root.scan_status, "partial");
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
        .upsert_library_root(None, "D:/Music", "local", "Music", "scanning")
        .unwrap();
    let webdav_root = db
        .upsert_library_root(Some("primary"), "/albums", "webdav", "WebDAV", "scanning")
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

    let summaries = db.list_library_track_summaries().unwrap();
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
        .upsert_library_root(None, "D:/Music", "local", "Music", "scanning")
        .unwrap();
    let media_id = db.record_media_stub("D:/Music/track.flac").unwrap();
    add_library_membership(&db, root_id, &media_id);

    let error = db.delete_library_root(root_id).unwrap_err();

    assert_eq!(error, LIBRARY_ROOT_SCAN_IN_PROGRESS_ERROR);
    assert_eq!(db.list_library_roots().unwrap().len(), 1);
    assert_eq!(db.list_library_track_summaries().unwrap().len(), 1);
}

use super::*;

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
    assert!(
        db.online_track_source_for_path("https://example.test/new.mp3")
            .unwrap()
            .is_some()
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

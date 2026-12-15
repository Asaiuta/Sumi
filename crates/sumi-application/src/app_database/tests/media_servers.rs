use super::*;

fn input(server_id: &str, display_name: &str, is_default: bool) -> MediaServerUpsert {
    MediaServerUpsert {
        server_id: server_id.into(),
        protocol: MediaServerProtocol::Navidrome,
        origin: "https://music.example.test".into(),
        base_path: "/music".into(),
        display_name: display_name.into(),
        username: Some("alice".into()),
        secret: None,
        is_default,
    }
}

#[test]
fn media_server_crud_redacts_secret_and_preserves_revision_for_noop() {
    let database = AppDatabase::in_memory().unwrap();
    let mut config = input("main", "Main", true);
    config.secret = Some("token-value".into());

    #[cfg(not(windows))]
    assert!(matches!(
        database.upsert_media_server(&config),
        Err(MediaServerError::Database(DbError::Io { .. }))
    ));

    #[cfg(windows)]
    {
        let created = database.upsert_media_server(&config).unwrap();
        assert_eq!(created.revision, 1);
        assert!(!format!("{created:?}").contains("token-value"));
        let stored = database.load_media_server_config("main").unwrap().unwrap();
        assert_eq!(stored.secret.as_deref(), Some("token-value"));
        assert!(!format!("{stored:?}").contains("token-value"));
        let ciphertext: Vec<u8> = database
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT secret_ciphertext FROM media_servers WHERE server_id = 'main'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_ne!(ciphertext, b"token-value");

        let same = database.upsert_media_server(&config).unwrap();
        assert_eq!(same.revision, 1);
        assert_eq!(database.list_media_servers().unwrap().len(), 1);

        config.display_name = "Renamed".into();
        let updated = database.upsert_media_server(&config).unwrap();
        assert_eq!(updated.revision, 2);
        assert_eq!(
            database
                .get_media_server("main")
                .unwrap()
                .unwrap()
                .display_name,
            "Renamed"
        );

        assert!(database.delete_media_server("main").unwrap().is_some());
        assert!(database.get_media_server("main").unwrap().is_none());
    }
}

#[test]
fn media_server_defaults_are_exclusive_and_duplicate_origin_is_rejected() {
    let database = AppDatabase::in_memory().unwrap();
    let mut first = input("first", "First", true);
    first.origin = "https://first.example.test".into();
    let mut second = input("second", "Second", false);
    second.origin = "https://second.example.test".into();
    database.upsert_media_server(&first).unwrap();
    database.upsert_media_server(&second).unwrap();

    let selected = database
        .set_default_media_server("second")
        .unwrap()
        .unwrap();
    assert!(selected.is_default);
    let records = database.list_media_servers().unwrap();
    assert_eq!(records.iter().filter(|record| record.is_default).count(), 1);
    assert_eq!(
        records
            .iter()
            .find(|record| record.server_id == "first")
            .unwrap()
            .revision,
        1
    );

    let mut duplicate = input("duplicate", "Duplicate", false);
    duplicate.origin = first.origin;
    assert!(matches!(
        database.upsert_media_server(&duplicate),
        Err(MediaServerError::Conflict(_))
    ));
    assert!(database.get_media_server("duplicate").unwrap().is_none());
}

#[test]
fn media_server_input_rejects_unsafe_origins_and_paths() {
    let database = AppDatabase::in_memory().unwrap();
    let mut redaction_probe = input("redaction", "Redaction", false);
    redaction_probe.secret = Some("must-not-leak".into());
    let debug = format!("{redaction_probe:?}");
    assert!(debug.contains("<redacted>"));
    assert!(!debug.contains("must-not-leak"));
    for (origin, base_path) in [
        ("ftp://music.example.test", "/music"),
        ("https://user:pass@music.example.test", "/music"),
        ("https://music.example.test?token=secret", "/music"),
        ("https://music.example.test", "/music/../private"),
        ("https://music.example.test", "music"),
    ] {
        let mut value = input("invalid", "Invalid", false);
        value.origin = origin.into();
        value.base_path = base_path.into();
        assert!(matches!(
            database.upsert_media_server(&value),
            Err(MediaServerError::InvalidInput(_))
        ));
    }
}

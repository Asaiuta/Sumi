use super::{DbError, DbResult};
use rusqlite::Connection;

mod upgrade;

pub(super) const CURRENT_SCHEMA_VERSION: i64 = 10;
const CURRENT_SCHEMA_SQL: &str = include_str!("schema.sql");
pub(super) fn initialize(connection: &Connection) -> DbResult<()> {
    register_collation(connection)?;

    let version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map_err(|error| DbError::sqlite("read app database schema version", error))?;

    match version {
        CURRENT_SCHEMA_VERSION => return Ok(()),
        6..=9 => return upgrade::run(connection),
        0 => {}
        _ => {
            return Err(DbError::Invariant(
                "unsupported app database schema version",
            ));
        }
    }

    let has_existing_objects = connection
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM sqlite_master
                WHERE name NOT LIKE 'sqlite_%'
            )",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(|error| DbError::sqlite("inspect app database schema", error))?;
    if has_existing_objects {
        return Err(DbError::Invariant("unrecognized app database schema"));
    }

    connection
        .execute_batch(CURRENT_SCHEMA_SQL)
        .map_err(|error| DbError::sqlite("initialize app database schema", error))?;

    let initialized_version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map_err(|error| DbError::sqlite("verify app database schema", error))?;
    if initialized_version != CURRENT_SCHEMA_VERSION {
        return Err(DbError::Invariant(
            "app database initialized at an unexpected schema version",
        ));
    }

    Ok(())
}

pub(super) fn register_collation(connection: &Connection) -> DbResult<()> {
    connection
        .create_collation("MEDIA_PATH", |left, right| {
            super::media_id_for_path(left).cmp(&super::media_id_for_path(right))
        })
        .map_err(|error| DbError::sqlite("register media path collation", error))
}

#[cfg(test)]
mod tests {
    use super::{CURRENT_SCHEMA_VERSION, initialize};
    use crate::app_database::{AppDatabase, DbError, QueueEntrySource, QueueSourceAccess};
    use rusqlite::Connection;

    fn v6_database() -> AppDatabase {
        let database = AppDatabase::in_memory().unwrap();
        let connection = database.conn.lock().unwrap();
        connection
            .execute_batch(
                r#"
                DROP TABLE provider_accounts;
                DROP TABLE provider_account_state;
                DROP INDEX idx_media_servers_default_updated;
                DROP TABLE media_servers;
                DROP TABLE playback_queue_entries;
                CREATE TABLE playback_queue_entries (
                    entry_id INTEGER PRIMARY KEY AUTOINCREMENT,
                    queue_id TEXT NOT NULL,
                    position_index INTEGER NOT NULL,
                    shuffle_index INTEGER,
                    source_path TEXT NOT NULL,
                    source_key TEXT REFERENCES webdav_sources(source_key) ON DELETE SET NULL,
                    source_identity TEXT NOT NULL DEFAULT 'infer'
                        CHECK (source_identity IN ('infer', 'public', 'webdav')),
                    media_id TEXT,
                    track_id TEXT,
                    status TEXT NOT NULL DEFAULT 'queued',
                    added_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL,
                    online_user_id INTEGER,
                    online_title TEXT,
                    online_artist TEXT,
                    online_album TEXT,
                    online_duration REAL,
                    online_artwork TEXT,
                    online_provider_metadata TEXT
                );
                PRAGMA user_version = 6;
                "#,
            )
            .unwrap();
        drop(connection);
        database
    }

    #[test]
    fn initializes_the_current_schema_and_reuses_it() {
        let connection = Connection::open_in_memory().unwrap();

        initialize(&connection).unwrap();
        initialize(&connection).unwrap();

        let version = connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION);
        for (table, column) in [
            ("catalog_revision", "projection_revision"),
            ("library_roots", "source_key"),
            ("library_roots", "cue_encoding"),
            ("playback_queue_entries", "source_identity"),
            ("playback_queue_entries", "shuffle_index"),
            ("playback_queue_entries", "track_id"),
            ("playback_queue_entries", "online_provider_metadata"),
            ("playback_queue_state", "current_entry_id"),
            ("playback_queue_state", "shuffle_enabled"),
            ("online_track_sources", "track_id"),
            ("online_track_sources", "scrobble_secs"),
            ("local_playlists", "playlist_id"),
            ("local_playlist_items", "position_index"),
            ("media_items", "bitrate_bps"),
            ("media_items", "bits_per_sample"),
            ("media_items", "codec"),
            ("cover_art_cache", "file_path"),
            ("library_root_memberships", "media_id"),
            ("ncm_accounts", "cookie_ciphertext"),
            ("webdav_sources", "password_ciphertext"),
            ("media_servers", "secret_ciphertext"),
            ("media_servers", "revision"),
            ("provider_accounts", "secret_ciphertext"),
            ("provider_accounts", "edition"),
            ("provider_account_state", "revision"),
        ] {
            let exists: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
                    [table, column],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "missing column {table}.{column}");
        }
        for (kind, name, expected) in [
            ("table", "cue_sheets", true),
            ("table", "cue_sheet_memberships", true),
            ("table", "library_scan_probe_failures", true),
            ("table", "cue_tracks", true),
            ("trigger", "catalog_cue_tracks_delete", true),
            ("trigger", "catalog_cue_tracks_insert", true),
            ("trigger", "catalog_cue_tracks_update", true),
            ("trigger", "catalog_projection_media_timestamp", true),
            ("trigger", "catalog_projection_root_fields", true),
            ("index", "idx_media_items_library_order", true),
            ("index", "idx_playback_queue_entries_queue_shuffle", true),
            ("index", "idx_playback_queue_entries_queue_media", true),
            ("index", "idx_playback_queue_entries_queue_track", true),
            ("index", "idx_media_servers_default_updated", true),
            ("index", "idx_media_servers_single_default", true),
            ("index", "idx_playback_queue_entries_status_position", false),
        ] {
            let exists: bool = connection
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2)",
                    [kind, name],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(exists, expected, "unexpected schema {kind}: {name}");
        }
        let cleanup_index_count = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'index' AND name LIKE 'idx_cleanup_%'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert!(cleanup_index_count >= 16);
        let violations: i64 = connection
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }

    #[test]
    fn migrates_v6_queue_entries_without_losing_identity_or_sequence() {
        let database = v6_database();
        {
            let connection = database.conn.lock().unwrap();
            connection
                .execute_batch(
                    r##"INSERT INTO webdav_sources
                         (source_key, display_name, base_url, created_at, updated_at)
                     VALUES ('nas', 'NAS', 'https://nas.example/dav', 1, 1);
                     INSERT INTO media_items
                         (media_id, source_path, source_kind, added_at, updated_at)
                     VALUES ('infer-media', 'https://nas.example/dav/song.flac', 'local', 1, 1);
                     INSERT INTO library_roots
                         (source_key, source_path, source_kind, display_name, updated_at)
                     VALUES ('nas', 'https://nas.example/dav', 'webdav', 'NAS', 1);
                     INSERT INTO library_root_memberships (root_id, media_id, created_at, updated_at)
                     VALUES (1, 'infer-media', 1, 1);
                      INSERT INTO playback_queue_entries
                           (entry_id, queue_id, position_index, shuffle_index, source_path,
                            source_key, source_identity, media_id, track_id, status, added_at,
                            updated_at, online_title, online_provider_metadata)
                      VALUES
                           (41, 'active', 0, 100, 'https://nas.example/dav/song.flac',
                            NULL, 'infer', 'infer-media', 'ncm:41', 'playing', 1, 2,
                            'Queued before WebDAV was added', '{"provider":"ncm"}'),
                           (42, 'active', 1, 200, 'D:/Music/public.flac',
                            NULL, 'public', NULL, 'qq:001qvvgF38HVc4', 'queued', 3, 4, 'Public path',
                            '{"provider":"qq","numeric_song_id":"12345","media_mid":"001qvvgF38HVc4","display":{"artists":[{"id":null,"name":"Display Artist"}],"album":null,"alias":"Fixture Alias","cloud":true}}'),
                           (43, 'active', 2, 300, 'https://nas.example/dav/explicit.flac',
                            NULL, 'webdav', NULL, NULL, 'queued', 5, 6, 'Deleted WebDAV source', NULL),
                           (44, 'active', 3, 400, 'https://nas.example/dav/explicit.flac',
                            'nas', 'webdav', NULL, NULL, 'queued', 7, 8, 'Explicit WebDAV source', NULL),
                           (45, 'active', 4, 500, '',
                            NULL, 'public', NULL, 'ncm:45', 'queued', 9, 10, 'Pending NCM track', NULL);
                     INSERT INTO playback_queue_state
                         (queue_key, current_entry_id, shuffle_enabled, updated_at)
                     VALUES ('active', 43, 1, 11);
                      UPDATE sqlite_sequence SET seq = 900
                      WHERE name = 'playback_queue_entries';"##,
                )
                .unwrap();
            let legacy_source_key: Option<String> = connection
                .query_row(
                    "SELECT source_key FROM playback_queue_entries WHERE entry_id = 44",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(legacy_source_key.as_deref(), Some("nas"));
        }

        {
            let connection = database.conn.lock().unwrap();
            initialize(&connection).unwrap();
            initialize(&connection).unwrap();
            let migrated_source_key: Option<String> = connection
                .query_row(
                    "SELECT source_key FROM playback_queue_entries WHERE entry_id = 44",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(migrated_source_key.as_deref(), Some("nas"));
            assert_eq!(
                connection
                    .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                CURRENT_SCHEMA_VERSION
            );
            assert_eq!(
                connection
                    .query_row(
                        "SELECT current_entry_id FROM playback_queue_state WHERE queue_key = 'active'",
                        [],
                        |row| row.get::<_, Option<i64>>(0),
                    )
                    .unwrap(),
                Some(43)
            );
            assert_eq!(
                connection
                    .query_row(
                        "SELECT seq FROM sqlite_sequence WHERE name = 'playback_queue_entries'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )
                    .unwrap(),
                900
            );
            let indexes = connection
                .prepare(
                    "SELECT name FROM sqlite_master
                     WHERE type = 'index' AND tbl_name = 'playback_queue_entries'",
                )
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            for index in [
                "idx_playback_queue_entries_queue_media",
                "idx_playback_queue_entries_queue_position",
                "idx_playback_queue_entries_queue_shuffle",
                "idx_playback_queue_entries_queue_track",
                "idx_playback_queue_entries_source_key",
                "idx_queue_online_owner",
                "idx_cleanup_playback_queue_entries_media_id",
                "idx_cleanup_playback_queue_entries_source_path",
            ] {
                assert!(indexes.iter().any(|name| name == index), "missing {index}");
            }
            assert_eq!(
                connection
                    .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap(),
                0
            );
        }

        let entries = database.list_queue_entries("active").unwrap();
        let by_id = |id| entries.iter().find(|entry| entry.entry_id == id).unwrap();
        assert!(matches!(
            &by_id(41).source,
            QueueEntrySource::Path {
                access: QueueSourceAccess::Public,
                path,
                ..
            } if path == "https://nas.example/dav/song.flac"
        ));
        assert!(matches!(
            &by_id(42).source,
            QueueEntrySource::Path {
                access: QueueSourceAccess::Public,
                path,
                ..
            } if path == "D:/Music/public.flac"
        ));
        assert!(matches!(
            &by_id(43).source,
            QueueEntrySource::Path {
                access: QueueSourceAccess::MissingWebDav,
                ..
            }
        ));
        assert!(
            matches!(
                &by_id(44).source,
                QueueEntrySource::Path {
                    access: QueueSourceAccess::WebDav { source_key },
                    ..
                } if source_key == "nas"
            ),
            "unexpected migrated explicit WebDAV entry: {:?}",
            by_id(44).source
        );
        assert!(matches!(
            &by_id(45).source,
            QueueEntrySource::OnlinePending { online }
                if online.track_id == crate::TrackId::Ncm(45)
        ));
        assert_eq!(
            by_id(41).title.as_deref(),
            Some("Queued before WebDAV was added")
        );
        assert_eq!(by_id(41).shuffle_index, Some(100));
        assert_eq!(by_id(45).title.as_deref(), Some("Pending NCM track"));
        let migrated_metadata: String = database
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT online_provider_metadata FROM playback_queue_entries WHERE entry_id = 41",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let migrated_metadata: serde_json::Value =
            serde_json::from_str(&migrated_metadata).unwrap();
        assert_eq!(
            migrated_metadata["display"]["artists"],
            serde_json::json!([])
        );
        assert_eq!(migrated_metadata["display"]["cloud"], false);
        assert_eq!(migrated_metadata["provider"], "ncm");
        let existing_metadata: String = database
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT online_provider_metadata FROM playback_queue_entries WHERE entry_id = 42",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let existing_metadata: serde_json::Value =
            serde_json::from_str(&existing_metadata).unwrap();
        assert_eq!(existing_metadata["display"]["alias"], "Fixture Alias");
        assert_eq!(existing_metadata["display"]["cloud"], true);

        let connection = database.conn.lock().unwrap();
        connection
            .execute(
                "INSERT INTO playback_queue_entries
                    (queue_id, position_index, source_path, track_id, status, added_at, updated_at)
                 VALUES ('active', 5, NULL, 'ncm:46', 'queued', 11, 12)",
                [],
            )
            .unwrap();
        assert_eq!(connection.last_insert_rowid(), 901);
    }

    #[test]
    fn upgrades_v7_to_current_without_touching_other_tables() {
        let database = AppDatabase::in_memory().unwrap();
        let connection = database.conn.lock().unwrap();
        connection
            .execute_batch(
                "DROP TABLE provider_accounts;
                 DROP TABLE provider_account_state;
                 DROP INDEX idx_media_servers_default_updated;
                 DROP TABLE media_servers;
                 CREATE TABLE retained_v7 (value TEXT NOT NULL);
                 INSERT INTO retained_v7 VALUES ('keep');
                 PRAGMA user_version = 7;",
            )
            .unwrap();

        initialize(&connection).unwrap();

        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            CURRENT_SCHEMA_VERSION
        );
        assert!(connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'media_servers')",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap());
        assert_eq!(
            connection
                .query_row("SELECT value FROM retained_v7", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "keep"
        );
    }

    #[test]
    fn failed_v6_migration_rolls_back_an_unrepresentable_queue_source() {
        let database = v6_database();
        let connection = database.conn.lock().unwrap();
        connection
            .execute(
                "INSERT INTO webdav_sources
                    (source_key, display_name, base_url, created_at, updated_at)
                 VALUES ('nas', 'NAS', 'https://nas.example/dav', 1, 1)",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO playback_queue_entries
                    (entry_id, queue_id, position_index, source_path, source_key,
                     source_identity, status, added_at, updated_at)
                 VALUES (41, 'active', 0, 'https://nas.example/dav/song.flac', 'nas',
                         'infer', 'queued', 1, 1)",
                [],
            )
            .unwrap();

        assert!(matches!(
            initialize(&connection),
            Err(DbError::Invariant(
                "app database v6 queue entry cannot be represented by the current schema"
            ))
        ));
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            6
        );
        assert_eq!(
            connection
                .query_row(
                    "SELECT source_path, source_key, source_identity
                     FROM playback_queue_entries WHERE entry_id = 41",
                    [],
                    |row| Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?
                    )),
                )
                .unwrap(),
            (
                "https://nas.example/dav/song.flac".into(),
                "nas".into(),
                "infer".into()
            )
        );
        let temporary_table_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'table' AND name = 'previous_queue_entries')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!temporary_table_exists);
    }

    #[test]
    fn failed_v6_migration_rolls_back_malformed_queue_metadata() {
        let database = v6_database();
        let connection = database.conn.lock().unwrap();
        connection
            .execute(
                "INSERT INTO playback_queue_entries
                    (entry_id, queue_id, position_index, source_path, source_identity,
                     track_id, online_provider_metadata, status, added_at, updated_at)
                 VALUES (41, 'active', 0, 'https://music.example/song.mp3', 'infer',
                         'ncm:41', '{', 'queued', 1, 1)",
                [],
            )
            .unwrap();

        assert!(matches!(initialize(&connection), Err(DbError::Json { .. })));
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            6
        );
        let old_identity_is_still_supported: bool = connection
            .query_row(
                "SELECT sql LIKE '%infer%' FROM sqlite_master
                 WHERE type = 'table' AND name = 'playback_queue_entries'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(old_identity_is_still_supported);
        assert_eq!(
            connection
                .query_row(
                    "SELECT online_provider_metadata FROM playback_queue_entries WHERE entry_id = 41",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .unwrap(),
            "{"
        );
        let temporary_table_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
                 WHERE type = 'table' AND name = 'previous_queue_entries')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!temporary_table_exists);
    }

    #[test]
    fn late_failure_rolls_back_schema_queue_metadata_and_version() {
        let database = v6_database();
        let connection = database.conn.lock().unwrap();
        connection.execute_batch(
            r#"INSERT INTO playback_queue_entries
               (queue_id, position_index, source_path, track_id, online_provider_metadata, added_at, updated_at)
               VALUES ('active', 1, 'file.flac', 'ncm:41', '{"provider":"ncm"}', 1, 2);
               CREATE INDEX idx_queue_online_owner ON playback_queue_state(queue_key);"#
        ).unwrap();

        // Index recreation fails after the old queue has already been dropped.
        assert!(initialize(&connection).is_err());
        assert!(connection.is_autocommit());
        let state = connection.query_row(
            "SELECT user_version, source_identity, online_provider_metadata,
                    EXISTS(SELECT 1 FROM sqlite_schema WHERE name IN ('media_servers','previous_queue_entries'))
             FROM playback_queue_entries, pragma_user_version",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, bool>(3)?)),
        ).unwrap();
        assert_eq!(
            state,
            (6, "infer".into(), r#"{"provider":"ncm"}"#.into(), false)
        );
        connection
            .execute_batch("DROP INDEX idx_queue_online_owner")
            .unwrap();
        initialize(&connection).unwrap();
    }

    #[test]
    fn migrates_v8_queue_rows_and_sequence_to_current() {
        let database = AppDatabase::in_memory().unwrap();
        let connection = database.conn.lock().unwrap();
        connection
            .execute_batch(
                r#"
                DROP TABLE provider_accounts;
                DROP TABLE provider_account_state;
                DROP TABLE playback_queue_entries;
                CREATE TABLE playback_queue_entries (
                    entry_id INTEGER PRIMARY KEY AUTOINCREMENT,
                    queue_id TEXT NOT NULL,
                    position_index INTEGER NOT NULL,
                    shuffle_index INTEGER,
                    source_path TEXT CHECK (source_path IS NULL OR length(source_path) > 0),
                    source_key TEXT REFERENCES webdav_sources(source_key) ON DELETE SET NULL,
                    source_identity TEXT NOT NULL DEFAULT 'public'
                        CHECK (source_identity IN ('public', 'webdav')),
                    media_id TEXT,
                    track_id TEXT,
                    status TEXT NOT NULL DEFAULT 'queued',
                    added_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL,
                    online_user_id INTEGER,
                    online_title TEXT,
                    online_artist TEXT,
                    online_album TEXT,
                    online_duration REAL,
                    online_artwork TEXT,
                    online_provider_metadata TEXT,
                    CHECK (source_path IS NOT NULL OR (
                        track_id IS NOT NULL AND source_identity = 'public' AND source_key IS NULL
                    )),
                    CHECK (source_identity = 'webdav' OR source_key IS NULL)
                );
                INSERT INTO playback_queue_entries
                    (entry_id, queue_id, position_index, source_path, source_identity,
                     status, added_at, updated_at, online_title)
                VALUES (42, 'active', 1, 'https://music.example.test/song.flac',
                        'public', 'queued', 11, 12, 'Existing song');
                UPDATE sqlite_sequence SET seq = 900 WHERE name = 'playback_queue_entries';
                PRAGMA user_version = 8;
                INSERT INTO media_servers (server_id, protocol, origin, display_name, secret_ciphertext, revision, created_at, updated_at)
                VALUES ('nas', 'jellyfin', 'https://nas.example', 'NAS', X'1234', 17, 1, 1);
                "#,
            )
            .unwrap();

        initialize(&connection).unwrap();
        let server = connection.query_row(
            "SELECT revision, hex(secret_ciphertext) FROM media_servers WHERE server_id = 'nas'",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        ).unwrap();
        assert_eq!(server, (17, "1234".into()));
        let fresh = Connection::open_in_memory().unwrap();
        initialize(&fresh).unwrap();
        let objects = |db: &Connection| {
            db.prepare("SELECT sql FROM sqlite_schema WHERE tbl_name IN ('playback_queue_entries', 'media_servers') AND sql IS NOT NULL ORDER BY name")
                .unwrap().query_map([], |row| row.get::<_,String>(0))
                .unwrap().collect::<Result<Vec<_>, _>>().unwrap()
        };
        assert_eq!(objects(&connection), objects(&fresh));

        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            CURRENT_SCHEMA_VERSION
        );
        let migrated = connection
            .query_row(
                "SELECT entry_id, source_path, source_identity, online_title,
                        media_server_id, media_server_item_id, media_server_revision
                 FROM playback_queue_entries WHERE entry_id = 42",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            migrated,
            (
                42,
                "https://music.example.test/song.flac".into(),
                "public".into(),
                "Existing song".into(),
                None,
                None,
                None,
            )
        );
        assert_eq!(
            connection
                .query_row(
                    "SELECT seq FROM sqlite_sequence WHERE name = 'playback_queue_entries'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            900
        );
        assert_eq!(
            connection
                .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            0
        );
    }

    #[test]
    fn upgrades_v9_to_v10_without_touching_existing_tables() {
        let database = AppDatabase::in_memory().unwrap();
        let connection = database.conn.lock().unwrap();
        connection
            .execute_batch(
                "DROP TABLE provider_accounts;
                 DROP TABLE provider_account_state;
                 CREATE TABLE retained_v9 (value TEXT NOT NULL);
                 INSERT INTO retained_v9 VALUES ('keep');
                 PRAGMA user_version = 9;",
            )
            .unwrap();

        initialize(&connection).unwrap();

        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            CURRENT_SCHEMA_VERSION
        );
        for table in ["provider_accounts", "provider_account_state"] {
            assert!(
                connection
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                        [table],
                        |row| row.get::<_, bool>(0),
                    )
                    .unwrap(),
                "missing upgraded table {table}"
            );
        }
        assert_eq!(
            connection
                .query_row("SELECT value FROM retained_v9", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            "keep"
        );
    }

    #[test]
    fn failed_v9_upgrade_rolls_back_the_first_table_and_version() {
        let database = AppDatabase::in_memory().unwrap();
        let connection = database.conn.lock().unwrap();
        // A collision on the second CREATE must not leave a partial upgrade.
        connection
            .execute_batch("DROP TABLE provider_account_state; PRAGMA user_version = 9;")
            .unwrap();
        assert!(initialize(&connection).is_err());
        assert!(connection.is_autocommit());
        let state = connection
            .query_row(
                "SELECT user_version,
                        EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'provider_account_state'),
                        EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'provider_accounts')
                 FROM pragma_user_version",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(state, (9, false, true));
    }

    #[test]
    fn rejects_an_existing_unversioned_database() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE old_table (id INTEGER PRIMARY KEY);")
            .unwrap();

        let error = initialize(&connection).unwrap_err();

        assert!(matches!(
            error,
            DbError::Invariant("unrecognized app database schema")
        ));
    }

    #[test]
    fn rejects_other_versions_without_mutating_the_database() {
        for version in (1..6).chain([CURRENT_SCHEMA_VERSION + 1]) {
            let connection = Connection::open_in_memory().unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE retained (value TEXT NOT NULL);
                 INSERT INTO retained VALUES ('keep');",
                )
                .unwrap();
            connection
                .pragma_update(None, "user_version", version)
                .unwrap();
            let before: String = connection
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE name = 'retained'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();

            assert!(matches!(
                initialize(&connection),
                Err(DbError::Invariant(
                    "unsupported app database schema version"
                ))
            ));

            let after: String = connection
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE name = 'retained'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(after, before);
            assert_eq!(
                connection
                    .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                version
            );
            assert_eq!(
                connection
                    .query_row("SELECT value FROM retained", [], |row| row
                        .get::<_, String>(0))
                    .unwrap(),
                "keep"
            );
        }
    }
}

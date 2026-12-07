use super::{DbError, DbResult, credentials};
use rusqlite::Connection;

pub(super) const CURRENT_SCHEMA_VERSION: i64 = 6;
pub(super) const V5_SCHEMA_VERSION: i64 = 5;
pub(super) const V4_SCHEMA_VERSION: i64 = 4;
const V3_SCHEMA_VERSION: i64 = 3;
const CURRENT_SCHEMA_SQL: &str = include_str!("schema.sql");
const CATALOG_REVISION_TRIGGERS_V3_SQL: &str = r#"
DROP TRIGGER catalog_media_items_update;
CREATE TRIGGER catalog_media_items_update AFTER UPDATE ON media_items
WHEN OLD.media_id IS NOT NEW.media_id
 OR OLD.source_path IS NOT NEW.source_path
 OR OLD.source_kind IS NOT NEW.source_kind
 OR OLD.title IS NOT NEW.title
 OR OLD.artist IS NOT NEW.artist
 OR OLD.album IS NOT NEW.album
 OR OLD.track_number IS NOT NEW.track_number
 OR OLD.disc_number IS NOT NEW.disc_number
 OR OLD.genre IS NOT NEW.genre
 OR OLD.year IS NOT NEW.year
 OR OLD.duration_secs IS NOT NEW.duration_secs
 OR OLD.sample_rate IS NOT NEW.sample_rate
 OR OLD.channels IS NOT NEW.channels
 OR OLD.bitrate_bps IS NOT NEW.bitrate_bps
 OR OLD.bits_per_sample IS NOT NEW.bits_per_sample
 OR OLD.external_artwork_url IS NOT NEW.external_artwork_url
 OR OLD.size_bytes IS NOT NEW.size_bytes
 OR OLD.codec IS NOT NEW.codec
 OR OLD.added_at IS NOT NEW.added_at
 OR OLD.mtime IS NOT NEW.mtime
 OR OLD.file_created_at IS NOT NEW.file_created_at
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cue_tracks_delete AFTER DELETE ON cue_tracks
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cue_tracks_insert AFTER INSERT ON cue_tracks
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_cue_tracks_update AFTER UPDATE ON cue_tracks
WHEN OLD.media_id IS NOT NEW.media_id
 OR OLD.cue_id IS NOT NEW.cue_id
 OR OLD.track_number IS NOT NEW.track_number
 OR OLD.source_path IS NOT NEW.source_path
 OR OLD.physical_media_id IS NOT NEW.physical_media_id
 OR OLD.start_tick IS NOT NEW.start_tick
 OR OLD.end_tick IS NOT NEW.end_tick
 OR OLD.file_index IS NOT NEW.file_index
 OR OLD.title IS NOT NEW.title
 OR OLD.performer IS NOT NEW.performer
BEGIN
    UPDATE catalog_revision SET revision = revision + 1 WHERE id = 1;
END;
"#;

pub(super) fn initialize(connection: &Connection) -> DbResult<()> {
    register_collation(connection)?;

    let version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map_err(|error| DbError::sqlite("read app database schema version", error))?;

    match version {
        CURRENT_SCHEMA_VERSION => return credentials::finish_migration(connection),
        2 => {
            migrate_v2_to_v3(connection)?;
            migrate_v3_to_v4(connection)?;
        }
        V3_SCHEMA_VERSION => {
            migrate_v3_to_v4(connection)?;
        }
        V4_SCHEMA_VERSION | V5_SCHEMA_VERSION | 0 => {}
        _ => {
            return Err(DbError::Invariant(
                "unsupported app database schema version",
            ));
        }
    }
    if version != 0 {
        if version < V5_SCHEMA_VERSION {
            credentials::migrate_v4(connection)?;
        }
        credentials::finish_migration(connection)?;
        return migrate_v5_to_v6(connection);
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
const LIBRARY_ORDER_V6_SQL: &str = "CREATE INDEX idx_media_items_library_order
    ON media_items(lower(COALESCE(NULLIF(title, ''), source_path)), media_id);";

const CATALOG_PROJECTION_TRIGGERS_V6_SQL: &str = r#"CREATE TRIGGER catalog_projection_media_timestamp AFTER UPDATE OF updated_at ON media_items
WHEN OLD.updated_at IS NOT NEW.updated_at
BEGIN
    UPDATE catalog_revision SET projection_revision = projection_revision + 1 WHERE id = 1;
END;

CREATE TRIGGER catalog_projection_root_fields AFTER UPDATE OF updated_at, cue_encoding ON library_roots
WHEN OLD.updated_at IS NOT NEW.updated_at OR OLD.cue_encoding IS NOT NEW.cue_encoding
BEGIN
    UPDATE catalog_revision SET projection_revision = projection_revision + 1 WHERE id = 1;
END;"#;

fn migrate_v5_to_v6(connection: &Connection) -> DbResult<()> {
    let transaction = connection
        .unchecked_transaction()
        .map_err(|error| DbError::sqlite("begin app database v5-to-v6 migration", error))?;
    transaction
        .execute_batch("ALTER TABLE catalog_revision ADD COLUMN projection_revision INTEGER NOT NULL DEFAULT 0")
        .map_err(|error| DbError::sqlite("add private catalog projection revision", error))?;
    transaction
        .execute_batch(CATALOG_PROJECTION_TRIGGERS_V6_SQL)
        .map_err(|error| DbError::sqlite("install private catalog projection triggers", error))?;
    transaction
        .execute_batch(LIBRARY_ORDER_V6_SQL)
        .map_err(|error| DbError::sqlite("create library default order index", error))?;
    transaction
        .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
        .map_err(|error| DbError::sqlite("update app database schema version", error))?;
    transaction
        .commit()
        .map_err(|error| DbError::sqlite("commit app database v5-to-v6 migration", error))
}

fn migrate_v2_to_v3(connection: &Connection) -> DbResult<()> {
    let transaction = connection
        .unchecked_transaction()
        .map_err(|error| DbError::sqlite("begin app database v2-to-v3 migration", error))?;
    transaction
        .execute_batch(CATALOG_REVISION_TRIGGERS_V3_SQL)
        .map_err(|error| DbError::sqlite("install CUE catalog revision triggers", error))?;
    transaction
        .pragma_update(None, "user_version", V3_SCHEMA_VERSION)
        .map_err(|error| DbError::sqlite("update app database schema version", error))?;
    transaction
        .commit()
        .map_err(|error| DbError::sqlite("commit app database v2-to-v3 migration", error))
}

const LOCAL_SCAN_PROBE_FAILURES_V4_SQL: &str = r#"
CREATE TABLE library_scan_probe_failures (
    root_id INTEGER NOT NULL,
    source_path TEXT NOT NULL,
    mtime REAL NOT NULL,
    size_bytes INTEGER NOT NULL,
    attempts INTEGER NOT NULL CHECK (attempts > 0),
    retry_after_epoch_secs INTEGER NOT NULL,
    PRIMARY KEY (root_id, source_path),
    FOREIGN KEY (root_id) REFERENCES library_roots(root_id) ON DELETE CASCADE
);
"#;

fn migrate_v3_to_v4(connection: &Connection) -> DbResult<()> {
    let transaction = connection
        .unchecked_transaction()
        .map_err(|error| DbError::sqlite("begin app database v3-to-v4 migration", error))?;
    transaction
        .execute_batch(LOCAL_SCAN_PROBE_FAILURES_V4_SQL)
        .map_err(|error| DbError::sqlite("create local metadata failure table", error))?;
    transaction
        .pragma_update(None, "user_version", V4_SCHEMA_VERSION)
        .map_err(|error| DbError::sqlite("update app database schema version", error))?;
    transaction
        .commit()
        .map_err(|error| DbError::sqlite("commit app database v3-to-v4 migration", error))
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
    use crate::app_database::DbError;
    use rusqlite::Connection;

    fn initialize_legacy_v4(connection: &Connection) {
        super::register_collation(connection).unwrap();
        let schema = super::CURRENT_SCHEMA_SQL
            .replace(
                "cookie_ciphertext BLOB NOT NULL DEFAULT X'' CHECK (typeof(cookie_ciphertext) = 'blob')",
                "cookie TEXT NOT NULL",
            )
            .replace(
                "password_ciphertext BLOB CHECK (password_ciphertext IS NULL OR typeof(password_ciphertext) = 'blob')",
                "password TEXT",
            )
            .replace(super::LIBRARY_ORDER_V6_SQL, "")
            .replace(super::CATALOG_PROJECTION_TRIGGERS_V6_SQL, "")
            .replace(", projection_revision INTEGER NOT NULL DEFAULT 0", "")
            .replace("PRAGMA user_version = 6", "PRAGMA user_version = 4");
        connection.execute_batch(&schema).unwrap();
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
    fn migrates_v2_without_losing_cue_data_and_tracks_mapping_changes() {
        let connection = Connection::open_in_memory().unwrap();
        initialize_legacy_v4(&connection);
        connection
            .execute_batch(
                "DROP TRIGGER catalog_cue_tracks_delete;
                 DROP TRIGGER catalog_cue_tracks_insert;
                 DROP TRIGGER catalog_cue_tracks_update;
                 DROP TABLE library_scan_probe_failures;
                 INSERT INTO media_items (media_id, source_path, source_kind, added_at, updated_at)
                     VALUES ('physical-a', 'D:/music/a.flac', 'local', 1, 1),
                            ('physical-b', 'D:/music/b.flac', 'local', 1, 1),
                            ('cue-a', 'D:/music/a.flac::cue::migration:1', 'local', 1, 1),
                            ('cue-b', 'D:/music/b.flac::cue::migration:2', 'local', 1, 1);
                 INSERT INTO cue_sheets (cue_id, source_path, encoding, created_at, updated_at)
                     VALUES ('migration-cue', 'D:/music/sheet.cue', 'utf-8', 1, 1);
                 INSERT INTO cue_tracks
                     (media_id, cue_id, track_number, source_path, physical_media_id, start_tick, file_index)
                     VALUES ('cue-a', 'migration-cue', 1,
                             'D:/music/a.flac::cue::migration:1', 'physical-a', 0, 0);
                 UPDATE catalog_revision SET revision = 100 WHERE id = 1;
                 PRAGMA user_version = 2;",
            )
            .unwrap();

        initialize(&connection).unwrap();

        let version = connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION);
        let preserved: (String, String) = connection
            .query_row(
                "SELECT source_path, physical_media_id FROM cue_tracks WHERE media_id = 'cue-a'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            preserved,
            (
                "D:/music/a.flac::cue::migration:1".to_string(),
                "physical-a".to_string()
            )
        );

        let revision = |connection: &Connection| {
            connection
                .query_row(
                    "SELECT revision FROM catalog_revision WHERE id = 1",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
        };
        assert_eq!(revision(&connection), 100);
        connection
            .execute(
                "UPDATE cue_tracks SET physical_media_id = 'physical-b' WHERE media_id = 'cue-a'",
                [],
            )
            .unwrap();
        assert_eq!(revision(&connection), 101);
        connection
            .execute(
                "UPDATE cue_tracks SET source_path = 'D:/mapping/a.cue' WHERE media_id = 'cue-a'",
                [],
            )
            .unwrap();
        assert_eq!(revision(&connection), 102);
        connection
            .execute(
                "INSERT INTO cue_tracks
                     (media_id, cue_id, track_number, source_path, physical_media_id, start_tick, file_index)
                 VALUES ('cue-b', 'migration-cue', 2, 'D:/music/b.flac::cue::migration:2', 'physical-b', 75, 0)",
                [],
            )
            .unwrap();
        assert_eq!(revision(&connection), 103);
        connection
            .execute("DELETE FROM cue_tracks WHERE media_id = 'cue-b'", [])
            .unwrap();
        assert_eq!(revision(&connection), 104);

        connection
            .execute(
                "UPDATE media_items SET updated_at = 2 WHERE media_id = 'physical-a'",
                [],
            )
            .unwrap();
        assert_eq!(revision(&connection), 104);
        connection
            .execute(
                "UPDATE media_items SET mtime = 15 WHERE media_id = 'physical-a'",
                [],
            )
            .unwrap();
        assert_eq!(revision(&connection), 105);
        connection
            .execute(
                "UPDATE media_items SET file_created_at = 42 WHERE media_id = 'physical-a'",
                [],
            )
            .unwrap();
        assert_eq!(revision(&connection), 106);
    }

    #[test]
    fn migrates_v3_to_v4_without_changing_catalog_revision() {
        let connection = Connection::open_in_memory().unwrap();
        initialize_legacy_v4(&connection);
        connection
            .execute_batch(
                "DROP TABLE library_scan_probe_failures;
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        connection
            .execute("UPDATE catalog_revision SET revision = 77 WHERE id = 1", [])
            .unwrap();

        initialize(&connection).unwrap();

        let version = connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION);
        let failure_table_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'library_scan_probe_failures')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(failure_table_exists);
        let revision: i64 = connection
            .query_row(
                "SELECT revision FROM catalog_revision WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(revision, 77);
    }

    #[cfg(windows)]
    #[test]
    fn resumes_credential_migration_and_cleans_legacy_database_bytes() {
        use crate::app_database::AppDatabase;
        use rusqlite::params;
        use std::fs;

        const COOKIE: &str = "MUSIC_U=legacy-cookie-fixture-2d3cafd5";
        const PASSWORD: &str = "legacy-webdav-密码-4f8a322c";
        const DELETED: &str = "legacy-deleted-cookie-fixture-8d2a6f4d";
        let path = std::env::temp_dir().join(format!(
            "sumi-credential-migration-{}.db",
            rand::random::<u64>()
        ));
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        connection
            .pragma_update(None, "secure_delete", false)
            .unwrap();
        initialize_legacy_v4(&connection);
        connection
            .execute(
                "INSERT INTO ncm_accounts (user_id, cookie, added_at_ms, refreshed_at_ms)
             VALUES (42, ?1, 1, 1), (43, ?2, 1, 1)",
                params![COOKIE, DELETED],
            )
            .unwrap();
        connection
            .execute_batch(
                "DELETE FROM ncm_accounts WHERE user_id = 43;
             INSERT INTO ncm_account_state (state_key, active_user_id, updated_at_ms)
                   VALUES ('active', 42, 1);",
            )
            .unwrap();
        connection.execute(
            "INSERT INTO webdav_sources (source_key, display_name, base_url, username, password,
                                         is_default, created_at, updated_at)
                  VALUES ('primary', 'WebDAV', 'https://example.test', 'user', ?1, 1, 1, 1)",
            [PASSWORD],
        ).unwrap();
        connection
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        let has_bytes = |data: &[u8], value: &str| {
            data.windows(value.len())
                .any(|window| window == value.as_bytes())
        };
        let original = fs::read(&path).unwrap();
        for value in [COOKIE, PASSWORD, DELETED] {
            assert!(has_bytes(&original, value));
        }

        // Simulate interruption after the schema transaction and before cleanup.
        super::credentials::migrate_v4(&connection).unwrap();
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            5
        );
        drop(connection);
        let database = AppDatabase::open(&path).unwrap();
        assert_eq!(
            database.active_ncm_cookie().unwrap().as_deref(),
            Some(COOKIE)
        );
        let source = database.load_primary_webdav_source().unwrap().unwrap();
        assert_eq!(source.password.as_deref(), Some(PASSWORD));
        let raw = Connection::open(&path).unwrap();
        assert_eq!(
            raw.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            6
        );
        let index_exists: bool = raw.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'idx_media_items_library_order')", [], |row| row.get(0),
        ).unwrap();
        assert!(index_exists);
        let protected: (Vec<u8>, Vec<u8>) = raw
            .query_row(
                "SELECT cookie_ciphertext, password_ciphertext FROM ncm_accounts, webdav_sources",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(!protected.0.is_empty());
        assert!(!protected.1.is_empty());
        let legacy_artifacts: i64 = raw.query_row(
            "SELECT (SELECT count(*) FROM sqlite_master WHERE name = 'credential_cleanup_pending')
                  + (SELECT count(*) FROM pragma_table_info('ncm_accounts') WHERE name = 'cookie')
                  + (SELECT count(*) FROM pragma_table_info('webdav_sources') WHERE name = 'password')",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(legacy_artifacts, 0);
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        for artifact in [path.as_path(), std::path::Path::new(&wal)] {
            if artifact.exists() {
                let data = fs::read(artifact).unwrap();
                for value in [COOKIE, PASSWORD, DELETED] {
                    assert!(!has_bytes(&data, value));
                }
            }
        }
        drop(raw);
        drop(database);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn migrates_v5_library_order_index_without_changing_data_or_revision() {
        let connection = Connection::open_in_memory().unwrap();
        initialize(&connection).unwrap();
        connection.execute_batch(
            "DROP TRIGGER catalog_projection_media_timestamp;
             DROP TRIGGER catalog_projection_root_fields;
             ALTER TABLE catalog_revision DROP COLUMN projection_revision;
             DROP INDEX idx_media_items_library_order;
             INSERT INTO media_items(media_id, source_path, source_kind, title, added_at, updated_at)
                 VALUES ('kept', 'D:/Music/Ä.flac', 'local', '', 1, 1);
             UPDATE catalog_revision SET revision = 77 WHERE id = 1;
             PRAGMA user_version = 5;"
        ).unwrap();
        initialize(&connection).unwrap();
        initialize(&connection).unwrap();
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            6
        );
        let stored: (String, String, i64) = connection
            .query_row(
                "SELECT source_path, title, (SELECT revision FROM catalog_revision WHERE id = 1)
             FROM media_items WHERE media_id = 'kept'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(stored, ("D:/Music/Ä.flac".into(), "".into(), 77));
        let upgraded_index: String = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'idx_media_items_library_order'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let fresh = Connection::open_in_memory().unwrap();
        initialize(&fresh).unwrap();
        let fresh_index: String = fresh
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'idx_media_items_library_order'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(upgraded_index, fresh_index);
        let projection_schema = |conn: &Connection| {
            conn.prepare("SELECT name, sql FROM sqlite_master WHERE name IN ('catalog_revision', 'catalog_projection_media_timestamp', 'catalog_projection_root_fields') ORDER BY name")
                .unwrap().query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .unwrap().collect::<Result<Vec<_>, _>>().unwrap()
        };
        assert_eq!(projection_schema(&connection), projection_schema(&fresh));
        let private_revision: i64 = connection
            .query_row(
                "SELECT projection_revision FROM catalog_revision WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(private_revision, 0);
    }

    #[test]
    fn failed_v6_index_migration_keeps_v5_and_can_retry() {
        let connection = Connection::open_in_memory().unwrap();
        initialize(&connection).unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER catalog_projection_media_timestamp;
             DROP TRIGGER catalog_projection_root_fields;
             ALTER TABLE catalog_revision DROP COLUMN projection_revision;
             DROP INDEX idx_media_items_library_order;
             CREATE TABLE idx_media_items_library_order(blocker INTEGER);
             PRAGMA user_version = 5;",
            )
            .unwrap();
        assert!(initialize(&connection).is_err());
        let private_column_exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('catalog_revision') WHERE name = 'projection_revision')", [], |row| row.get(0),
        ).unwrap();
        assert!(
            !private_column_exists,
            "failed v6 migration must roll back its column and triggers"
        );
        let private_trigger_exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'catalog_projection_media_timestamp')", [], |row| row.get(0),
        ).unwrap();
        assert!(!private_trigger_exists);
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            5
        );
        connection
            .execute_batch("DROP TABLE idx_media_items_library_order")
            .unwrap();
        initialize(&connection).unwrap();
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            6
        );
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
    fn rejects_an_unknown_schema_version() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
            .unwrap();

        let error = initialize(&connection).unwrap_err();

        assert!(matches!(
            error,
            DbError::Invariant("unsupported app database schema version")
        ));
    }
}

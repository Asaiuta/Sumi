use super::{DbError, DbResult};
use rusqlite::Connection;

pub(super) const CURRENT_SCHEMA_VERSION: i64 = 7;
const CURRENT_SCHEMA_SQL: &str = include_str!("schema.sql");
pub(super) fn initialize(connection: &Connection) -> DbResult<()> {
    register_collation(connection)?;

    let version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map_err(|error| DbError::sqlite("read app database schema version", error))?;

    match version {
        CURRENT_SCHEMA_VERSION => return Ok(()),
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
    use crate::app_database::DbError;
    use rusqlite::Connection;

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
        for version in (1..CURRENT_SCHEMA_VERSION).chain([CURRENT_SCHEMA_VERSION + 1]) {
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

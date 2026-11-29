use rusqlite::Connection;

const CURRENT_SCHEMA_VERSION: i64 = 2;
const CURRENT_SCHEMA_SQL: &str = include_str!("schema.sql");

pub(super) fn initialize(connection: &Connection) -> Result<(), String> {
    connection
        .create_collation("MEDIA_PATH", |left, right| {
            super::media_id_for_path(left).cmp(&super::media_id_for_path(right))
        })
        .map_err(|error| format!("Failed to register media path collation: {error}"))?;

    let version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map_err(|error| format!("Failed to read app database schema version: {error}"))?;

    if version == CURRENT_SCHEMA_VERSION {
        return Ok(());
    }
    if version != 0 {
        return Err(format!(
            "Unsupported app database schema version {version}, expected {CURRENT_SCHEMA_VERSION}"
        ));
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
        .map_err(|error| format!("Failed to inspect app database schema: {error}"))?;
    if has_existing_objects {
        return Err(
            "App database has an unrecognized schema. This build initializes fresh databases only."
                .into(),
        );
    }

    connection
        .execute_batch(CURRENT_SCHEMA_SQL)
        .map_err(|error| format!("Failed to initialize app database schema: {error}"))?;

    let initialized_version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map_err(|error| format!("Failed to verify app database schema: {error}"))?;
    if initialized_version != CURRENT_SCHEMA_VERSION {
        return Err(format!(
            "App database schema initialized as version {initialized_version}, expected {CURRENT_SCHEMA_VERSION}"
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::initialize;
    use rusqlite::Connection;

    #[test]
    fn initializes_the_current_schema_and_reuses_it() {
        let connection = Connection::open_in_memory().unwrap();

        initialize(&connection).unwrap();
        initialize(&connection).unwrap();

        let version = connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(version, 2);
        for (table, column) in [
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
            ("table", "cue_tracks", true),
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

        assert!(error.contains("unrecognized schema"));
    }

    #[test]
    fn rejects_an_unknown_schema_version() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch("PRAGMA user_version = 3;")
            .unwrap();

        let error = initialize(&connection).unwrap_err();

        assert!(error.contains("Unsupported app database schema version 3"));
    }
}

use rusqlite::{OptionalExtension, params};

use super::{AppDatabase, DbError, DbResult};

impl AppDatabase {
    pub fn heartbeat_user(&self) -> DbResult<Option<u64>> {
        self.read_snapshot("reading online queue account")?
            .query_row(
                "SELECT heartbeat_user_id FROM playback_queue_state WHERE queue_key = 'active'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(|error| DbError::sqlite("read online queue account", error))
    }

    pub fn set_heartbeat_user(&self, user: Option<u64>) -> DbResult<()> {
        self.connection("updating online queue account")?
            .execute(
                "INSERT INTO playback_queue_state (queue_key, updated_at, heartbeat_user_id)
             VALUES ('active', unixepoch(), ?1) ON CONFLICT(queue_key)
             DO UPDATE SET heartbeat_user_id = excluded.heartbeat_user_id",
                params![user],
            )
            .map_err(|error| DbError::sqlite("update online queue account", error))?;
        Ok(())
    }

    /// One transaction retires foreign online rows and their durable mode/cursor.
    /// Local and guest rows have no account owner and remain in the queue.
    pub fn reconcile_online_queue_account(&self, user: Option<u64>) -> DbResult<usize> {
        let mut conn = self.connection("reconciling online queue account")?;
        let tx = conn
            .transaction()
            .map_err(|error| DbError::sqlite("begin online queue account reconciliation", error))?;
        let removed = tx.execute(
            "DELETE FROM playback_queue_entries WHERE online_user_id IS NOT NULL AND online_user_id IS NOT ?1",
            params![user],
        )
        .map_err(|error| DbError::sqlite("remove foreign online queue entries", error))?;
        tx.execute(
            "UPDATE playback_queue_state SET heartbeat_user_id = NULL WHERE heartbeat_user_id IS NOT ?1",
            params![user],
        )
        .map_err(|error| DbError::sqlite("reconcile online queue heartbeat", error))?;
        tx.execute(
            "UPDATE playback_queue_state SET current_entry_id = NULL, current_track_path = NULL
             WHERE current_entry_id IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM playback_queue_entries q WHERE q.entry_id = current_entry_id
             )",
            [],
        )
        .map_err(|error| DbError::sqlite("reconcile online queue cursor", error))?;
        tx.commit().map_err(|error| {
            DbError::sqlite("commit online queue account reconciliation", error)
        })?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::{
        OnlineQueueTrack, QueueEntryInput, QueuePlacement, QueueSourceSelection,
    };
    use crate::application::catalog::{
        CollectionId, CollectionKind, CollectionReference, Provider, TrackDisplay,
    };
    use crate::track_metadata::{KugouQuality, KugouQualityHash, ProviderTrackMetadata};

    fn online(id: u64, user: u64) -> QueueEntryInput {
        QueueEntryInput::online_pending(OnlineQueueTrack {
            track_id: crate::TrackId::Ncm(id),
            user_id: Some(user),
            provider_metadata: crate::track_metadata::ProviderTrackMetadata::Ncm,
            display: TrackDisplay {
                artists: vec![CollectionReference {
                    id: Some(
                        CollectionId::new(Provider::Ncm, CollectionKind::Artist, "70").unwrap(),
                    ),
                    name: "Artist".into(),
                }],
                album: Some(CollectionReference {
                    id: Some(
                        CollectionId::new(Provider::Ncm, CollectionKind::Album, "71").unwrap(),
                    ),
                    name: "Album".into(),
                }),
                alias: Some("Alternative title".into()),
                cloud: false,
            },
            title: format!("Song {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_secs: 123.,
            artwork_url: None,
        })
    }
    #[test]
    fn deferred_identities_preserve_metadata_deduplicate_next_and_bind_account() {
        let db = AppDatabase::in_memory().unwrap();
        db.replace_queue_entries_with_sources(
            "active",
            &[
                QueueEntryInput::path("local.wav", QueueSourceSelection::WebDavInfer),
                online(11, 7),
                online(12, 7),
            ],
        )
        .unwrap();
        let rows = db.list_queue_entries("active").unwrap();
        assert!(rows[1].source.is_pending());
        assert!(rows[1].media_id.is_none());
        assert_eq!(rows[1].track_id(), Some(crate::TrackId::Ncm(11)));
        assert_eq!(rows[1].title.as_deref(), Some("Song 11"));
        assert_eq!(rows[1].duration_secs, Some(123.));
        assert_eq!(
            rows[1].source.online().unwrap().display,
            online(11, 7).online_track().unwrap().display
        );
        db.insert_or_move_queue_entries_next_with_sources(
            "active",
            &[online(11, 7), online(12, 7), online(13, 7)],
            false,
        )
        .unwrap();
        assert_eq!(db.list_queue_entries("active").unwrap().len(), 4);
        db.insert_queue_entries_with_sources("active", &[online(14, 8)], QueuePlacement::End)
            .unwrap();
        assert_eq!(db.reconcile_online_queue_account(Some(8)).unwrap(), 3);
        let rows = db.list_queue_entries("active").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].source.path().unwrap(), "local.wav");
        assert_eq!(rows[1].online_user_id(), Some(8));
    }
    #[test]
    fn resolved_online_path_keeps_track_identity() {
        let track = online(21, 9).online_track().unwrap().clone();
        let resolved =
            QueueEntryInput::resolved_online("https://provider.example.test/stream", track);
        match resolved {
            QueueEntryInput::Path {
                path,
                selection: QueueSourceSelection::Public,
                online: Some(track),
            } => {
                assert_eq!(path, "https://provider.example.test/stream");
                assert_eq!(track.track_id, crate::TrackId::Ncm(21));
                assert_eq!(track.user_id, Some(9));
            }
            QueueEntryInput::Path { .. } | QueueEntryInput::OnlinePending(_) => {
                panic!("resolved online input must carry path and track identity")
            }
        }
    }

    #[test]
    fn queue_decode_rejects_corrupt_provider_metadata_and_identity() {
        for (track_id, metadata, expected_error) in [
            (Some("ncm:11"), Some("{"), "Invalid queue provider metadata"),
            (
                Some("ncm:11"),
                Some(
                    r#"{"provider":"qq","numeric_song_id":"77","media_mid":"media-77","display":{"artists":[],"album":null,"alias":null,"cloud":false}}"#,
                ),
                "Queue provider identity does not match",
            ),
            (
                Some("ncm:11"),
                Some(r#"{"provider":"ncm"}"#),
                "missing field `display`",
            ),
        ] {
            let db = AppDatabase::in_memory().unwrap();
            db.replace_queue_entries_with_sources("active", &[online(11, 7)])
                .unwrap();
            db.conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE playback_queue_entries SET track_id = ?1,
                     online_provider_metadata = ?2, online_user_id = NULL",
                    params![track_id, metadata],
                )
                .unwrap();

            let error = db.list_queue_entries("active").unwrap_err();
            match error {
                crate::app_database::DbError::Sqlite { source, .. } => match source.as_ref() {
                    rusqlite::Error::FromSqlConversionFailure(_, _, cause) => {
                        assert!(cause.to_string().contains(expected_error), "{cause}");
                    }
                    other => panic!("expected queue decoding failure, got {other}"),
                },
                other => panic!("expected database decoding failure, got {other}"),
            }
        }
    }

    #[test]
    fn pending_queue_rows_require_provider_identity_at_the_database_boundary() {
        let db = AppDatabase::in_memory().unwrap();
        db.replace_queue_entries_with_sources("active", &[online(11, 7)])
            .unwrap();

        let error = db
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE playback_queue_entries SET track_id = NULL", [])
            .unwrap_err();

        assert!(matches!(
            error,
            rusqlite::Error::SqliteFailure(ref code, _)
                if code.code == rusqlite::ErrorCode::ConstraintViolation
        ));
    }

    #[test]
    fn queue_source_resolution_preserves_provider_playback_metadata() {
        let cases = [
            (
                crate::TrackId::from_parts("qq", "003ABCD1234567").unwrap(),
                ProviderTrackMetadata::Qq {
                    numeric_song_id: Some("77".into()),
                    media_mid: Some("media-77".into()),
                },
            ),
            (
                crate::TrackId::Kugou([1; 16]),
                ProviderTrackMetadata::Kugou {
                    album_audio_id: Some("audio-1".into()),
                    album_id: Some("album-1".into()),
                    quality_hashes: vec![
                        KugouQualityHash {
                            quality: KugouQuality::K320,
                            hash: [2; 16],
                        },
                        KugouQualityHash {
                            quality: KugouQuality::Flac,
                            hash: [3; 16],
                        },
                    ],
                },
            ),
        ];
        for (track_id, metadata) in cases {
            let db = AppDatabase::in_memory().unwrap();
            let mut track = online(11, 7).online_track().unwrap().clone();
            track.track_id = track_id;
            track.user_id = None;
            track.provider_metadata = metadata.clone();
            db.replace_queue_entries_with_sources(
                "active",
                &[QueueEntryInput::online_pending(track)],
            )
            .unwrap();
            let pending = db.list_queue_entries("active").unwrap().remove(0);
            assert!(pending.source.is_pending());
            assert_eq!(pending.source.online().unwrap().metadata, metadata);

            let stream = "https://provider.example.test/resolved-stream";
            assert!(
                db.refresh_queue_entry_source("active", pending.entry_id, None, stream)
                    .unwrap()
            );
            let resolved = db
                .queue_entry_by_id("active", pending.entry_id)
                .unwrap()
                .unwrap();
            assert_eq!(resolved.source.path(), Some(stream));
            assert_eq!(resolved.source.online(), pending.source.online());
        }
    }

    #[test]
    fn heartbeat_replacement_is_unshuffled_and_foreign_owner_cannot_restore() {
        let db = AppDatabase::in_memory().unwrap();
        db.replace_queue_entries_with_sources("active", &[online(1, 7), online(2, 7)])
            .unwrap();
        db.shuffle_entries("active").unwrap();
        db.replace_online_queue("active", &[online(3, 7), online(4, 7)], Some(7))
            .unwrap();
        assert_eq!(db.heartbeat_user().unwrap(), Some(7));
        assert!(!db.get_queue_snapshot().unwrap().unwrap().shuffle_enabled);
        assert!(
            db.list_queue_entries("active")
                .unwrap()
                .iter()
                .all(|entry| entry.shuffle_index.is_none())
        );
        db.reconcile_online_queue_account(Some(7)).unwrap();
        assert_eq!(db.heartbeat_user().unwrap(), Some(7));
        db.set_heartbeat_user(None).unwrap();
        assert_eq!(db.list_queue_entries("active").unwrap().len(), 2);
        db.set_heartbeat_user(Some(7)).unwrap();
        db.reconcile_online_queue_account(Some(8)).unwrap();
        assert!(db.heartbeat_user().unwrap().is_none());
        assert!(db.list_queue_entries("active").unwrap().is_empty());
        db.replace_online_queue("active", &[online(1, 7)], Some(7))
            .unwrap();
        db.replace_queue_entries("active", &["local.wav".into()])
            .unwrap();
        assert!(db.heartbeat_user().unwrap().is_none());
    }
}

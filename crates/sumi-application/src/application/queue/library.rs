use super::{
    queue_order, resolve_inputs, AppError, PlaybackSnapshot, QueueService, QueueSource, Ticket,
};
use crate::app_database::{QueueEntryInput, QueueSourceSelection};
use crate::application::playback::load;

pub struct LibraryQueuePlayback {
    pub state: PlaybackSnapshot,
    pub queued_count: usize,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaylistLoadMode {
    ParseOnly,
    Append,
    Replace,
}

impl QueueService {
    pub fn play_media_now(&self, id: String) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| {
            let (_, path) = state
                .app_db
                .source_paths_for_media_ids(&[id])?
                .into_iter()
                .next()
                .ok_or_else(|| AppError::NotFound("Library track not found".into()))?;
            let entry = super::resolve_input(
                state,
                &QueueSource {
                    path,
                    source_key: None,
                },
            )?;
            Self::play_entry_now_on_control(state, entry)
        })
    }

    pub fn replace_from_media(
        &self,
        ids: Vec<String>,
        start: Option<String>,
    ) -> Result<Ticket<LibraryQueuePlayback>, AppError> {
        if ids.is_empty() {
            return Err(AppError::InvalidInput("media_ids cannot be empty".into()));
        }
        self.submit(move |state| {
            let ids = media_ids_with_start(&ids, start.as_deref());
            let rows = state
                .app_db
                .source_paths_for_media_ids(&ids)
                .map_err(AppError::Database)?;
            if rows.is_empty() {
                return Err(AppError::NotFound("Library tracks not found".into()));
            }
            let index = media_queue_start_index(&rows, start.as_deref())?;
            let sources = rows
                .into_iter()
                .map(|(_, path)| QueueSource {
                    path,
                    source_key: None,
                })
                .collect::<Vec<_>>();
            let entries = resolve_inputs(state, &sources)?;
            super::cancel_pending_entry_before_queue_mutation(state, None)?;
            state
                .app_db
                .replace_queue_entries_with_sources("active", &entries)
                .map_err(AppError::from)?;
            queue_order::queue_order_changed(state);
            let entry = state
                .app_db
                .queue_entry_at_position("active", index as i64)
                .map_err(AppError::from)?
                .ok_or_else(|| {
                    AppError::NotFound("Queue entry not found after replacing library queue".into())
                })?;
            let (snapshot, _) = load::load_queue_entry_for_playback(state, entry, true)?;
            Ok(LibraryQueuePlayback {
                state: snapshot,
                queued_count: entries.len(),
            })
        })
    }
    pub fn enqueue_media(&self, ids: Vec<String>) -> Result<Ticket<()>, AppError> {
        if ids.is_empty() {
            return Err(AppError::InvalidInput("media_ids cannot be empty".into()));
        }
        self.submit(move |state| {
            let rows = state
                .app_db
                .source_paths_for_media_ids(&ids)
                .map_err(AppError::Database)?;
            if rows.is_empty() {
                return Err(AppError::NotFound("Library tracks not found".into()));
            }
            let sources = rows
                .into_iter()
                .map(|(_, path)| QueueSource {
                    path,
                    source_key: None,
                })
                .collect::<Vec<_>>();
            let entries = resolve_inputs(state, &sources)?;
            queue_order::append_queue_entries_with_sources_to_persistent_queue(state, &entries)
                .map_err(AppError::from)
        })
    }

    pub fn insert_media_next(&self, ids: Vec<String>) -> Result<Ticket<()>, AppError> {
        let move_single = ids.len() == 1;
        self.insert_media_after_current(ids, move_single)
    }
    pub fn insert_media_batch_next(&self, ids: Vec<String>) -> Result<Ticket<()>, AppError> {
        self.insert_media_after_current(ids, false)
    }
    fn insert_media_after_current(
        &self,
        ids: Vec<String>,
        move_single_existing: bool,
    ) -> Result<Ticket<()>, AppError> {
        if ids.is_empty() {
            return Err(AppError::InvalidInput("media_ids cannot be empty".into()));
        }
        self.submit(move |state| {
            let rows = state
                .app_db
                .source_paths_for_media_ids(&ids)
                .map_err(AppError::Database)?;
            if rows.is_empty() {
                return Err(AppError::NotFound("Library tracks not found".into()));
            }
            let sources = rows
                .into_iter()
                .map(|(_, path)| QueueSource {
                    path,
                    source_key: None,
                })
                .collect::<Vec<_>>();
            let entries = resolve_inputs(state, &sources)?;
            let base_revision = state.changes.snapshot().queue;
            let result = state
                .app_db
                .insert_or_move_queue_entries_next_with_sources(
                    "active",
                    &entries,
                    move_single_existing,
                )
                .map_err(AppError::from)?;
            if !result.entry_ids.is_empty() {
                super::queue_order_changed_for_entries(
                    state,
                    base_revision,
                    &result.entry_ids,
                    result.projection_requires_reload,
                );
            }
            Ok(())
        })
    }
    pub fn load_playlist(
        &self,
        path: String,
        mode: PlaylistLoadMode,
    ) -> Result<Ticket<crate::playlist::PlaylistLoadResult>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        let prepare = state.clone();
        state.playback.jobs.spawn_prepared(
            &state.control,
            move || {
                Ok(match mode {
                    PlaylistLoadMode::ParseOnly => None,
                    _ => Some(
                        prepare
                            .playback
                            .intent
                            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
                            + 1,
                    ),
                })
            },
            move |prepared| async move {
                let intent = prepared?.result().await?;
                let parsed = owned
                    .db_jobs
                    .spawn_blocking(move |cancel| {
                        cancel.check()?;
                        crate::playlist::load_playlist(&path, crate::source_policy::validate_path)
                            .map_err(AppError::InvalidInput)
                    })?
                    .result()
                    .await?;
                if matches!(mode, PlaylistLoadMode::ParseOnly) {
                    return Ok(parsed);
                }
                let commit = owned.clone();
                owned
                    .control
                    .submit_wait(move || {
                        if commit.closing.is_cancelled() {
                            return Err(AppError::Closing);
                        }
                        if intent
                            != Some(
                                commit
                                    .playback
                                    .intent
                                    .load(std::sync::atomic::Ordering::Acquire),
                            )
                        {
                            return Err(AppError::Conflict(
                                "Playlist request was superseded".into(),
                            ));
                        }
                        let entries = public_playlist_queue_entries(&parsed.entries);
                        if matches!(mode, PlaylistLoadMode::Replace) {
                            super::cancel_pending_entry_before_queue_mutation(&commit, None)?;
                        }
                        match mode {
                            PlaylistLoadMode::Append => commit
                                .app_db
                                .append_queue_entries_with_sources("active", &entries),
                            PlaylistLoadMode::Replace => commit
                                .app_db
                                .replace_queue_entries_with_sources("active", &entries),
                            PlaylistLoadMode::ParseOnly => Ok(()),
                        }
                        .map_err(AppError::from)?;
                        queue_order::queue_order_changed(&commit);
                        Ok(parsed)
                    })
                    .await?
                    .result()
                    .await
            },
        )
    }
}

pub(crate) fn media_ids_with_start(ids: &[String], start: Option<&str>) -> Vec<String> {
    let Some(start) = start else {
        return ids.to_vec();
    };
    if ids.iter().any(|id| id == start) {
        return ids.to_vec();
    }
    std::iter::once(start.to_string())
        .chain(ids.iter().cloned())
        .collect()
}
pub(crate) fn media_queue_start_index(
    rows: &[(String, String)],
    start: Option<&str>,
) -> Result<usize, AppError> {
    let Some(start) = start else {
        return Ok(0);
    };
    let start = crate::app_database::media_id_for_path(start);
    rows.iter()
        .position(|(id, _)| crate::app_database::media_id_for_path(id) == start)
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "Library queue start media '{start}' is no longer in the resolved view"
            ))
        })
}
pub(crate) fn public_playlist_queue_entries(
    entries: &[crate::playlist::PlaylistEntry],
) -> Vec<QueueEntryInput> {
    entries
        .iter()
        .map(|entry| QueueEntryInput::path(entry.path.clone(), QueueSourceSelection::Public))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{media_queue_start_index, AppError};

    #[test]
    fn media_queue_start_index_defaults_to_first_track() {
        let rows = vec![
            ("media-a".to_string(), "D:/music/a.flac".to_string()),
            ("media-b".to_string(), "D:/music/b.flac".to_string()),
        ];

        let start_index = media_queue_start_index(&rows, None).unwrap();

        assert_eq!(start_index, 0);
    }

    #[test]
    fn media_queue_start_index_finds_requested_media_id() {
        let rows = vec![
            ("media-a".to_string(), "D:/music/a.flac".to_string()),
            ("media-b".to_string(), "D:/music/b.flac".to_string()),
        ];

        let start_index = media_queue_start_index(&rows, Some("media-b")).unwrap();

        assert_eq!(start_index, 1);
    }

    #[test]
    fn media_queue_start_index_matches_forward_slash_extended_windows_media_id() {
        let rows = vec![
            ("d:/music/a.flac".to_string(), "D:/music/a.flac".to_string()),
            (
                "d:/music/artist/track.flac".to_string(),
                "D:/Music/Artist/Track.flac".to_string(),
            ),
        ];

        let start_index =
            media_queue_start_index(&rows, Some("//?/D:/Music/Artist/Track.FLAC")).unwrap();

        assert_eq!(start_index, 1);
    }

    #[test]
    fn media_queue_start_index_rejects_missing_explicit_media() {
        let rows = vec![("media-a".to_string(), "D:/music/a.flac".to_string())];

        let error = media_queue_start_index(&rows, Some("media-b")).unwrap_err();

        match error {
            AppError::NotFound(message) => assert!(message.contains("media-b")),
            other => panic!("unexpected error: {:?}", other),
        }
    }
}

#[cfg(test)]
mod ordering_tests {
    use super::*;
    use crate::application::test_support::test_app_state_for_analysis;
    use crate::application::AppServices;
    use std::time::Duration;

    #[tokio::test]
    async fn late_playlist_cannot_restore_queue_after_clear() {
        let dir =
            std::env::temp_dir().join(format!("sumi-playlist-intent-{}", rand::random::<u64>()));
        let state = test_app_state_for_analysis(&dir, 30, 1);
        let file = dir.join("queue.m3u");
        std::fs::write(&file, "https://fixture.invalid/song.flac\n").unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let barrier = state
            .control
            .submit(move || {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let queue = AppServices::from_state(&state).queue();
        let load = queue
            .load_playlist(
                file.to_string_lossy().into_owned(),
                PlaylistLoadMode::Replace,
            )
            .unwrap();
        let clear = queue.clear().unwrap();
        release.send(()).unwrap();
        barrier.result().await.unwrap();
        clear.result().await.unwrap();
        assert!(matches!(load.result().await, Err(AppError::Conflict(_))));
        assert!(queue.entries().unwrap().result().await.unwrap().is_empty());
        state.playback.jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod source_identity_tests {
    use super::*;
    use crate::application::test_support::test_app_state_for_analysis;
    use crate::application::{state::AppState, AppServices};
    use crate::playlist;
    use crate::webdav::WebDavConfig;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn playlist_test_dir() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "audio-player-playlist-source-{}-{nonce}",
            std::process::id()
        ))
    }

    fn add_webdav_membership(data: &AppState, media_url: &str) {
        data.app_db
            .upsert_webdav_source(
                "nas",
                "NAS",
                &WebDavConfig {
                    base_url: "https://media.example.test/dav/music".to_string(),
                    username: Some("alice".to_string()),
                    password: Some("secret".to_string()),
                },
                true,
            )
            .unwrap();
        let root_id = data
            .app_db
            .upsert_library_root(
                Some("nas"),
                "/music",
                crate::app_database::LibraryRootSourceKind::WebDav,
                "NAS",
                crate::app_database::LibraryRootScanStatus::Completed,
            )
            .unwrap();
        let media_id = data.app_db.record_media_stub(media_url).unwrap();
        data.app_db.begin_library_scan_seen_set(1).unwrap();
        data.app_db
            .mark_library_scan_seen_media_ids(1, &[media_id])
            .unwrap();
        data.app_db
            .finalize_library_root_scan(root_id, 1, 1)
            .unwrap();
    }

    fn assert_public_queue_entry(data: &AppState, media_url: &str) {
        let entries = data.app_db.list_queue_entries("active").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].source.path().unwrap(), media_url);
        assert!(entries[0].source.source_key().is_none());
        assert!(matches!(
            entries[0].source,
            crate::app_database::QueueEntrySource::Path {
                access: crate::app_database::QueueSourceAccess::Public,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn playlist_append_and_replace_persist_public_source_identity() {
        let temp_dir = playlist_test_dir();
        std::fs::create_dir_all(&temp_dir).unwrap();
        let playlist_path = temp_dir.join("public.m3u");
        let media_url = "https://media.example.test/dav/music/song.flac";
        std::fs::write(&playlist_path, format!("{media_url}\n")).unwrap();

        let data = test_app_state_for_analysis(&temp_dir, 1, 1);
        add_webdav_membership(&data, media_url);

        let queue_entries = public_playlist_queue_entries(&[playlist::PlaylistEntry {
            path: media_url.to_string(),
            title: None,
            duration: None,
        }]);
        assert_eq!(queue_entries.len(), 1);
        assert!(matches!(
            &queue_entries[0],
            QueueEntryInput::Path {
                selection: QueueSourceSelection::Public,
                online: None,
                ..
            }
        ));

        let services = AppServices::from_state(&data);
        for mode in [PlaylistLoadMode::Append, PlaylistLoadMode::Replace] {
            let result = services
                .queue()
                .load_playlist(playlist_path.to_string_lossy().into_owned(), mode)
                .unwrap()
                .result()
                .await
                .unwrap();
            assert_eq!(result.entries.len(), 1);
            assert_public_queue_entry(&data, media_url);
        }
        drop(data);
        std::fs::remove_dir_all(temp_dir).unwrap();
    }
}

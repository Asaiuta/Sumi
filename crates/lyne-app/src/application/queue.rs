//! Persistent queue operations and bounded manual next-track preparation.
use super::{
    jobs::Ticket,
    playback::{queue_state, source_access, PlaybackSnapshot},
    state::AppState,
    AppError, AppServices,
};
use crate::app_database::{QueueEntryInput, QueueEntryRecord, QueueSnapshotRecord};
use std::sync::{atomic::Ordering, Arc};

#[derive(Clone, Debug, serde::Deserialize)]
pub struct QueueSource {
    pub path: String,
    pub source_key: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct AdjacentEntries {
    pub previous_entry_id: Option<i64>,
    pub next_entry_id: Option<i64>,
}

pub struct QueueStart {
    pub snapshot: PlaybackSnapshot,
    pub from_preload: bool,
}

#[derive(Clone)]
pub struct QueueService(AppServices);

impl QueueService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn entries(&self) -> Result<Ticket<Vec<QueueEntryRecord>>, AppError> {
        self.submit(|state| {
            state
                .app_db
                .list_queue_entries("active")
                .map_err(AppError::Failed)
        })
    }

    pub fn snapshot(&self) -> Result<Ticket<Option<QueueSnapshotRecord>>, AppError> {
        self.submit(|state| state.app_db.get_queue_snapshot().map_err(AppError::Failed))
    }

    pub fn replace(
        &self,
        sources: Vec<QueueSource>,
    ) -> Result<Ticket<Vec<QueueEntryRecord>>, AppError> {
        self.submit(move |state| {
            let entries = resolve_inputs(state, &sources)?;
            state
                .app_db
                .replace_queue_entries_with_sources("active", &entries)
                .map_err(AppError::Failed)?;
            queue_state::queue_order_changed(state);
            state
                .app_db
                .list_queue_entries("active")
                .map_err(AppError::Failed)
        })
    }

    pub fn enqueue(
        &self,
        sources: Vec<QueueSource>,
    ) -> Result<Ticket<Vec<QueueEntryRecord>>, AppError> {
        if sources.is_empty() {
            return Err(AppError::InvalidInput(
                "queue entries cannot be empty".into(),
            ));
        }
        self.submit(move |state| {
            let entries = resolve_inputs(state, &sources)?;
            let result =
                queue_state::append_queue_entries_with_sources_to_persistent_queue(state, &entries)
                    .map_err(AppError::Failed)?;
            state.playback.intent.fetch_add(1, Ordering::AcqRel);
            Ok(result)
        })
    }

    pub fn remove(&self, entry_id: i64) -> Result<Ticket<Vec<QueueEntryRecord>>, AppError> {
        self.submit(move |state| {
            state
                .app_db
                .remove_queue_entry("active", entry_id)
                .map_err(AppError::Failed)?;
            queue_state::queue_order_changed(state);
            state
                .app_db
                .list_queue_entries("active")
                .map_err(AppError::Failed)
        })
    }

    pub fn clear(&self) -> Result<Ticket<Vec<QueueEntryRecord>>, AppError> {
        self.submit(|state| {
            state
                .app_db
                .clear_queue("active")
                .map_err(AppError::Failed)?;
            queue_state::queue_order_changed(state);
            Ok(Vec::new())
        })
    }

    pub fn adjacent(&self) -> Result<Ticket<AdjacentEntries>, AppError> {
        self.submit(|state| {
            let mut result = AdjacentEntries {
                previous_entry_id: None,
                next_entry_id: None,
            };
            if let Some(cursor) = queue_state::current_queue_cursor_entry_id(state) {
                result.previous_entry_id = state
                    .app_db
                    .peek_previous_queue_entry("active", Some(cursor))
                    .map_err(AppError::Failed)?
                    .map(|entry| entry.entry_id);
                result.next_entry_id = state
                    .app_db
                    .peek_next_queue_entry("active", Some(cursor))
                    .map_err(AppError::Failed)?
                    .map(|entry| entry.entry_id);
            }
            Ok(result)
        })
    }

    pub fn play(
        &self,
        entry_id: Option<i64>,
        source_path: Option<String>,
    ) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(move |state| {
            let entries = if let Some(id) = entry_id {
                state
                    .app_db
                    .queue_entry_by_id("active", id)
                    .map_err(AppError::Failed)?
                    .into_iter()
                    .collect()
            } else {
                state
                    .app_db
                    .list_queue_entries("active")
                    .map_err(AppError::Failed)?
            };
            let entry = select_queue_entry_for_play(entries, entry_id, source_path.as_deref())
                .ok_or_else(|| AppError::NotFound("Queue entry not found".into()))?;
            queue_state::load_queue_entry_for_playback(state, entry, true)
                .map(|(snapshot, _)| snapshot)
                .map_err(|error| AppError::Failed(format!("Failed to play queue entry: {error}")))
        })
    }

    pub fn previous(&self) -> Result<Ticket<PlaybackSnapshot>, AppError> {
        self.submit(|state| {
            let cursor = queue_state::current_queue_cursor_entry_id(state)
                .ok_or_else(|| AppError::NotFound("Previous queue entry not found".into()))?;
            let entry = state
                .app_db
                .peek_previous_queue_entry("active", Some(cursor))
                .map_err(AppError::Failed)?
                .ok_or_else(|| AppError::NotFound("Previous queue entry not found".into()))?;
            queue_state::load_queue_entry_for_playback(state, entry, true)
                .map(|(snapshot, _)| snapshot)
                .map_err(|error| {
                    AppError::Failed(format!("Failed to play previous queue entry: {error}"))
                })
        })
    }

    pub fn next(&self) -> Result<Ticket<QueueStart>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        type NextPreparation = (QueueEntryRecord, u64, u64, Arc<crate::player::SharedState>);
        let (start, prepared) =
            tokio::sync::oneshot::channel::<Result<Ticket<NextPreparation>, AppError>>();
        let ticket = state.playback.jobs.spawn_drain(async move {
            let prepared = prepared.await
                .map_err(|_| AppError::Failed("Next-track admission terminated".into()))?;
            let (entry, intent, generation, shared) = prepared?.result().await?;
            // This wait must never hold the control lane. Pause/seek/new loads
            // remain admitted while the decoder prepares a pending buffer.
            tokio::select! {
                biased;
                _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
                _ = queue_state::wait_for_pending_promotion_ready(&shared, &entry.source_path, entry.entry_id) => {}
            }
            let commit = owned.clone();
            owned.control.submit_wait(move || {
                if commit.playback.intent.load(Ordering::Acquire) != intent
                    || shared.load_generation.load(Ordering::Acquire) != generation
                {
                    return Err(AppError::Conflict("Playback changed while preparing next track".into()));
                }
                let current = commit.app_db.queue_entry_by_id("active", entry.entry_id).map_err(AppError::Failed)?
                    .ok_or_else(|| AppError::NotFound("Next queue entry not found".into()))?;
                match queue_state::promote_ready_queue_entry_for_playback(&commit, current.clone()) {
                    Ok(Some((snapshot, _))) => return Ok(QueueStart { snapshot, from_preload: true }),
                    Ok(None) => {},
                    Err(error) => log::warn!("Failed to promote pending queue entry, falling back to load: {error}"),
                }
                queue_state::load_queue_entry_for_playback(&commit, current, true)
                    .map(|(snapshot, _)| QueueStart { snapshot, from_preload: false })
                    .map_err(|error| AppError::Failed(format!("Failed to play next queue entry: {error}")))
            }).await?.result().await
        })?;
        // Enqueue preparation before returning, preserving caller order relative
        // to subsequent pause/seek/settings commands, without awaiting capacity.
        let prepare = state.clone();
        let preparation = state.control.submit(move || {
            let cursor = queue_state::current_queue_cursor_entry_id(&prepare)
                .ok_or_else(|| AppError::NotFound("Next queue entry not found".into()))?;
            let entry = prepare
                .app_db
                .peek_next_queue_entry("active", Some(cursor))
                .map_err(AppError::Failed)?
                .ok_or_else(|| AppError::NotFound("Next queue entry not found".into()))?;
            let intent = prepare.playback.intent.fetch_add(1, Ordering::AcqRel) + 1;
            let shared = prepare.player.lock().shared_state();
            Ok((
                entry,
                intent,
                shared.load_generation.load(Ordering::Acquire),
                shared,
            ))
        });
        let _ = start.send(preparation);
        Ok(ticket)
    }

    pub fn cancel_preload(&self) -> Result<Ticket<()>, AppError> {
        self.submit(|state| {
            state.playback.intent.fetch_add(1, Ordering::AcqRel);
            state.player.lock().cancel_preload();
            Ok(())
        })
    }

    pub fn preload(
        &self,
        source: QueueSource,
        entry_id: Option<i64>,
    ) -> Result<Ticket<()>, AppError> {
        self.submit(move |state| {
            let candidate = if let Some(entry_id) = entry_id {
                state.app_db.queue_entry_by_id("active", entry_id).map_err(AppError::Failed)?
            } else {
                state.app_db.peek_next_queue_entry("active", queue_state::current_queue_cursor_entry_id(state)).map_err(AppError::Failed)?
            };
            let candidate = candidate.filter(|entry| queue_state::same_media_identity(&entry.source_path, &source.path)
                && source.source_key.as_deref().is_none_or(|key| entry.source_key.as_deref() == Some(key)));
            let resolved = match candidate.as_ref() {
                Some(entry) => source_access::resolve_queue_media_source(&state.app_db, entry),
                None => source_access::resolve_media_source(&state.app_db, &source.path, source.source_key.as_deref()),
            }.map_err(AppError::InvalidInput)?;
            let pending_id = candidate.as_ref().map(|entry| entry.entry_id);
            if let Some(id) = pending_id { state.app_db.mark_queue_entry_status("active", id, "preloading").map_err(AppError::Failed)?; }
            let (result, shared, path, position) = {
                let player = state.player.lock();
                let result = player.queue_next_with_source_access(&resolved.path, &resolved.access, pending_id);
                let shared = player.shared_state();
                let path = shared.file_path.read().clone();
                let position = shared.current_time_secs();
                (result, shared, path, position)
            };
            if let Err(error) = result {
                if let Some(id) = pending_id { let _ = state.app_db.mark_queue_entry_status("active", id, "queued"); }
                return Err(AppError::Failed(error));
            }
            let session = *state.playback.active_session_id.lock();
            if let Some(session) = session {
                let payload = serde_json::json!({"queued_path": resolved.path, "source_key": resolved.source_key, "entry_id": pending_id});
                let _ = queue_state::append_playback_history_and_emit(state, &shared, Some(session), path.as_deref().unwrap_or(&resolved.path), "queue_next", Some(position), Some(&payload));
            }
            queue_state::sync_queue_snapshot_from_shared(state, &shared);
            queue_state::emit_queue_updated_from_shared(&shared);
            Ok(())
        })
    }

    fn submit<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || operation(&owned))
    }
}

fn resolve_inputs(
    state: &AppState,
    sources: &[QueueSource],
) -> Result<Vec<QueueEntryInput>, AppError> {
    sources
        .iter()
        .map(|source| {
            let resolved = source_access::resolve_media_source(
                &state.app_db,
                &source.path,
                source.source_key.as_deref(),
            )
            .map_err(AppError::InvalidInput)?;
            Ok(match resolved.source_key {
                Some(key) => QueueEntryInput::with_source_key(resolved.path, key),
                None => QueueEntryInput::public(resolved.path),
            })
        })
        .collect()
}

fn select_queue_entry_for_play(
    entries: Vec<QueueEntryRecord>,
    entry_id: Option<i64>,
    source_path: Option<&str>,
) -> Option<QueueEntryRecord> {
    if let Some(entry_id) = entry_id {
        entries.into_iter().find(|entry| {
            entry.entry_id == entry_id
                && source_path
                    .is_none_or(|path| queue_state::same_media_identity(&entry.source_path, path))
        })
    } else if let Some(path) = source_path {
        entries
            .into_iter()
            .find(|entry| queue_state::same_media_identity(&entry.source_path, path))
    } else {
        entries
            .into_iter()
            .find(|entry| entry.status == "queued" || entry.status == "preloading")
    }
}

#[cfg(test)]
mod tests {
    use super::select_queue_entry_for_play;
    use crate::app_database::QueueEntryRecord;

    #[tokio::test]
    async fn next_wait_does_not_block_pause_or_commit_after_new_playback_intent() {
        use crate::{
            application::{AppError, AppServices},
            player::PlayerState,
        };
        use std::sync::atomic::Ordering;
        let directory =
            std::env::temp_dir().join(format!("lyne-queue-next-{}", rand::random::<u64>()));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        state
            .app_db
            .replace_queue_entries("active", &["first.wav".into(), "second.wav".into()])
            .unwrap();
        let entries = state.app_db.list_queue_entries("active").unwrap();
        let shared = state.player.lock().shared_state();
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        *shared.current_track_path.write() = Some("first.wav".into());
        shared.state.store(PlayerState::Playing);
        shared
            .begin_preload("second.wav".into(), Some(entries[1].entry_id))
            .unwrap();
        let services = AppServices::from_state(&state);
        let next = services.queue().next().unwrap();
        let paused = services.playback().pause().unwrap();
        let paused = tokio::time::timeout(std::time::Duration::from_secs(1), paused.result())
            .await
            .unwrap()
            .unwrap();
        assert!(paused.is_paused);
        assert!(matches!(next.result().await, Err(AppError::Conflict(_))));
        assert_eq!(
            shared.current_track_path.read().as_deref(),
            Some("first.wav")
        );
        assert_eq!(shared.load_generation.load(Ordering::Acquire), 0);
        state.playback.jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    struct StagedNext {
        directory: std::path::PathBuf,
        state: std::sync::Arc<crate::application::state::AppState>,
        shared: std::sync::Arc<crate::player::SharedState>,
        entries: Vec<QueueEntryRecord>,
    }

    /// `paths[0]` is playing its last frames and `paths[1]` is preloaded and
    /// ready behind it.
    fn stage_next_entry(paths: &[&str]) -> StagedNext {
        let directory =
            std::env::temp_dir().join(format!("lyne-queue-staged-{}", rand::random::<u64>()));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
        state
            .app_db
            .replace_queue_entries("active", &paths)
            .unwrap();
        let entries = state.app_db.list_queue_entries("active").unwrap();
        let shared = state.player.lock().shared_state();
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        *shared.current_track_path.write() = Some(entries[0].source_path.clone());
        crate::application::test_support::stage_ready_gapless_preload(
            &shared,
            &entries[1].source_path,
            entries[1].entry_id,
        );
        StagedNext {
            directory,
            state,
            shared,
            entries,
        }
    }

    impl StagedNext {
        /// The ready preload's entry and the entry the queue would play next.
        fn staged_and_next(&self) -> (Option<i64>, Option<i64>) {
            let staged = self
                .shared
                .pending_ready
                .load(std::sync::atomic::Ordering::Acquire)
                .then(|| self.shared.pending_queue_entry_id())
                .flatten();
            let next = self
                .state
                .app_db
                .peek_next_queue_entry("active", self.shared.current_queue_entry_id())
                .unwrap()
                .map(|entry| entry.entry_id);
            (staged, next)
        }

        fn close(self) {
            let Self {
                directory,
                state,
                shared,
                ..
            } = self;
            drop(shared);
            drop(state);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[tokio::test]
    async fn removed_next_entry_is_not_swapped_in_at_the_track_boundary() {
        use crate::application::test_support::{render_across_track_end, STAGED_NEXT_SAMPLE};
        let staged = stage_next_entry(&["first.wav", "second.wav", "third.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);

        let remaining = services
            .queue()
            .remove(staged.entries[1].entry_id)
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(remaining.len(), 2);

        let output = render_across_track_end(&staged.shared);
        assert!(
            output[4..]
                .iter()
                .all(|sample| (*sample - STAGED_NEXT_SAMPLE).abs() > 0.001),
            "the removed queue entry was swapped in at the track boundary: {output:?}"
        );
        staged.close();
    }

    #[tokio::test]
    async fn edits_that_keep_the_successor_keep_its_staged_preload() {
        let staged = stage_next_entry(&["first.wav", "second.wav", "third.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);
        let intent = &staged.state.playback.intent;
        let before = intent.load(std::sync::atomic::Ordering::Acquire);

        services
            .queue()
            .remove(staged.entries[2].entry_id)
            .unwrap()
            .result()
            .await
            .unwrap();

        let (preload, next) = staged.staged_and_next();
        assert_eq!(preload, Some(staged.entries[1].entry_id));
        assert_eq!(preload, next);
        assert!(intent.load(std::sync::atomic::Ordering::Acquire) > before);
        staged.close();
    }

    #[tokio::test]
    async fn invalidated_preload_is_requeued_and_requested_again_near_the_track_end() {
        use std::sync::atomic::Ordering;
        let staged = stage_next_entry(&["first.wav", "second.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);
        let entry_id = staged.entries[1].entry_id;
        staged
            .state
            .app_db
            .mark_queue_entry_status("active", entry_id, "preloading")
            .unwrap();

        services
            .playback()
            .shuffle(crate::player::ShuffleMode::On)
            .unwrap()
            .result()
            .await
            .unwrap();

        let row = staged.state.app_db.queue_entry_by_id("active", entry_id);
        assert_eq!(row.unwrap().unwrap().status, "queued");
        assert!(!staged.shared.needs_preload.load(Ordering::Acquire));
        // The current track is inside its last five seconds: the next callback
        // asks for the new successor.
        crate::application::test_support::render_across_track_end(&staged.shared);
        assert!(staged.shared.needs_preload.load(Ordering::Acquire));
        staged.close();
    }

    #[tokio::test]
    async fn clearing_the_queue_drops_the_staged_preload() {
        let staged = stage_next_entry(&["first.wav", "second.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);

        services.queue().clear().unwrap().result().await.unwrap();

        let (preload, next) = staged.staged_and_next();
        assert!(
            preload.is_none() || preload == next,
            "staged preload {preload:?} is not the queue's next entry {next:?}"
        );
        staged.close();
    }

    #[tokio::test]
    async fn shuffling_drops_a_staged_preload_that_is_no_longer_next() {
        // Two entries make the shuffled order deterministic: it must differ
        // from the original, so the staged entry moves ahead of the cursor.
        let staged = stage_next_entry(&["first.wav", "second.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);

        services
            .playback()
            .shuffle(crate::player::ShuffleMode::On)
            .unwrap()
            .result()
            .await
            .unwrap();

        let (preload, next) = staged.staged_and_next();
        assert!(
            preload.is_none() || preload == next,
            "staged preload {preload:?} is not the queue's next entry {next:?}"
        );
        staged.close();
    }

    #[tokio::test]
    async fn appended_entries_leave_a_staged_next_entry_valid() {
        let staged = stage_next_entry(&["first.wav", "second.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);
        let appended = staged.directory.join("appended.wav");
        std::fs::write(&appended, b"").unwrap();

        let entries = services
            .queue()
            .enqueue(vec![super::QueueSource {
                path: appended.to_string_lossy().into_owned(),
                source_key: None,
            }])
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(entries.len(), 3);

        // Appending cannot change which entry follows the cursor, so the
        // preload stays staged and still names the queue's next entry.
        let (preload, next) = staged.staged_and_next();
        assert_eq!(preload, Some(staged.entries[1].entry_id));
        assert_eq!(preload, next);
        staged.close();
    }

    fn entry(entry_id: i64, source_path: &str) -> QueueEntryRecord {
        QueueEntryRecord {
            queue_id: "active".to_string(),
            entry_id,
            position_index: entry_id,
            shuffle_index: None,
            source_path: source_path.to_string(),
            source_key: None,
            source_identity: "public".to_string(),
            media_id: None,
            status: "queued".to_string(),
            added_at_epoch_secs: 0,
            updated_at_epoch_secs: 0,
            title: None,
            artist: None,
            album: None,
            duration_secs: None,
            has_cover_art: false,
            external_artwork_url: None,
        }
    }

    #[test]
    fn entry_id_does_not_fall_back_to_a_duplicate_path() {
        let entries = vec![
            entry(1, "https://shared.example.test/song.flac"),
            entry(2, "https://shared.example.test/song.flac"),
        ];

        assert_eq!(
            select_queue_entry_for_play(
                entries.clone(),
                Some(2),
                Some("https://shared.example.test/song.flac"),
            )
            .unwrap()
            .entry_id,
            2
        );
        assert!(select_queue_entry_for_play(
            entries,
            Some(2),
            Some("https://other.example.test/song.flac"),
        )
        .is_none());
    }
}

pub mod library;

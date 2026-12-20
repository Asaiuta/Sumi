//! Queue service types and operations shared across queue workflows.
use super::{
    AppError, AppServices,
    jobs::Ticket,
    playback::{PlaybackSnapshot, queue_order, source_access},
    state::AppState,
};
#[cfg(test)]
use crate::app_database::QueueEntryRecord;
use crate::app_database::{QueueEntryError, QueueEntryInput, QueueSourceSelection};
use std::sync::Arc;

mod heartbeat;
pub mod library;
mod persistence;
mod playback;

pub(crate) mod online;
pub use online::{QueueAction, QueueTrack};

#[derive(Clone, Debug, serde::Deserialize)]
pub struct QueueSource {
    pub path: String,
    pub source_key: Option<String>,
}

/// A provider occurrence never carries an expiring playback URL.
#[derive(Clone, Debug)]
pub enum QueueItem {
    Source(QueueSource),
    Online(Box<QueueTrack>),
}

impl QueueItem {
    pub fn needs_ncm(&self) -> bool {
        matches!(self, Self::Online(track) if track.id.ncm().is_some())
    }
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

impl From<QueueEntryError> for AppError {
    fn from(error: QueueEntryError) -> Self {
        match error {
            QueueEntryError::Database(error) => Self::Database(error),
            QueueEntryError::InvalidInput(message) => Self::InvalidInput(message),
            QueueEntryError::NotFound(message) => Self::NotFound(message),
            QueueEntryError::Conflict(message) => Self::Conflict(message),
        }
    }
}

impl QueueService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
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

pub(crate) fn cancel_pending_entry_before_queue_mutation(
    state: &Arc<AppState>,
    target_entry_id: Option<i64>,
) -> Result<(), AppError> {
    let player = state.player.lock();
    let shared = player.shared_state();
    let pending_entry_id = shared.pending_queue_entry_id();
    if pending_entry_id.is_some()
        && target_entry_id.is_none_or(|target| Some(target) == pending_entry_id)
        && !player.cancel_preload()
    {
        return Err(AppError::Conflict(
            "The pending queue entry is already transitioning to playback".into(),
        ));
    }
    Ok(())
}

pub(super) fn queue_order_changed_for_entries(
    state: &Arc<AppState>,
    base_revision: u64,
    entry_ids: &[i64],
    projection_requires_reload: bool,
) {
    if projection_requires_reload || entry_ids.len() > super::changes::MAX_QUEUE_DELTA_ROWS {
        queue_order::queue_order_changed(state);
        return;
    }
    if entry_ids.is_empty() {
        return;
    }
    match state.app_db.queue_entries_by_ids("active", entry_ids) {
        Ok(entries) if entries.len() == entry_ids.len() => {
            queue_order::queue_order_changed_with_projection(state, Some((base_revision, entries)));
        }
        Ok(_) => queue_order::queue_order_changed(state),
        Err(error) => {
            log::warn!("Failed to prepare incremental queue projection: {error}");
            queue_order::queue_order_changed(state);
        }
    }
}

fn resolve_inputs(
    state: &AppState,
    sources: &[QueueSource],
) -> Result<Vec<QueueEntryInput>, AppError> {
    sources
        .iter()
        .map(|source| resolve_input(state, source))
        .collect()
}

fn resolve_input(state: &AppState, source: &QueueSource) -> Result<QueueEntryInput, AppError> {
    let resolved = source_access::resolve_media_source(
        &state.app_db,
        &source.path,
        source.source_key.as_deref(),
    )?;
    let selection = resolved.source_key.map_or(
        QueueSourceSelection::Public,
        QueueSourceSelection::WebDavExplicit,
    );
    Ok(QueueEntryInput::path(resolved.path, selection))
}

#[cfg(test)]
mod tests {
    use super::{QueueEntryRecord, QueueSource};
    use crate::app_database::QueueEntryStatus;
    use crate::application::AppError;

    #[tokio::test]
    async fn play_source_now_moves_existing_track_and_keeps_the_rest_of_the_queue() {
        use crate::application::{
            AppServices, test_support::playback_test_state, test_support::write_wave,
        };
        let (state, directory) = playback_test_state("single-track-playback");
        let sources: Vec<_> = ["a.wav", "b.wav", "c.wav"]
            .into_iter()
            .map(|name| {
                let path = directory.join(name);
                write_wave(&path, 1);
                QueueSource {
                    path: path.to_string_lossy().into_owned(),
                    source_key: None,
                }
            })
            .collect();
        let services = AppServices::from_state(&state);
        let queue = services.queue();
        queue
            .replace_and_play(sources.clone(), 0)
            .unwrap()
            .result()
            .await
            .unwrap();
        let before = state.app_db.list_queue_entries("active").unwrap();

        for _ in 0..2 {
            queue
                .play_source_now(sources[2].clone())
                .unwrap()
                .result()
                .await
                .unwrap();
            let after = state.app_db.list_queue_entries("active").unwrap();
            assert_eq!(
                after.iter().map(|entry| entry.entry_id).collect::<Vec<_>>(),
                [before[0].entry_id, before[2].entry_id, before[1].entry_id],
            );
            assert_eq!(
                state.player_shared.current_queue_entry_id(),
                Some(before[2].entry_id)
            );
        }

        drop((queue, services));
        state.playback.jobs.drain().await.unwrap();
        state.db_jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn play_source_now_switches_tracks_after_replacing_a_single_track_queue() {
        use crate::application::{
            AppServices, test_support::playback_test_state, test_support::write_wave,
        };
        let (state, directory) = playback_test_state("switch-after-play-all");
        let sources: Vec<_> = ["a.wav", "b.wav", "c.wav"]
            .into_iter()
            .map(|name| {
                let path = directory.join(name);
                write_wave(&path, 1);
                QueueSource {
                    path: path.to_string_lossy().into_owned(),
                    source_key: None,
                }
            })
            .collect();
        let services = AppServices::from_state(&state);
        let queue = services.queue();

        queue
            .play_source_now(sources[0].clone())
            .unwrap()
            .result()
            .await
            .unwrap();
        queue
            .replace_and_play(sources.clone(), 0)
            .unwrap()
            .result()
            .await
            .unwrap();
        let before = state.app_db.list_queue_entries("active").unwrap();

        let snapshot = queue
            .play_source_now(sources[1].clone())
            .unwrap()
            .result()
            .await
            .unwrap();
        let after = state.app_db.list_queue_entries("active").unwrap();

        assert_eq!(snapshot.file_path.as_deref(), before[1].source.path());
        assert_eq!(
            state.player_shared.current_queue_entry_id(),
            Some(before[1].entry_id)
        );
        assert_eq!(
            after.iter().map(|entry| entry.entry_id).collect::<Vec<_>>(),
            before
                .iter()
                .map(|entry| entry.entry_id)
                .collect::<Vec<_>>(),
        );

        drop((queue, services));
        state.playback.jobs.drain().await.unwrap();
        state.db_jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn play_source_now_starts_the_entry_already_queued_next_without_moving_it() {
        use crate::application::{
            AppServices, test_support::playback_test_state, test_support::write_wave,
        };
        let (state, directory) = playback_test_state("already-next-playback");
        let sources: Vec<_> = ["a.wav", "b.wav", "c.wav"]
            .into_iter()
            .map(|name| {
                let path = directory.join(name);
                write_wave(&path, 1);
                QueueSource {
                    path: path.to_string_lossy().into_owned(),
                    source_key: None,
                }
            })
            .collect();
        let services = AppServices::from_state(&state);
        let queue = services.queue();
        queue
            .replace_and_play(sources.clone(), 0)
            .unwrap()
            .result()
            .await
            .unwrap();
        let before = state.app_db.list_queue_entries("active").unwrap();

        queue
            .play_source_now(sources[1].clone())
            .unwrap()
            .result()
            .await
            .unwrap();
        let after = state.app_db.list_queue_entries("active").unwrap();
        assert_eq!(
            after.iter().map(|entry| entry.entry_id).collect::<Vec<_>>(),
            before
                .iter()
                .map(|entry| entry.entry_id)
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            state.player_shared.current_queue_entry_id(),
            Some(before[1].entry_id)
        );

        drop((queue, services));
        state.playback.jobs.drain().await.unwrap();
        state.db_jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn queue_entries_read_returns_the_committed_play_order() {
        use crate::application::AppServices;
        let directory =
            std::env::temp_dir().join(format!("sumi-queue-entries-{}", rand::random::<u64>()));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        let services = AppServices::from_state(&state);
        services
            .queue()
            .replace(vec![
                super::QueueSource {
                    path: "https://queue.example.test/first.wav".into(),
                    source_key: None,
                },
                super::QueueSource {
                    path: "https://queue.example.test/second.wav".into(),
                    source_key: None,
                },
            ])
            .unwrap()
            .result()
            .await
            .unwrap();

        let entries = services.queue().entries().unwrap().result().await.unwrap();

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.source.path().unwrap())
                .collect::<Vec<_>>(),
            [
                "https://queue.example.test/first.wav",
                "https://queue.example.test/second.wav"
            ]
        );
        state.db_jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(services);
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn sparse_key_rebalance_invalidates_chained_queue_projection_delta() {
        use crate::{app_database::QueuePlacement, application::AppServices};

        let directory = std::env::temp_dir().join(format!(
            "sumi-queue-rebalance-projection-{}",
            rand::random::<u64>()
        ));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        state
            .app_db
            .append_queue_entries(
                "active",
                &[
                    "https://queue.example.test/first.wav".into(),
                    "https://queue.example.test/anchor.wav".into(),
                ],
            )
            .unwrap();
        let anchor_id = state.app_db.list_queue_entries("active").unwrap()[1].entry_id;
        let services = AppServices::from_state(&state);
        let queue = services.queue();
        let from_revision = queue.revision().unwrap();
        let mut rebalance_revision = None;
        let mut incremental_delta_count = 0;

        for index in 0..40 {
            queue
                .insert(
                    vec![super::QueueSource {
                        path: format!("https://queue.example.test/insert-{index}.wav"),
                        source_key: None,
                    }],
                    QueuePlacement::Before(anchor_id),
                )
                .unwrap()
                .result()
                .await
                .unwrap();
            let revision = queue.revision().unwrap();
            match queue.projection_delta(from_revision, revision).unwrap() {
                Some(delta) => {
                    incremental_delta_count += 1;
                    assert_eq!(delta.entries.len(), incremental_delta_count);
                }
                None => {
                    assert!(incremental_delta_count > 1);
                    rebalance_revision = Some(revision);
                    break;
                }
            }
        }

        let rebalance_revision = rebalance_revision.expect("sparse gap should rebalance");
        assert!(incremental_delta_count > 1);
        assert!(
            queue
                .projection_delta(from_revision, rebalance_revision)
                .unwrap()
                .is_none()
        );
        let entries = queue.entries().unwrap().result().await.unwrap();
        let shuffle_enabled = state
            .app_db
            .get_queue_snapshot()
            .unwrap()
            .is_some_and(|snapshot| snapshot.shuffle_enabled);
        let entry_order = entries
            .iter()
            .map(|entry| (entry.entry_id, entry.position_index, entry.shuffle_index))
            .collect::<Vec<_>>();
        assert!(!shuffle_enabled, "fixture unexpectedly enabled shuffle");
        assert!(
            entries
                .windows(2)
                .all(|pair| { pair[0].position_index < pair[1].position_index }),
            "shuffle_enabled={shuffle_enabled}; entries={entry_order:?}"
        );
        assert_eq!(entries.last().map(|entry| entry.entry_id), Some(anchor_id));

        drop(services);
        state.db_jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn gapless_publication_requires_a_nonzero_matching_generation_and_entry() {
        let shared = crate::player::SharedState::new();
        shared.set_current_queue_entry_id(Some(9));
        shared.test_track_identity().current_path = Some("next.wav".into());
        let entry = Some(("next.wav", 9));

        assert!(!shared.gapless_generation_published(0, entry));
        assert!(!shared.gapless_generation_published(7, entry));

        shared
            .preload
            .gapless_published_generation
            .store(7, std::sync::atomic::Ordering::Release);
        assert!(shared.gapless_generation_published(7, entry));
        assert!(!shared.gapless_generation_published(7, Some(("other.wav", 9))));
        assert!(!shared.gapless_generation_published(8, entry));
    }

    #[tokio::test]
    async fn next_wait_does_not_block_pause_or_commit_after_new_playback_intent() {
        use crate::{
            application::{AppError, AppServices},
            player::PlayerState,
        };
        use std::sync::atomic::Ordering;
        let directory =
            std::env::temp_dir().join(format!("sumi-queue-next-{}", rand::random::<u64>()));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        state
            .app_db
            .replace_queue_entries("active", &["first.wav".into(), "second.wav".into()])
            .unwrap();
        let entries = state.app_db.list_queue_entries("active").unwrap();
        let shared = &state.player_shared;
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        shared.test_track_identity().current_path = Some("first.wav".into());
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
            shared.track_identity().current_path.as_deref(),
            Some("first.wav")
        );
        assert_eq!(shared.loading.load_generation.load(Ordering::Acquire), 0);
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
            std::env::temp_dir().join(format!("sumi-queue-staged-{}", rand::random::<u64>()));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
        state
            .app_db
            .replace_queue_entries("active", &paths)
            .unwrap();
        let entries = state.app_db.list_queue_entries("active").unwrap();
        let shared = std::sync::Arc::clone(&state.player_shared);
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        shared.test_track_identity().current_path =
            Some(entries[0].source.path().unwrap().to_owned());
        super::queue_order::sync_queue_snapshot_from_shared(&state, &shared);
        crate::application::test_support::stage_ready_gapless_preload(
            &shared,
            entries[1].source.path().unwrap(),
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
                .pending_preload_is_installed()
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
                directory, state, ..
            } = self;
            drop(state);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[tokio::test]
    async fn removing_claimed_pending_entry_conflicts_without_deleting_its_row() {
        let staged = stage_next_entry(&["first.wav", "second.wav", "third.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);
        let token = staged.shared.preload_claim_snapshot().0;
        assert_eq!(
            staged.shared.claim_preload_for_activation(token),
            Some(false)
        );

        let result = services
            .queue()
            .remove(staged.entries[1].entry_id)
            .unwrap()
            .result()
            .await;

        assert!(matches!(result, Err(AppError::Conflict(_))));
        assert!(
            staged
                .state
                .app_db
                .queue_entry_by_id("active", staged.entries[1].entry_id)
                .unwrap()
                .is_some()
        );
        let current_remove = services
            .queue()
            .remove(staged.entries[0].entry_id)
            .unwrap()
            .result()
            .await;
        assert!(matches!(current_remove, Err(AppError::Conflict(_))));
        assert!(
            staged
                .state
                .app_db
                .queue_entry_by_id("active", staged.entries[0].entry_id)
                .unwrap()
                .is_some()
        );
        drop(services);
        staged.close();
    }

    #[tokio::test]
    async fn removed_next_entry_is_not_swapped_in_at_the_track_boundary() {
        use crate::application::test_support::{STAGED_NEXT_SAMPLE, render_across_track_end};
        let staged = stage_next_entry(&["first.wav", "second.wav", "third.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);

        services
            .queue()
            .remove(staged.entries[1].entry_id)
            .unwrap()
            .result()
            .await
            .unwrap();
        let remaining = services.queue().entries().unwrap().result().await.unwrap();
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
    async fn removing_last_current_entry_stops_playback_and_clears_cursor() {
        use crate::player::PlayerState;

        let directory = std::env::temp_dir().join(format!(
            "sumi-queue-remove-current-{}",
            rand::random::<u64>()
        ));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        state
            .app_db
            .replace_queue_entries("active", &["current.wav".to_string()])
            .unwrap();
        let entry = state.app_db.list_queue_entries("active").unwrap().remove(0);
        let shared = &state.player_shared;
        shared.set_current_queue_entry_id(Some(entry.entry_id));
        shared.state.store(PlayerState::Playing);
        let services = crate::application::AppServices::from_state(&state);

        services
            .queue()
            .remove(entry.entry_id)
            .unwrap()
            .result()
            .await
            .unwrap();

        assert_eq!(shared.state.load(), PlayerState::Stopped);
        assert_eq!(shared.current_queue_entry_id(), None);
        assert_eq!(
            state
                .app_db
                .get_queue_snapshot()
                .unwrap()
                .unwrap()
                .current_entry_id,
            None
        );

        drop(services);
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn removing_current_entry_keeps_successor_paused() {
        use crate::player::PlayerState;

        let directory = std::env::temp_dir().join(format!(
            "sumi-queue-remove-paused-{}",
            rand::random::<u64>()
        ));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        let successor_path = directory.join("successor.wav");
        let mut wav = Vec::with_capacity(48);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&40_u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&44_100_u32.to_le_bytes());
        wav.extend_from_slice(&88_200_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&4_u32.to_le_bytes());
        wav.extend_from_slice(&[0, 0, 0, 0]);
        std::fs::write(&successor_path, wav).unwrap();
        state
            .app_db
            .replace_queue_entries(
                "active",
                &[
                    "removed.wav".to_string(),
                    successor_path.to_string_lossy().into_owned(),
                ],
            )
            .unwrap();
        let entries = state.app_db.list_queue_entries("active").unwrap();
        let shared = &state.player_shared;
        shared.set_current_queue_entry_id(Some(entries[0].entry_id));
        shared.state.store(PlayerState::Paused);
        let services = crate::application::AppServices::from_state(&state);

        services
            .queue()
            .remove(entries[0].entry_id)
            .unwrap()
            .result()
            .await
            .unwrap();

        assert_eq!(shared.state.load(), PlayerState::Paused);
        assert_eq!(shared.current_queue_entry_id(), Some(entries[1].entry_id));

        drop(services);
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn edits_that_keep_the_successor_keep_its_staged_preload() {
        let staged = stage_next_entry(&["first.wav", "second.wav", "third.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);
        let before = staged.state.playback.current_intent();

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
        assert!(!staged.state.playback.is_intent_current(before));
        staged.close();
    }

    #[tokio::test]
    async fn changed_successor_requeues_and_withdraws_the_staged_preload() {
        let staged = stage_next_entry(&["first.wav", "second.wav", "third.wav"]);
        let services = crate::application::AppServices::from_state(&staged.state);
        let entry_id = staged.entries[1].entry_id;
        staged
            .state
            .app_db
            .mark_queue_entry_status("active", entry_id, QueueEntryStatus::Preloading)
            .unwrap();

        services
            .queue()
            .move_entry(
                staged.entries[2].entry_id,
                crate::app_database::QueueMovePlacement::Next,
            )
            .unwrap()
            .result()
            .await
            .unwrap();

        let row = staged.state.app_db.queue_entry_by_id("active", entry_id);
        assert_eq!(row.unwrap().unwrap().status, QueueEntryStatus::Queued);
        assert_eq!(
            crate::player::current_preload_readiness(&staged.shared),
            crate::player::PendingPromotionReadiness::Unavailable
        );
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

        services
            .queue()
            .enqueue(vec![super::QueueSource {
                path: appended.to_string_lossy().into_owned(),
                source_key: None,
            }])
            .unwrap()
            .result()
            .await
            .unwrap();
        let entries = services.queue().entries().unwrap().result().await.unwrap();
        assert_eq!(entries.len(), 3);

        // Appending cannot change which entry follows the cursor, so the
        // preload stays staged and still names the queue's next entry.
        let (preload, next) = staged.staged_and_next();
        assert_eq!(preload, Some(staged.entries[1].entry_id));
        assert_eq!(preload, next);
        staged.close();
    }

    #[tokio::test]
    async fn explicit_entry_with_wrong_path_does_not_fall_back() {
        use crate::application::AppServices;

        let directory =
            std::env::temp_dir().join(format!("sumi-queue-wrong-path-{}", rand::random::<u64>()));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        state
            .app_db
            .replace_queue_entries("active", &["first.wav".into(), "second.wav".into()])
            .unwrap();
        let rows = state.app_db.list_queue_entries("active").unwrap();
        let services = AppServices::from_state(&state);
        let result = services
            .queue()
            .play(
                Some(rows[1].entry_id),
                Some(rows[0].source.path().unwrap().to_owned()),
            )
            .unwrap()
            .result()
            .await;
        assert!(matches!(result, Err(AppError::NotFound(_))));

        state.playback.jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(services);
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn replace_and_play_rejects_an_invalid_start_before_replacing_the_queue() {
        use crate::application::AppServices;

        let directory = std::env::temp_dir().join(format!(
            "sumi-queue-invalid-start-{}",
            rand::random::<u64>()
        ));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        state
            .app_db
            .replace_queue_entries("active", &["previous.wav".into()])
            .unwrap();
        let services = AppServices::from_state(&state);

        let result = services.queue().replace_and_play(
            vec![QueueSource {
                path: "replacement.wav".into(),
                source_key: None,
            }],
            1,
        );

        assert!(matches!(
            result,
            Err(crate::application::AppError::InvalidInput(_))
        ));
        assert_eq!(
            state
                .app_db
                .list_queue_entries("active")
                .unwrap()
                .iter()
                .map(|entry| entry.source.path().unwrap())
                .collect::<Vec<_>>(),
            ["previous.wav"]
        );

        drop(services);
        state.db_jobs.drain().await.unwrap();
        state.control.drain().unwrap();
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

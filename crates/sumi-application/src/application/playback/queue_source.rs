use super::load::load_queue_entry_at;
use super::queue_order::emit_queue_updated_from_shared;
use super::queue_preload::queue_next_from_persistent_queue;
use crate::app_database::QueueEntryRecord;
use crate::application::state::{AppState, PlaybackIntentToken};
use crate::player::{PlayerState, SharedState};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Identifies one provider preparation against the queue occurrence and transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::application) struct QueuePreparationId {
    pub entry_id: i64,
    pub playback_intent: crate::application::state::PlaybackIntentToken,
    pub load_generation: u64,
    pub preload_generation: Option<u64>,
}

/// Active provider preparation slot owned by `PlaybackDomainState`.
pub(crate) struct PendingQueuePreparation {
    id: QueuePreparationId,
    cancel: crate::application::jobs::Cancellation,
}

impl PendingQueuePreparation {
    pub(in crate::application) fn cancel(&self) {
        self.cancel.cancel();
    }
}

/// At most one source refresh is allowed for a failed load generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QueueSourceRefreshId {
    pub entry_id: i64,
    pub load_generation: u64,
}

/// True when the supervisor owns the terminal error notification for this attempt.
pub(crate) fn refresh_failed_queue_source(data: &Arc<AppState>, shared: &Arc<SharedState>) -> bool {
    let services = crate::application::AppServices::from_state(data);
    refresh_failed_queue_source_with(data, shared, move |request| async move {
        if let Some(song_id) = request.track_id.ncm() {
            let resolver = crate::application::ncm::NcmService::new(services.clone());
            let resolved = resolver
                .resolve_track(crate::application::ncm::types::ResolveNcmTrackRequest {
                    song_id: request.track_id,
                    failed_source: request.entry.source.path().map(str::to_owned),
                    level: None,
                    source_page_url: request
                        .source_page_url
                        .unwrap_or_else(|| format!("https://music.163.com/song?id={song_id}")),
                    title: request.entry.title,
                    artist: request.entry.artist,
                    album: request.entry.album,
                    duration_secs: request.entry.duration_secs,
                    artwork_url: request.entry.external_artwork_url,
                })?
                .result()
                .await?;
            return Ok(QueueSourceResolution {
                stream_url: resolved.stream_url,
                title: resolved.title,
                artist: resolved.artist,
                album: resolved.album,
                duration_secs: resolved.duration_secs,
                cover_url: resolved.cover_url,
            });
        }

        let metadata = request
            .entry
            .source
            .online()
            .map(|online| online.metadata.clone());
        let resolved = services
            .authorized_catalog()
            .resolve_active_stream(
                request.track_id,
                metadata,
                None,
                false,
                crate::application::jobs::Cancellation::default(),
            )?
            .result()
            .await?;
        Ok(QueueSourceResolution {
            stream_url: resolved.url,
            title: None,
            artist: None,
            album: None,
            duration_secs: None,
            cover_url: None,
        })
    })
}

struct QueueSourceRefreshRequest {
    entry: QueueEntryRecord,
    track_id: crate::TrackId,
    source_page_url: Option<String>,
}

struct QueueSourceResolution {
    stream_url: String,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration_secs: Option<f64>,
    cover_url: Option<String>,
}

fn refresh_failed_queue_source_with<F, Fut>(
    data: &Arc<AppState>,
    shared: &Arc<SharedState>,
    resolve: F,
) -> bool
where
    F: FnOnce(QueueSourceRefreshRequest) -> Fut + Send + 'static,
    Fut: Future<Output = Result<QueueSourceResolution, super::AppError>> + Send + 'static,
{
    let intent = data.playback.current_intent();
    let generation = shared.loading.load_generation.load(Ordering::Acquire);
    let Some((playback_state, position)) = shared.failed_source() else {
        return false;
    };
    let Some(entry_id) = shared.current_queue_entry_id() else {
        return false;
    };
    let Some(source_path) = shared.track_identity().current_path.clone() else {
        return false;
    };
    let Ok(Some(entry)) = data.app_db.queue_entry_by_id("active", entry_id) else {
        return false;
    };
    if !matches!(&entry.source, crate::app_database::QueueEntrySource::Path {
        path, access: crate::app_database::QueueSourceAccess::Public, ..
    } if path == &source_path)
    {
        return false;
    }
    let track_source = data
        .app_db
        .online_track_source_for_path(&source_path)
        .ok()
        .flatten();
    let Some(track_id) = entry
        .track_id()
        .or_else(|| track_source.as_ref().map(|source| source.track_id))
    else {
        return false;
    };
    let attempt = QueueSourceRefreshId {
        entry_id,
        load_generation: generation,
    };
    {
        let mut attempted = data.playback.queue_source_refresh_attempt.lock();
        if *attempted == Some(attempt)
            || !data.playback.is_intent_current(intent)
            || shared.loading.load_generation.load(Ordering::Acquire) != generation
        {
            return false;
        }
        *attempted = Some(attempt);
    }

    let request = QueueSourceRefreshRequest {
        entry: entry.clone(),
        track_id,
        source_page_url: track_source.and_then(|source| source.source_page_url),
    };
    let owned = Arc::clone(data);
    let retry_shared = Arc::clone(shared);
    let job = data.playback.jobs.spawn_drain(async move {
        let resolved = match resolve(request).await {
            Ok(track) => track,
            Err(error) => {
                report_refresh_failure(&owned, intent, attempt);
                log::warn!("Queue source refresh failed for entry {entry_id}: {error}");
                return Ok(());
            }
        };
        let fresh_path = resolved.stream_url;
        let mut refreshed = entry;
        refreshed.source.resolve_to(fresh_path.clone());
        refreshed.media_id = Some(crate::app_database::media_id_for_path(&fresh_path));
        refreshed.title = resolved.title.or(refreshed.title);
        refreshed.artist = resolved.artist.or(refreshed.artist);
        refreshed.album = resolved.album.or(refreshed.album);
        refreshed.duration_secs = resolved.duration_secs.or(refreshed.duration_secs);
        refreshed.external_artwork_url = resolved.cover_url.or(refreshed.external_artwork_url);
        let commit = Arc::clone(&owned);
        let outcome = owned
            .control
            .submit_wait(move || {
                if !queue_source_refresh_is_current(
                    &commit,
                    &retry_shared,
                    &source_path,
                    intent,
                    attempt,
                ) {
                    return Err(super::AppError::Conflict(
                        "Queue source changed while refreshing an expired URL".into(),
                    ));
                }
                if !commit
                    .app_db
                    .refresh_queue_entry_source("active", entry_id, Some(&source_path), &fresh_path)
                    .map_err(super::AppError::from)?
                {
                    return Err(super::AppError::Conflict(
                        "Queue entry changed while refreshing an expired URL".into(),
                    ));
                }
                if track_id.ncm().is_none()
                    && crate::source_policy::looks_like_http_url(&fresh_path)
                    && let Err(error) =
                        commit
                            .app_db
                            .record_online_track_source(&fresh_path, track_id, None)
                {
                    log::warn!(
                        "Failed to persist refreshed online track source for {}: {error}",
                        track_id.provider()
                    );
                }
                emit_queue_updated_from_shared(&retry_shared);
                commit
                    .changes
                    .publish(&[crate::application::changes::Domain::Queue]);
                let retry_attempt = QueueSourceRefreshId {
                    entry_id,
                    load_generation: generation + 1,
                };
                *commit.playback.queue_source_refresh_attempt.lock() = Some(retry_attempt);
                if let Err(error) =
                    load_queue_entry_at(&commit, refreshed, playback_state, position)
                {
                    clear_queue_source_refresh_attempt(&commit, retry_attempt);
                    commit
                        .changes
                        .publish_event(crate::application::messages::Event::LoadError(
                            error.to_string(),
                        ));
                    return Err(error);
                }
                Ok(())
            })
            .await;
        let result = match outcome {
            Ok(commit) => commit.result().await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            report_refresh_failure(&owned, intent, attempt);
            log::warn!("Queue source refresh commit failed for entry {entry_id}: {error}");
        }
        Ok(())
    });
    if let Err(error) = job {
        clear_queue_source_refresh_attempt(data, attempt);
        log::warn!("Failed to start queue source refresh for entry {entry_id}: {error}");
        return false;
    }
    true
}

fn report_refresh_failure(
    data: &AppState,
    intent: PlaybackIntentToken,
    attempt: QueueSourceRefreshId,
) {
    let shared = &data.player_shared;
    if data.playback.is_intent_current(intent)
        && shared.loading.load_generation.load(Ordering::Acquire) == attempt.load_generation
        && shared.current_queue_entry_id() == Some(attempt.entry_id)
        && let Some(error) = shared.loading.load_error.read().clone()
    {
        data.changes
            .publish_event(crate::application::messages::Event::LoadError(error));
    }
    clear_queue_source_refresh_attempt(data, attempt);
}

fn clear_queue_source_refresh_attempt(data: &AppState, attempt: QueueSourceRefreshId) {
    let mut attempted = data.playback.queue_source_refresh_attempt.lock();
    if *attempted == Some(attempt) {
        *attempted = None;
    }
}

fn queue_source_refresh_is_current(
    data: &AppState,
    shared: &SharedState,
    source_path: &str,
    intent: PlaybackIntentToken,
    attempt: QueueSourceRefreshId,
) -> bool {
    data.playback.is_intent_current(intent)
        && shared.loading.load_generation.load(Ordering::Acquire) == attempt.load_generation
        && shared.current_queue_entry_id() == Some(attempt.entry_id)
        && shared.track_identity().current_path.as_deref() == Some(source_path)
        && *data.playback.queue_source_refresh_attempt.lock() == Some(attempt)
}

/// The bridge never waits for a provider on the control lane. The same entry
/// is checked again before loading/preloading; a new transport intent retires
/// and cancels the active preparation.
pub(in crate::application) struct QueuePreparationLease {
    state: Arc<AppState>,
    identity: QueuePreparationId,
    cancel: crate::application::jobs::Cancellation,
}

impl QueuePreparationLease {
    pub(in crate::application) fn acquire(
        state: &Arc<AppState>,
        identity: QueuePreparationId,
    ) -> Option<Self> {
        let mut pending = state.playback.queue_preparation.lock();
        if pending.as_ref().is_some_and(|slot| slot.id == identity) {
            return None;
        }
        let cancel = crate::application::jobs::Cancellation::default();
        if let Some(previous) = pending.replace(PendingQueuePreparation {
            id: identity,
            cancel: cancel.clone(),
        }) {
            previous.cancel();
        }
        Some(Self {
            state: state.clone(),
            identity,
            cancel,
        })
    }

    pub(in crate::application) fn cancellation(&self) -> crate::application::jobs::Cancellation {
        self.cancel.clone()
    }

    pub(in crate::application) fn is_current(&self) -> bool {
        let shared = &self.state.player_shared;
        !self.cancel.is_cancelled()
            && self
                .state
                .playback
                .is_intent_current(self.identity.playback_intent)
            && shared.loading.load_generation.load(Ordering::Acquire)
                == self.identity.load_generation
            && self
                .identity
                .preload_generation
                .is_none_or(|generation| shared.preload_generation() == generation)
            && self
                .state
                .playback
                .queue_preparation
                .lock()
                .as_ref()
                .is_some_and(|slot| slot.id == self.identity)
    }
}

impl Drop for QueuePreparationLease {
    fn drop(&mut self) {
        let mut pending = self.state.playback.queue_preparation.lock();
        if pending
            .as_ref()
            .is_some_and(|slot| slot.id == self.identity)
        {
            *pending = None;
        }
    }
}

pub(super) fn schedule_online_entry(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback: Option<(PlayerState, f64)>,
) -> Result<(), super::AppError> {
    let intent = data.playback.current_intent();
    let shared = Arc::clone(&data.player_shared);
    let generation = shared.loading.load_generation.load(Ordering::Acquire);
    let identity = QueuePreparationId {
        entry_id: entry.entry_id,
        playback_intent: intent,
        load_generation: generation,
        preload_generation: None,
    };
    let Some(lease) = QueuePreparationLease::acquire(data, identity) else {
        return Ok(());
    };
    let owned = data.clone();
    let service = crate::application::AppServices::from_state(data).queue();
    data.playback.jobs.spawn_drain(async move {
        let result = async {
            let entry = service.prepare_queue_entry(entry, intent).await?;
            let commit = owned.clone();
            owned
                .control
                .submit_wait(move || {
                    if !lease.is_current() {
                        return Err(super::AppError::Conflict(
                            "Playback changed while preparing online entry".into(),
                        ));
                    }
                    if let Some((playback_state, position)) = playback {
                        load_queue_entry_at(&commit, entry, playback_state, position)?;
                    } else {
                        queue_next_from_persistent_queue(&commit)?;
                    }
                    Ok(())
                })
                .await?
                .result()
                .await
        }
        .await;
        if let Err(error) = result {
            log::warn!("Online queue preparation failed: {error}");
            if playback.is_some()
                && !matches!(
                    error,
                    super::AppError::Conflict(_)
                        | super::AppError::Cancelled
                        | super::AppError::Closing
                )
            {
                owned
                    .changes
                    .publish_event(crate::application::messages::Event::LoadError(
                        error.to_string(),
                    ));
            }
        }
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_database::QueueEntryInput;
    use crate::app_database::QueueEntryStatus;
    use crate::application::test_support::playback_test_state;
    use std::path::PathBuf;

    fn queue_source_refresh_fixture(
        name: &str,
        track_id: crate::TrackId,
        provider_metadata: crate::track_metadata::ProviderTrackMetadata,
    ) -> (
        Arc<AppState>,
        PathBuf,
        Arc<crate::player::SharedState>,
        String,
        String,
        i64,
    ) {
        let (data, temp_dir) = playback_test_state(name);
        let expired_path = "https://music.163.com/fixture/expired.mp3".to_string();
        let fresh_path = temp_dir.join("refreshed.wav");
        let data_bytes = 44_100_u32 * 2;
        let mut wave = Vec::with_capacity(44 + data_bytes as usize);
        wave.extend_from_slice(b"RIFF");
        wave.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wave.extend_from_slice(b"WAVEfmt ");
        wave.extend_from_slice(&16_u32.to_le_bytes());
        wave.extend_from_slice(&1_u16.to_le_bytes());
        wave.extend_from_slice(&1_u16.to_le_bytes());
        wave.extend_from_slice(&44_100_u32.to_le_bytes());
        wave.extend_from_slice(&88_200_u32.to_le_bytes());
        wave.extend_from_slice(&2_u16.to_le_bytes());
        wave.extend_from_slice(&16_u16.to_le_bytes());
        wave.extend_from_slice(b"data");
        wave.extend_from_slice(&data_bytes.to_le_bytes());
        wave.resize(44 + data_bytes as usize, 0);
        std::fs::write(&fresh_path, wave).unwrap();
        let fresh_path = fresh_path
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        data.app_db
            .append_queue_entry_with_source(
                "active",
                &QueueEntryInput::resolved_online(
                    expired_path.clone(),
                    crate::app_database::OnlineQueueTrack {
                        track_id,
                        user_id: None,
                        provider_metadata,
                        display: Default::default(),
                        title: "Fixture Song".into(),
                        artist: "Fixture Artist".into(),
                        album: "Fixture Album".into(),
                        duration_secs: 1.0,
                        artwork_url: None,
                    },
                ),
            )
            .unwrap();
        if let Some(song_id) = track_id.ncm() {
            data.app_db
                .record_online_track_source(
                    &expired_path,
                    track_id,
                    Some(&format!("https://music.163.com/song?id={song_id}")),
                )
                .unwrap();
        }
        let entry = data.app_db.list_queue_entries("active").unwrap().remove(0);
        let shared = Arc::clone(&data.player_shared);
        shared.set_current_queue_entry_id(Some(entry.entry_id));
        shared.test_track_identity().current_path = Some(expired_path.clone());
        shared.loading.load_generation.store(4, Ordering::Release);
        for _ in 0..10 {
            data.playback.advance_intent();
        }
        (
            data,
            temp_dir,
            shared,
            expired_path,
            fresh_path,
            entry.entry_id,
        )
    }

    #[test]
    fn refreshed_queue_source_cannot_commit_after_newer_playback_intent() {
        let (data, temp_dir) = playback_test_state("stale-source-refresh");
        let shared = Arc::clone(&data.player_shared);
        shared.set_current_queue_entry_id(Some(7));
        shared.test_track_identity().current_path =
            Some("https://music.example.test/old.mp3".into());
        shared.loading.load_generation.store(4, Ordering::Release);
        for _ in 0..10 {
            data.playback.advance_intent();
        }
        let intent = data.playback.current_intent();
        *data.playback.queue_source_refresh_attempt.lock() = Some(QueueSourceRefreshId {
            entry_id: 7,
            load_generation: 4,
        });

        assert!(queue_source_refresh_is_current(
            &data,
            &shared,
            "https://music.example.test/old.mp3",
            intent,
            QueueSourceRefreshId {
                entry_id: 7,
                load_generation: 4
            },
        ));
        data.playback.advance_intent();
        assert!(!queue_source_refresh_is_current(
            &data,
            &shared,
            "https://music.example.test/old.mp3",
            intent,
            QueueSourceRefreshId {
                entry_id: 7,
                load_generation: 4
            },
        ));
        assert_eq!(
            *data.playback.queue_source_refresh_attempt.lock(),
            Some(QueueSourceRefreshId {
                entry_id: 7,
                load_generation: 4
            })
        );

        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[tokio::test]
    async fn mid_song_refresh_restores_the_decoder_window_at_the_interrupted_position() {
        for state in [PlayerState::Playing, PlayerState::Paused] {
            verify_mid_song_refresh(state).await;
        }
    }

    fn fail_source(shared: &SharedState, state: PlayerState) {
        shared.state.store(state);
        shared.record_source_failure(shared.loading.load_generation.load(Ordering::Acquire));
        *shared.loading.load_error.write() = Some("expired source".into());
    }

    async fn verify_mid_song_refresh(state: PlayerState) {
        let (data, temp_dir, shared, _, fresh_path, entry_id) = queue_source_refresh_fixture(
            "provider-refresh-resume",
            crate::TrackId::Ncm(42),
            crate::track_metadata::ProviderTrackMetadata::Ncm,
        );
        if state == PlayerState::Paused {
            shared.request_seek_to_frame(22_050);
        } else {
            shared
                .playback_clock
                .callback
                .position_frames
                .store(22_050, Ordering::Release);
        }
        shared.total_frames.store(44_100, Ordering::Release);
        fail_source(&shared, state);
        let mut events = data.changes.subscribe_events();
        assert!(refresh_failed_queue_source_with(
            &data,
            &shared,
            move |_| async move {
                Ok(QueueSourceResolution {
                    stream_url: fresh_path,
                    title: None,
                    artist: None,
                    album: None,
                    duration_secs: None,
                    cover_url: None,
                })
            }
        ));
        data.playback.jobs.drain().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while shared.loading.is_loading.load(Ordering::Acquire) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(shared.current_queue_entry_id(), Some(entry_id));
        let rt = shared.streaming.windowed_session_rt.load_full().unwrap();
        let window = rt.window_snapshot().unwrap();
        assert_eq!(
            window.origin_frame(),
            shared.sample_rate.load(Ordering::Acquire) / 2
        );
        assert_eq!(shared.state.load(), state);
        assert!(shared.failed_source().is_none());
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(
                event,
                crate::application::messages::Event::LoadError(_)
            ));
        }
        fail_source(&shared, state);
        assert!(!refresh_failed_queue_source_with(
            &data,
            &shared,
            |_| async { panic!("a failed refresh must not recurse") }
        ));
        drop(window);
        drop(rt);
        drop(shared);
        drop(data);
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[tokio::test]
    async fn refresh_failure_reports_the_terminal_error_and_keeps_the_resume_point() {
        let (data, dir, shared, _, _, _) = queue_source_refresh_fixture(
            "provider-refresh-failure",
            crate::TrackId::Ncm(42),
            crate::track_metadata::ProviderTrackMetadata::Ncm,
        );
        shared.request_seek_to_frame(22_050);
        fail_source(&shared, PlayerState::Paused);
        let mut events = data.changes.subscribe_events();
        assert!(refresh_failed_queue_source_with(
            &data,
            &shared,
            |_| async { Err(super::super::AppError::Failed("offline".into())) }
        ));
        data.playback.jobs.drain().await.unwrap();
        assert!(matches!(
            events.try_recv(),
            Ok(crate::application::messages::Event::LoadError(_))
        ));
        assert!(events.try_recv().is_err());
        assert_eq!(super::super::resume_position_for_recovery(&shared), 0.5);
        data.player.lock().stop();
        assert!(shared.failed_source().is_none());
        drop(shared);
        drop(data);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn expired_provider_fixture_refreshes_and_plays_the_same_queue_entry() {
        let (data, temp_dir, shared, expired_path, fresh_path, entry_id) =
            queue_source_refresh_fixture(
                "provider-refresh-play",
                crate::TrackId::Ncm(42),
                crate::track_metadata::ProviderTrackMetadata::Ncm,
            );
        fail_source(&shared, PlayerState::Playing);
        let fixture_data = Arc::clone(&data);
        let fixture_path = fresh_path.clone();
        let expected_expired_path = expired_path.clone();
        refresh_failed_queue_source_with(&data, &shared, move |request| async move {
            assert_eq!(request.track_id, crate::TrackId::Ncm(42));
            assert_eq!(
                request.entry.source.path(),
                Some(expected_expired_path.as_str())
            );
            fixture_data
                .app_db
                .record_online_track_source(
                    &fixture_path,
                    crate::TrackId::Ncm(42),
                    Some("https://music.163.com/song?id=42"),
                )
                .unwrap();
            Ok(QueueSourceResolution {
                stream_url: fixture_path,
                title: Some("Fixture Song".into()),
                artist: Some("Fixture Artist".into()),
                album: None,
                duration_secs: Some(1.0),
                cover_url: None,
            })
        });
        data.playback.jobs.drain().await.unwrap();

        let entry = data
            .app_db
            .queue_entry_by_id("active", entry_id)
            .unwrap()
            .unwrap();
        assert_eq!(entry.entry_id, entry_id);
        assert_eq!(entry.source.path(), Some(fresh_path.as_str()));
        assert_eq!(entry.status, QueueEntryStatus::Playing);
        assert_eq!(shared.current_queue_entry_id(), Some(entry_id));
        assert_eq!(
            shared.track_identity().current_path.as_deref(),
            Some(fresh_path.as_str())
        );
        assert_eq!(shared.state.load(), PlayerState::Playing);
        assert_eq!(
            *data.playback.queue_source_refresh_attempt.lock(),
            Some(QueueSourceRefreshId {
                entry_id,
                load_generation: 5
            })
        );

        drop(shared);
        drop(data);
        std::fs::remove_dir_all(temp_dir).unwrap();
    }

    #[tokio::test]
    async fn expired_qq_source_refresh_keeps_provider_identity_and_metadata() {
        let track_id = crate::TrackId::Qq(*b"001qvvgF38HVc4");
        let provider_metadata = crate::track_metadata::ProviderTrackMetadata::Qq {
            numeric_song_id: Some("12345".into()),
            media_mid: Some("001qvvgF38HVc4".into()),
        };
        let (data, temp_dir, shared, _expired_path, fresh_path, entry_id) =
            queue_source_refresh_fixture(
                "provider-refresh-qq",
                track_id,
                provider_metadata.clone(),
            );
        let fixture_path = fresh_path.clone();
        fail_source(&shared, PlayerState::Playing);
        let expected_metadata = provider_metadata.clone();
        refresh_failed_queue_source_with(&data, &shared, move |request| async move {
            assert_eq!(request.track_id, track_id);
            let metadata = request
                .entry
                .source
                .online()
                .map(|online| online.metadata.clone());
            assert_eq!(metadata, Some(expected_metadata));
            Ok(QueueSourceResolution {
                stream_url: fixture_path,
                title: None,
                artist: None,
                album: None,
                duration_secs: None,
                cover_url: None,
            })
        });
        data.playback.jobs.drain().await.unwrap();

        let entry = data
            .app_db
            .queue_entry_by_id("active", entry_id)
            .unwrap()
            .unwrap();
        assert_eq!(entry.track_id(), Some(track_id));
        assert_eq!(entry.source.path(), Some(fresh_path.as_str()));
        assert_eq!(entry.status, QueueEntryStatus::Playing);
        assert_eq!(shared.current_queue_entry_id(), Some(entry_id));

        drop(shared);
        drop(data);
        std::fs::remove_dir_all(temp_dir).unwrap();
    }

    #[tokio::test]
    async fn expired_provider_fixture_cannot_commit_after_a_newer_intent() {
        let (data, temp_dir, shared, expired_path, fresh_path, entry_id) =
            queue_source_refresh_fixture(
                "provider-refresh-stale-intent",
                crate::TrackId::Ncm(42),
                crate::track_metadata::ProviderTrackMetadata::Ncm,
            );
        fail_source(&shared, PlayerState::Playing);
        let (started, request_ready) = tokio::sync::oneshot::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let fixture_path = fresh_path.clone();
        refresh_failed_queue_source_with(&data, &shared, move |request| async move {
            let _ = started.send(request.entry.source.path().map(str::to_owned));
            wait.await.unwrap();
            Ok(QueueSourceResolution {
                stream_url: fixture_path,
                title: None,
                artist: None,
                album: None,
                duration_secs: None,
                cover_url: None,
            })
        });
        let request = request_ready.await.unwrap();
        assert_eq!(request.as_deref(), Some(expired_path.as_str()));
        data.playback.advance_intent();
        release.send(()).unwrap();
        data.playback.jobs.drain().await.unwrap();

        let entry = data
            .app_db
            .queue_entry_by_id("active", entry_id)
            .unwrap()
            .unwrap();
        assert_eq!(entry.entry_id, entry_id);
        assert_eq!(entry.source.path(), Some(expired_path.as_str()));
        assert_eq!(shared.current_queue_entry_id(), Some(entry_id));
        assert_eq!(
            shared.track_identity().current_path.as_deref(),
            Some(expired_path.as_str())
        );
        assert_eq!(*data.playback.queue_source_refresh_attempt.lock(), None);

        drop(shared);
        drop(data);
        std::fs::remove_dir_all(temp_dir).unwrap();
    }
}

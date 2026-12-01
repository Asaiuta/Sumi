use super::load::{load_queue_entry, load_queue_entry_with_state};
use super::queue_order::emit_queue_updated_from_shared;
use super::queue_preload::queue_next_from_persistent_queue;
use crate::app_database::QueueEntryRecord;
use crate::application::state::AppState;
use crate::player::{PlayerState, SharedState};
use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Identifies one provider preparation against the queue occurrence and transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QueuePreparationId {
    pub entry_id: i64,
    pub playback_intent: u64,
    pub load_generation: u64,
}

/// At most one source refresh is allowed for a failed load generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QueueSourceRefreshId {
    pub entry_id: i64,
    pub load_generation: u64,
}

pub(crate) fn refresh_failed_queue_source(data: &Arc<AppState>, shared: &Arc<SharedState>) {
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
            .catalog()
            .resolve_stream(
                request.track_id,
                metadata,
                None,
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
    });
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
) where
    F: FnOnce(QueueSourceRefreshRequest) -> Fut + Send + 'static,
    Fut: Future<Output = Result<QueueSourceResolution, super::AppError>> + Send + 'static,
{
    let Some(entry_id) = shared.current_queue_entry_id() else {
        return;
    };
    let Some(source_path) = shared.current_track_path.read().clone() else {
        return;
    };
    let generation = shared.loading.load_generation.load(Ordering::Acquire);
    let intent = data.playback.intent.load(Ordering::Acquire);
    let Ok(Some(entry)) = data.app_db.queue_entry_by_id("active", entry_id) else {
        return;
    };
    if !matches!(&entry.source, crate::app_database::QueueEntrySource::Path {
        path, access: crate::app_database::QueueSourceAccess::Public, ..
    } if path == &source_path)
    {
        return;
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
        return;
    };
    let attempt = QueueSourceRefreshId {
        entry_id,
        load_generation: generation,
    };
    {
        let mut attempted = data.playback.queue_source_refresh_attempt.lock();
        if *attempted == Some(attempt) {
            return;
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
    let autoplay = data.playback.queue_load_autoplay.load(Ordering::Acquire);
    let job = data.playback.jobs.spawn_drain(async move {
        let resolved = match resolve(request).await {
            Ok(track) => track,
            Err(error) => {
                clear_queue_source_refresh_attempt(&owned, attempt);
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
                    .map_err(super::AppError::Failed)?
                {
                    return Err(super::AppError::Conflict(
                        "Queue entry changed while refreshing an expired URL".into(),
                    ));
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
                if let Err(error) = load_queue_entry(&commit, refreshed, autoplay) {
                    clear_queue_source_refresh_attempt(&commit, retry_attempt);
                    return Err(super::AppError::Failed(error));
                }
                Ok(())
            })
            .await;
        let result = match outcome {
            Ok(commit) => commit.result().await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            clear_queue_source_refresh_attempt(&owned, attempt);
            log::warn!("Queue source refresh commit failed for entry {entry_id}: {error}");
        }
        Ok(())
    });
    if let Err(error) = job {
        clear_queue_source_refresh_attempt(data, attempt);
        log::warn!("Failed to start queue source refresh for entry {entry_id}: {error}");
    }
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
    intent: u64,
    attempt: QueueSourceRefreshId,
) -> bool {
    data.playback.intent.load(Ordering::Acquire) == intent
        && shared.loading.load_generation.load(Ordering::Acquire) == attempt.load_generation
        && shared.current_queue_entry_id() == Some(attempt.entry_id)
        && shared.current_track_path.read().as_deref() == Some(source_path)
        && *data.playback.queue_source_refresh_attempt.lock() == Some(attempt)
}

/// The bridge never waits for a provider on the control lane. The same entry
/// is checked again before loading/preloading; a new transport intent retires it.
struct QueuePreparationLease {
    state: Arc<AppState>,
    identity: QueuePreparationId,
}
impl Drop for QueuePreparationLease {
    fn drop(&mut self) {
        let mut pending = self.state.playback.queue_preparation.lock();
        if *pending == Some(self.identity) {
            *pending = None;
        }
    }
}

pub(super) fn schedule_online_entry(
    data: &Arc<AppState>,
    entry: QueueEntryRecord,
    playback_state: Option<PlayerState>,
) -> Result<(), String> {
    let intent = data.playback.intent.load(Ordering::Acquire);
    let shared = Arc::clone(&data.player_shared);
    let generation = shared.loading.load_generation.load(Ordering::Acquire);
    let identity = QueuePreparationId {
        entry_id: entry.entry_id,
        playback_intent: intent,
        load_generation: generation,
    };
    {
        let mut pending = data.playback.queue_preparation.lock();
        if *pending == Some(identity) {
            return Ok(());
        }
        *pending = Some(identity);
    }
    let lease = QueuePreparationLease {
        state: data.clone(),
        identity,
    };
    let owned = data.clone();
    let service = crate::application::AppServices::from_state(data).queue();
    data.playback
        .jobs
        .spawn_drain(async move {
            let _lease = lease;
            let result = async {
                let entry = service.prepare_queue_entry(entry, intent).await?;
                let commit = owned.clone();
                owned
                    .control
                    .submit_wait(move || {
                        if commit.playback.intent.load(Ordering::Acquire) != intent
                            || shared.loading.load_generation.load(Ordering::Acquire) != generation
                        {
                            return Err(super::AppError::Conflict(
                                "Playback changed while preparing online entry".into(),
                            ));
                        }
                        if let Some(playback_state) = playback_state {
                            load_queue_entry_with_state(&commit, entry, playback_state)
                                .map_err(super::AppError::Failed)?;
                        } else {
                            queue_next_from_persistent_queue(&commit)
                                .map_err(super::AppError::Failed)?;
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
            }
            Ok(())
        })
        .map_err(|error| error.to_string())?;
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
        *shared.current_track_path.write() = Some(expired_path.clone());
        shared.loading.load_generation.store(4, Ordering::Release);
        data.playback.intent.store(10, Ordering::Release);
        data.playback
            .queue_load_autoplay
            .store(true, Ordering::Release);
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
        *shared.current_track_path.write() = Some("https://music.example.test/old.mp3".into());
        shared.loading.load_generation.store(4, Ordering::Release);
        data.playback.intent.store(10, Ordering::Release);
        *data.playback.queue_source_refresh_attempt.lock() = Some(QueueSourceRefreshId {
            entry_id: 7,
            load_generation: 4,
        });

        assert!(queue_source_refresh_is_current(
            &data,
            &shared,
            "https://music.example.test/old.mp3",
            10,
            QueueSourceRefreshId {
                entry_id: 7,
                load_generation: 4
            },
        ));
        data.playback.intent.fetch_add(1, Ordering::AcqRel);
        assert!(!queue_source_refresh_is_current(
            &data,
            &shared,
            "https://music.example.test/old.mp3",
            10,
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
    async fn expired_provider_fixture_refreshes_and_plays_the_same_queue_entry() {
        let (data, temp_dir, shared, expired_path, fresh_path, entry_id) =
            queue_source_refresh_fixture(
                "provider-refresh-play",
                crate::TrackId::Ncm(42),
                crate::track_metadata::ProviderTrackMetadata::Ncm,
            );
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
            shared.current_track_path.read().as_deref(),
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
        data.playback.intent.fetch_add(1, Ordering::AcqRel);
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
            shared.current_track_path.read().as_deref(),
            Some(expired_path.as_str())
        );
        assert_eq!(*data.playback.queue_source_refresh_attempt.lock(), None);

        drop(shared);
        drop(data);
        std::fs::remove_dir_all(temp_dir).unwrap();
    }
}

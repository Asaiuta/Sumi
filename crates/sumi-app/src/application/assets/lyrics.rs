//! One current-track lyric pipeline for native and HTTP clients.
use super::{local, CurrentLyrics, CurrentLyricsRequest};
use crate::application::{
    catalog::ProviderTrackMetadata,
    jobs::{Cancellation, Ticket},
    lyrics::LyricLine,
    ncm::types::ResolveNcmTrackLyricsRequest,
    state::AppState,
    AppError, AppServices,
};
use std::{
    future::Future,
    sync::{atomic::Ordering, Arc},
};

mod cache;
use cache::OnlineLyricKey;

struct CurrentTrack {
    generation: u64,
    account_revision: u64,
    path: Option<String>,
    lyrics: Option<String>,
    title: Option<String>,
    artist: Option<String>,
    provider_metadata: Option<ProviderTrackMetadata>,
    duration_secs: Option<f64>,
}

impl CurrentTrack {
    fn capture(state: &AppState) -> Self {
        let (generation, path, lyrics, title, artist, entry_id) = {
            let player = state.player.lock();
            let shared = player.shared_state();
            let metadata = shared.track_metadata.read();
            let path = shared
                .current_track_path
                .read()
                .clone()
                .or_else(|| shared.file_path.read().clone());
            (
                shared.loading.load_generation.load(Ordering::Acquire),
                path,
                metadata.lyrics.clone(),
                metadata.title.clone(),
                metadata.artist.clone(),
                shared.current_queue_entry_id(),
            )
        };
        let queue_entry =
            entry_id.and_then(|id| state.app_db.queue_entry_by_id("active", id).ok().flatten());
        let provider_metadata = queue_entry
            .as_ref()
            .and_then(|entry| entry.provider_metadata_json.as_deref())
            .and_then(|text| serde_json::from_str(text).ok());
        let duration_secs = queue_entry.and_then(|entry| entry.duration_secs);
        Self {
            generation,
            account_revision: state.online.account_revision.load(Ordering::Acquire),
            path,
            lyrics,
            title,
            artist,
            provider_metadata,
            duration_secs,
        }
    }

    fn check(&self, state: &AppState) -> Result<(), AppError> {
        state.closing.check()?;
        let player = state.player.lock();
        let shared = player.shared_state();
        let path = shared
            .current_track_path
            .read()
            .clone()
            .or_else(|| shared.file_path.read().clone());
        if self.generation != shared.loading.load_generation.load(Ordering::Acquire)
            || self.path != path
        {
            return Err(AppError::Conflict(
                "Track changed while loading lyrics".into(),
            ));
        }
        if self.account_revision != state.online.account_revision.load(Ordering::Acquire) {
            return Err(AppError::Conflict(
                "NCM account changed while loading lyrics".into(),
            ));
        }
        Ok(())
    }
}

enum PreparedLyrics {
    Ready(CurrentLyrics),
    Online(OnlineLyricKey),
}

fn prepare(
    state: &AppState,
    track: &CurrentTrack,
    input: CurrentLyricsRequest,
    cancel: &Cancellation,
) -> Result<PreparedLyrics, AppError> {
    cancel.check()?;
    track.check(state)?;
    let Some(path) = track.path.as_deref() else {
        return Ok(PreparedLyrics::Ready(CurrentLyrics::default()));
    };
    let stored_id = state
        .app_db
        .online_track_source_for_path(path)
        .map_err(AppError::Failed)?
        .map(|source| source.track_id);
    if stored_id
        .zip(input.song_id)
        .is_some_and(|(stored, requested)| stored != requested)
    {
        return Err(AppError::Conflict(
            "Lyric song ID does not match the current track".into(),
        ));
    }
    let song_id = stored_id.or(input.song_id);
    let is_local =
        song_id.is_none() && !crate::application::analysis::library_root::is_http_url(path);
    // Restored playback can expose the path before decoder tags are populated.
    // Match the same persisted metadata used by the playback projection, without
    // reopening the audio file or depending on a later UI refresh.
    let catalog = if is_local && !input.lyric_dirs.is_empty() {
        state
            .app_db
            .media_metadata_for_path(path)
            .map_err(AppError::Failed)?
    } else {
        None
    };
    let title = track
        .title
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| catalog.as_ref().and_then(|item| item.title.as_deref()));
    let artist = track
        .artist
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| catalog.as_ref().and_then(|item| item.artist.as_deref()));
    if let Some(value) = state.lyric_library.read(
        &input.lyric_dirs,
        super::library::Identity {
            id: song_id.and_then(|id| id.ncm()),
            title: is_local.then_some(title).flatten(),
            artist: is_local.then_some(artist).flatten(),
        },
        cancel,
        &state.closing,
    )? {
        return Ok(PreparedLyrics::Ready(value));
    }
    let cue = state
        .app_db
        .cue_playback_source(path)
        .map_err(AppError::Failed)?;
    let lyric_path = cue
        .as_ref()
        .map_or(path, |source| source.physical_path.as_str());
    let remote = crate::application::analysis::library_root::is_http_url(lyric_path);
    let local = if remote {
        track
            .lyrics
            .as_deref()
            .and_then(local::read_embedded_lyrics_if_present)
            .map(|lyrics| (lyrics, "embedded".to_owned()))
    } else {
        local::read_current_local_lyrics(lyric_path, track.lyrics.as_deref())
            .map_err(AppError::Failed)?
    };
    if let Some((lyrics, source)) = local {
        let lyrics = match cue.as_ref() {
            Some(segment) => slice_cue_lyrics(lyrics, segment),
            None => lyrics,
        };
        if !lyrics.is_empty() {
            return Ok(PreparedLyrics::Ready(CurrentLyrics {
                lyrics,
                source: Some(source),
            }));
        }
    }
    let key = match song_id {
        Some(song_id) if song_id.ncm().is_some() => Some(OnlineLyricKey::Track(song_id)),
        Some(song_id) => Some(OnlineLyricKey::CatalogTrack {
            id: song_id,
            metadata: track.provider_metadata.clone(),
            title: title.unwrap_or_default().to_owned(),
            artist: artist.map(str::to_owned),
            duration_secs: track
                .duration_secs
                .filter(|duration| duration.is_finite() && *duration >= 0.0)
                .map(|duration| duration.floor() as u64),
        }),
        None if !remote => {
            OnlineLyricKey::from_metadata(track.title.as_deref(), track.artist.as_deref())
        }
        None => None,
    };
    let Some(key) = key else {
        return Ok(PreparedLyrics::Ready(CurrentLyrics::default()));
    };
    cancel.check()?;
    Ok(match cache::read(&state.runtime_paths.cache_dir, &key) {
        Some(lyrics) => PreparedLyrics::Ready(CurrentLyrics {
            lyrics,
            source: Some("ncm-cache".into()),
        }),
        None => PreparedLyrics::Online(key),
    })
}

fn slice_cue_lyrics(
    mut lyrics: Vec<LyricLine>,
    segment: &crate::app_database::CuePlaybackSource,
) -> Vec<LyricLine> {
    let start = segment.start_tick as f64 / 75.0;
    let end = segment
        .end_tick
        .map_or(segment.duration_secs, |tick| tick as f64 / 75.0);
    if !start.is_finite() || !end.is_finite() || end <= start {
        return Vec::new();
    }
    let mut sliced = Vec::with_capacity(lyrics.len());
    for index in 0..lyrics.len() {
        let next_start = lyrics.get(index + 1).map(|line| line.time);
        let line = &mut lyrics[index];
        let line_end = line.end_time.or(next_start).unwrap_or(f64::INFINITY);
        if line.time >= end || line_end <= start {
            continue;
        }
        line.time = (line.time.max(start) - start).max(0.0);
        line.end_time = Some(line_end.min(end) - start);
        if let Some(words) = &mut line.words {
            words.retain_mut(|word| {
                if word.end_time <= start || word.start_time >= end {
                    return false;
                }
                word.start_time = (word.start_time.max(start) - start).max(0.0);
                word.end_time = (word.end_time.min(end) - start).max(word.start_time);
                word.end_time > word.start_time
            });
        }
        sliced.push(line.clone());
    }
    sliced
}

#[cfg(test)]
mod cue_tests {
    use super::slice_cue_lyrics;
    use crate::{
        app_database::CuePlaybackSource,
        application::lyrics::{LyricLine, LyricWord},
    };

    #[test]
    fn cue_lyrics_are_clipped_and_shifted_to_segment_time() {
        let source = CuePlaybackSource {
            physical_path: "D:/music/disc.flac".into(),
            start_tick: 375,
            end_tick: Some(750),
            frame_range: (0, 1),
            duration_secs: 20.0,
        };
        let lyrics = vec![
            LyricLine {
                time: 4.0,
                end_time: None,
                text: "continues into track".into(),
                translated: None,
                roman: None,
                words: Some(vec![LyricWord {
                    start_time: 4.5,
                    end_time: 5.5,
                    text: "word".into(),
                }]),
            },
            LyricLine {
                time: 10.5,
                end_time: None,
                text: "after track".into(),
                translated: None,
                roman: None,
                words: None,
            },
        ];

        let result = slice_cue_lyrics(lyrics, &source);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].time, 0.0);
        assert_eq!(result[0].end_time, Some(5.0));
        let word = &result[0].words.as_ref().unwrap()[0];
        assert_eq!((word.start_time, word.end_time), (0.0, 0.5));
    }
}

pub(super) fn current_lyrics(
    services: &AppServices,
    input: CurrentLyricsRequest,
    cancel: Cancellation,
) -> Result<Ticket<CurrentLyrics>, AppError> {
    let provider = services.clone();
    resolve_with(services, input, cancel, move |key, cancel| async move {
        match key {
            OnlineLyricKey::Track(song_id) => provider
                .ncm()
                .track_lyrics_with_cancellation(ResolveNcmTrackLyricsRequest { song_id }, cancel)?
                .result()
                .await
                .map(|value| value.lyrics),
            OnlineLyricKey::CatalogTrack {
                id,
                metadata,
                title,
                artist,
                duration_secs,
            } => {
                provider
                    .catalog()
                    .lyrics(
                        id,
                        metadata,
                        title,
                        artist,
                        duration_secs.map(|duration| duration as f64),
                        cancel,
                    )?
                    .result()
                    .await
            }
            OnlineLyricKey::Metadata { title, artist } => {
                provider
                    .ncm()
                    .lyrics_for_metadata(title, artist, cancel)?
                    .result()
                    .await
            }
        }
    })
}

fn resolve_with<F, Fut>(
    services: &AppServices,
    input: CurrentLyricsRequest,
    cancel: Cancellation,
    fetch: F,
) -> Result<Ticket<CurrentLyrics>, AppError>
where
    F: FnOnce(OnlineLyricKey, Cancellation) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Vec<LyricLine>, AppError>> + Send + 'static,
{
    let state = services.state()?;
    let captured_state = state.clone();
    let captured = state
        .control
        .submit(move || Ok(CurrentTrack::capture(&captured_state)))?;
    let owned = state.clone();
    state.online.jobs.spawn_drain(async move {
        let track = Arc::new(captured.result().await?);
        let result = async {
            let local_track = track.clone();
            let local_state = owned.clone();
            let local_cancel = cancel.clone();
            let prepared = owned
                .db_jobs
                .spawn_blocking(move |closing| {
                    closing.check()?;
                    prepare(&local_state, &local_track, input, &local_cancel)
                })?
                .result()
                .await?;
            cancel.check()?;
            track.check(&owned)?;
            match prepared {
                PreparedLyrics::Ready(value) => Ok(value),
                PreparedLyrics::Online(key) => {
                    let source = match &key {
                        OnlineLyricKey::CatalogTrack { id, .. } => id.provider(),
                        _ => "ncm",
                    };
                    let lyrics = tokio::select! {
                        biased;
                        _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
                        _ = cancel.cancelled() => return Err(AppError::Cancelled),
                        result = fetch(key.clone(), cancel.clone()) => result,
                    }?;
                    cancel.check()?;
                    track.check(&owned)?;
                    if lyrics.is_empty() {
                        Ok(CurrentLyrics::default())
                    } else {
                        let cache_state = owned.clone();
                        let cache_track = track.clone();
                        let cache_lyrics = lyrics.clone();
                        let cache_cancel = cancel.clone();
                        let cached = match owned.db_jobs.spawn_blocking(move |closing| {
                            closing.check()?;
                            cache_cancel.check()?;
                            cache_track.check(&cache_state)?;
                            let shared = &cache_state.player_shared;
                            if let Some(_writer) = shared.cache_writes.try_read() {
                                cache::write(
                                    &cache_state.runtime_paths.cache_dir,
                                    &key,
                                    &cache_lyrics,
                                );
                            }
                            Ok(())
                        }) {
                            Ok(ticket) => ticket.result().await,
                            Err(error) => Err(error),
                        };
                        if let Err(error) = cached {
                            log::warn!("Could not store resolved lyrics: {error}");
                        }
                        Ok(CurrentLyrics {
                            lyrics,
                            source: Some(source.into()),
                        })
                    }
                }
            }
        }
        .await;
        let final_state = owned.clone();
        owned
            .control
            .submit_wait(move || {
                cancel.check()?;
                track.check(&final_state)?;
                result
            })
            .await?
            .result()
            .await
    })
}

#[cfg(test)]
mod tests;

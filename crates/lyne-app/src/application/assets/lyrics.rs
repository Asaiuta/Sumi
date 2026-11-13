//! One current-track lyric pipeline for native and HTTP clients.
use super::{local, CurrentLyrics, CurrentLyricsRequest};
use crate::application::{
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
}

impl CurrentTrack {
    fn capture(state: &AppState) -> Self {
        let player = state.player.lock();
        let shared = player.shared_state();
        let path = shared
            .current_track_path
            .read()
            .clone()
            .or_else(|| shared.file_path.read().clone());
        let metadata = shared.track_metadata.read();
        Self {
            generation: shared.load_generation.load(Ordering::Acquire),
            account_revision: state.online.account_revision.load(Ordering::Acquire),
            path,
            lyrics: metadata.lyrics.clone(),
            title: metadata.title.clone(),
            artist: metadata.artist.clone(),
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
        if self.generation != shared.load_generation.load(Ordering::Acquire) || self.path != path {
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
        .ncm_track_source_for_path(path)
        .map_err(AppError::Failed)?
        .map(|source| source.song_id);
    if stored_id
        .zip(input.song_id)
        .is_some_and(|(stored, requested)| stored != requested)
    {
        return Err(AppError::Conflict(
            "Lyric song ID does not match the current track".into(),
        ));
    }
    let song_id = stored_id.or(input.song_id);
    if let Some(song_id) = song_id {
        if let Some((lyrics, source)) =
            local::read_local_override_lyrics(&input.lyric_dirs, song_id)
                .map_err(AppError::Failed)?
        {
            return Ok(PreparedLyrics::Ready(CurrentLyrics {
                lyrics,
                source: Some(source),
            }));
        }
    }
    let remote = crate::application::analysis::library_root::is_http_url(path);
    let local = if remote {
        track
            .lyrics
            .as_deref()
            .and_then(local::read_embedded_lyrics_if_present)
            .map(|lyrics| (lyrics, "embedded".to_owned()))
    } else {
        local::read_current_local_lyrics(path, track.lyrics.as_deref()).map_err(AppError::Failed)?
    };
    if let Some((lyrics, source)) = local {
        return Ok(PreparedLyrics::Ready(CurrentLyrics {
            lyrics,
            source: Some(source),
        }));
    }
    let key = match song_id {
        Some(song_id) => Some(OnlineLyricKey::Ncm(song_id)),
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

pub(super) fn current_lyrics(
    services: &AppServices,
    input: CurrentLyricsRequest,
    cancel: Cancellation,
) -> Result<Ticket<CurrentLyrics>, AppError> {
    let provider = services.clone();
    resolve_with(services, input, cancel, move |key, cancel| async move {
        match key {
            OnlineLyricKey::Ncm(song_id) => provider
                .ncm()
                .track_lyrics_with_cancellation(ResolveNcmTrackLyricsRequest { song_id }, cancel)?
                .result()
                .await
                .map(|value| value.lyrics),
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
    if input.song_id.is_some_and(|id| id <= 0) {
        return Err(AppError::InvalidInput(
            "NCM song id must be positive".into(),
        ));
    }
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
                            cache::write(&cache_state.runtime_paths.cache_dir, &key, &cache_lyrics);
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
                            source: Some("ncm".into()),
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

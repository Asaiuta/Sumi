//! One current-track lyric pipeline for application clients.
use super::{
    CurrentLyrics, CurrentLyricsRequest, LyricResolutionOptions, LyricSourcePreference, local,
};
use crate::application::{
    AppError, AppServices,
    assets::LyricProvider,
    jobs::{Cancellation, Ticket},
    lyrics::{LyricLine, OnlineLyricFormat},
    ncm::types::ResolvedNcmTrackLyrics,
    state::AppState,
};
use crate::track_metadata::ProviderTrackMetadata;
use std::{
    future::Future,
    sync::{Arc, atomic::Ordering},
};

mod auxiliary;
mod cache;
pub(crate) fn remove_cached_matched_lyrics(path: &std::path::Path) -> std::io::Result<bool> {
    cache::remove_matched_lyrics(path)
}

pub(crate) fn remove_cached_ttml_lyrics(path: &std::path::Path) -> std::io::Result<bool> {
    cache::remove_ttml_lyrics(path)
}

pub(crate) fn cached_lyric_flags(path: &std::path::Path) -> std::io::Result<(bool, bool)> {
    cache::lyric_cache_flags(path)
}
use cache::OnlineLyricKey;
mod matching;
mod multi;
mod verification;

mod request;
pub use request::{LyricsRequestControl, LyricsUpdate};

struct CurrentTrack {
    generation: u64,
    path: Option<String>,
    embedded: parking_lot::Mutex<local::EmbeddedLyrics>,
    title: Option<String>,
    artist: Option<String>,
    queue_track_id: Option<crate::TrackId>,
    provider_metadata: Option<ProviderTrackMetadata>,
    duration_secs: Option<f64>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

impl CurrentTrack {
    fn capture(state: &AppState) -> Result<Self, AppError> {
        let (generation, path, lyrics, title, artist, entry_id) = {
            let player = state.player.lock();
            let shared = player.shared_state();
            let identity = shared.track_identity();
            let metadata = &identity.metadata;
            let path = identity.path().map(str::to_owned);
            (
                shared.loading.load_generation.load(Ordering::Acquire),
                path,
                metadata.lyrics.clone(),
                metadata.title.clone(),
                metadata.artist.clone(),
                shared.current_queue_entry_id(),
            )
        };
        let queue_entry = match entry_id {
            Some(id) => state.app_db.queue_entry_by_id("active", id)?,
            None => None,
        };
        let matching_entry = queue_entry.filter(|entry| {
            path.as_deref()
                .zip(entry.source.path())
                .is_some_and(|(current_path, entry_path)| {
                    crate::app_database::media_id_for_path(current_path)
                        == crate::app_database::media_id_for_path(entry_path)
                })
        });
        let queue_track_id = matching_entry.as_ref().and_then(|entry| entry.track_id());
        let provider_metadata = matching_entry
            .as_ref()
            .and_then(|entry| entry.source.online())
            .map(|online| online.metadata.clone());
        let duration_secs = matching_entry
            .as_ref()
            .and_then(|entry| entry.duration_secs);
        let title = non_empty(title).or_else(|| {
            matching_entry
                .as_ref()
                .and_then(|entry| non_empty(entry.title.clone()))
        });
        let artist = non_empty(artist).or_else(|| {
            matching_entry
                .as_ref()
                .and_then(|entry| non_empty(entry.artist.clone()))
        });
        Ok(Self {
            generation,
            path,
            embedded: parking_lot::Mutex::new(local::EmbeddedLyrics::from_runtime(lyrics)),
            title,
            artist,
            queue_track_id,
            provider_metadata,
            duration_secs,
        })
    }

    fn check(&self, state: &AppState) -> Result<(), AppError> {
        state.closing.check()?;
        let player = state.player.lock();
        let shared = player.shared_state();
        let path = shared.track_identity().path().map(str::to_owned);
        if self.generation != shared.loading.load_generation.load(Ordering::Acquire)
            || self.path != path
        {
            return Err(AppError::Conflict(
                "Track changed while loading lyrics".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct OnlineSelection {
    prefer_online: bool,
    source_order: Vec<LyricProvider>,
    source_preference: LyricSourcePreference,
    format_order: Vec<OnlineLyricFormat>,
    amll_mirror: Option<String>,
}

impl From<LyricResolutionOptions> for OnlineSelection {
    fn from(mut options: LyricResolutionOptions) -> Self {
        options.normalize();
        Self {
            prefer_online: options.prefer_online,
            source_order: options.source_order,
            source_preference: options.source_preference,
            format_order: options.format_order,
            amll_mirror: options.amll_enabled.then_some(options.amll_db_server),
        }
    }
}

impl OnlineSelection {
    pub(super) fn ordered_sources(
        &self,
        track_provider: Option<LyricProvider>,
    ) -> Vec<LyricProvider> {
        self.source_preference
            .ordered_sources(&self.source_order, track_provider)
    }
}

enum PreparedLyrics {
    Ready(CurrentLyrics),
    Online {
        key: OnlineLyricKey,
        fallback: Option<CurrentLyrics>,
        baseline_format: Option<OnlineLyricFormat>,
        cache_epoch: u64,
    },
}

impl PreparedLyrics {
    fn baseline(&self) -> Option<&CurrentLyrics> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Online { fallback, .. } => fallback.as_ref(),
        }
    }
}

async fn publish(
    state: &Arc<AppState>,
    track: &Arc<CurrentTrack>,
    control: &LyricsRequestControl,
    value: CurrentLyrics,
    online: bool,
) -> Result<(), AppError> {
    let state_copy = state.clone();
    let track = track.clone();
    let control = control.clone();
    state
        .control
        .submit_wait(move || {
            control.cancellation().check()?;
            track.check(&state_copy)?;
            control.publish(value, online);
            Ok(())
        })
        .await?
        .result()
        .await
}

#[derive(Clone, Debug, Default)]
struct FetchedLyrics {
    lines: Arc<Vec<LyricLine>>,
    format: Option<OnlineLyricFormat>,
    matched_ncm_id: Option<u64>,
    source: Option<String>,
    instrumental: bool,
    verified_against_local: bool,
    alternatives: Vec<crate::application::catalog::CatalogTrack>,
}

impl From<Vec<LyricLine>> for FetchedLyrics {
    fn from(lines: Vec<LyricLine>) -> Self {
        Self {
            lines: lines.into(),
            ..Self::default()
        }
    }
}

impl From<ResolvedNcmTrackLyrics> for FetchedLyrics {
    fn from(payload: ResolvedNcmTrackLyrics) -> Self {
        Self {
            lines: payload.lyrics.into(),
            format: payload.source_format,
            matched_ncm_id: payload.song_id.ncm(),
            source: Some(payload.source_format.map_or_else(
                || "ncm".into(),
                |format| format!("ncm:{}", lyric_format_name(format)),
            )),
            instrumental: payload.instrumental,
            ..Self::default()
        }
    }
}

fn lyric_format_name(format: OnlineLyricFormat) -> &'static str {
    match format {
        OnlineLyricFormat::Yrc => "yrc",
        OnlineLyricFormat::Qrc => "qrc",
        OnlineLyricFormat::Krc => "krc",
        OnlineLyricFormat::Ttml => "ttml",
        OnlineLyricFormat::Lys => "lys",
        OnlineLyricFormat::Eslrc => "eslrc",
        OnlineLyricFormat::Lrc => "lrc",
    }
}

fn prepare(
    state: &AppState,
    track: &CurrentTrack,
    input: &CurrentLyricsRequest,
    snapshot: &super::library::Snapshot,
    selection: &OnlineSelection,
    cancel: &Cancellation,
    allow_online: bool,
) -> Result<PreparedLyrics, AppError> {
    cancel.check()?;
    track.check(state)?;
    let Some(path) = track.path.as_deref() else {
        return Ok(PreparedLyrics::Ready(CurrentLyrics::default()));
    };
    let stored_id = state
        .app_db
        .online_track_source_for_path(path)
        .map_err(AppError::Database)?
        .map(|source| source.track_id)
        .or(track.queue_track_id);
    if stored_id
        .zip(input.song_id)
        .is_some_and(|(stored, requested)| stored != requested)
    {
        return Err(AppError::Conflict(
            "Lyric song ID does not match the current track".into(),
        ));
    }
    let song_id = stored_id.or(input.song_id);
    let is_local = song_id.is_none() && !crate::source_policy::looks_like_http_url(path);
    // Restored playback can expose the path before decoder tags are populated.
    // Match the same persisted metadata used by the playback projection, without
    // reopening the audio file or depending on a later UI refresh.
    let catalog = if is_local && !input.lyric_dirs.is_empty() {
        state
            .app_db
            .media_metadata_for_path(path)
            .map_err(AppError::Database)?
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
    let local_override = state.lyric_library.read(
        snapshot,
        super::library::Identity {
            id: song_id.and_then(|id| id.ncm()),
            title: is_local.then_some(title).flatten(),
            artist: is_local.then_some(artist).flatten(),
        },
        cancel,
        &state.closing,
    )?;
    let (baseline, remote) = if let Some(value) = local_override {
        (Some(value), crate::source_policy::looks_like_http_url(path))
    } else {
        let cue = state
            .app_db
            .cue_playback_source(path)
            .map_err(AppError::from)?;
        let lyric_path = cue
            .as_ref()
            .map_or(path, |source| source.physical_path.as_str());
        let remote = crate::source_policy::looks_like_http_url(lyric_path);
        let local = if remote {
            track
                .embedded
                .lock()
                .text()
                .map(local::read_embedded_lyrics_if_present)
                .transpose()
                .map_err(AppError::Failed)?
                .flatten()
                .map(|lyrics| (lyrics, "embedded".to_owned()))
        } else {
            local::read_current_local_lyrics(lyric_path, &mut track.embedded.lock(), cancel)?
        };
        let baseline = local.and_then(|(lyrics, source)| {
            let lyrics = match cue.as_ref() {
                Some(segment) => slice_cue_lyrics(lyrics, segment),
                None => lyrics,
            };
            (!lyrics.is_empty()).then_some(CurrentLyrics {
                format: super::LyricFormat::from_extension(&source),
                lyrics: lyrics.into(),
                source: Some(source),
            })
        });
        (baseline, remote)
    };
    if !allow_online || snapshot.is_cold() {
        return Ok(PreparedLyrics::Ready(baseline.unwrap_or_default()));
    }

    let baseline_format = baseline.as_ref().and_then(|value| value.format.online());
    let is_upgrade = baseline.is_some();
    if let Some(baseline) = baseline.as_ref()
        && (!input.options.prefer_online
            || baseline_format.is_none()
            || stored_id.is_none()
            || baseline_format
                .is_some_and(|format| format.priority_in(&selection.format_order) == 0))
    {
        return Ok(PreparedLyrics::Ready(baseline.clone()));
    }

    // An existing lyric may only be upgraded through the persisted exact
    // source identity. Never use title/artist matching to replace a baseline.
    let song_id = if is_upgrade {
        stored_id
    } else {
        stored_id.or(input.song_id)
    };
    let key = match song_id {
        Some(song_id) => Some(OnlineLyricKey::Track {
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
    let Some(mut key) = key else {
        return Ok(PreparedLyrics::Ready(baseline.unwrap_or_default()));
    };
    cancel.check()?;
    let cache_epoch = {
        let guard = state.player_shared.cache_writes.read();
        let epoch = *guard;
        if baseline.is_none() {
            match cache::read(&state.runtime_paths.cache_dir, &key, selection) {
                Some(cache::CacheHit::Lyrics(value)) => return Ok(PreparedLyrics::Ready(value)),
                Some(cache::CacheHit::MatchedId(id)) => {
                    if let OnlineLyricKey::Metadata { matched_id, .. } = &mut key {
                        *matched_id = Some(id);
                    }
                }
                None => {}
            }
        }
        epoch
    };
    Ok(PreparedLyrics::Online {
        key,
        fallback: baseline,
        baseline_format,
        cache_epoch,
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
        line.background.retain_mut(|subline| {
            let subline_end = subline.end_time.or(next_start).unwrap_or(f64::INFINITY);
            if subline.time >= end || subline_end <= start {
                return false;
            }
            subline.time = (subline.time.max(start) - start).max(0.0);
            subline.end_time = Some(subline_end.min(end) - start);
            if let Some(words) = &mut subline.words {
                words.retain_mut(|word| {
                    if word.end_time <= start || word.start_time >= end {
                        return false;
                    }
                    word.start_time = (word.start_time.max(start) - start).max(0.0);
                    word.end_time = (word.end_time.min(end) - start).max(word.start_time);
                    word.end_time > word.start_time
                });
            }
            true
        });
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
                    roman: None,
                    ruby: None,
                }]),
                speaker: None,
                background: vec![crate::application::lyrics::LyricSubline {
                    time: 4.5,
                    end_time: Some(5.5),
                    text: "echo".into(),
                    speaker: Some(1),
                    words: Some(vec![LyricWord {
                        start_time: 4.5,
                        end_time: 5.5,
                        text: "echo".into(),
                        roman: None,
                        ruby: None,
                    }]),
                }],
            },
            LyricLine {
                time: 10.5,
                end_time: None,
                text: "after track".into(),
                translated: None,
                roman: None,
                words: None,
                speaker: None,
                background: Vec::new(),
            },
        ];

        let result = slice_cue_lyrics(lyrics, &source);

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].time, 0.0);
        assert_eq!(result[0].end_time, Some(5.0));
        let word = &result[0].words.as_ref().unwrap()[0];
        assert_eq!((word.start_time, word.end_time), (0.0, 0.5));
        let background = &result[0].background[0];
        assert_eq!((background.time, background.end_time), (0.0, Some(0.5)));
        let word = &background.words.as_ref().unwrap()[0];
        assert_eq!((word.start_time, word.end_time), (0.0, 0.5));
    }
}

pub(super) fn current_lyrics(
    services: &AppServices,
    input: CurrentLyricsRequest,
    control: LyricsRequestControl,
) -> Result<Ticket<CurrentLyrics>, AppError> {
    let provider = services.clone();
    resolve_with_epoch(
        services,
        input,
        control,
        true,
        move |key, selection, baseline, request, cancel, on_preliminary| {
            multi::fetch(
                provider,
                key,
                selection,
                baseline,
                request,
                cancel,
                move |value| on_preliminary(value),
            )
        },
    )
}

pub(super) fn current_local_lyrics(
    services: &AppServices,
) -> Result<Ticket<CurrentLyrics>, AppError> {
    resolve_with_epoch(
        services,
        CurrentLyricsRequest {
            song_id: None,
            lyric_dirs: Vec::new(),
            options: Default::default(),
        },
        LyricsRequestControl::default(),
        false,
        |_, _, _, _, _, _| async { Ok(FetchedLyrics::default()) },
    )
}

#[cfg(test)]
fn resolve_with<F, Fut, Output>(
    services: &AppServices,
    input: CurrentLyricsRequest,
    control: LyricsRequestControl,
    allow_online: bool,
    fetch: F,
) -> Result<Ticket<CurrentLyrics>, AppError>
where
    F: FnOnce(OnlineLyricKey, OnlineSelection, Option<CurrentLyrics>, Cancellation) -> Fut
        + Send
        + 'static,
    Fut: Future<Output = Result<Output, AppError>> + Send + 'static,
    Output: Into<FetchedLyrics> + Send + 'static,
{
    resolve_with_epoch(
        services,
        input,
        control,
        allow_online,
        move |key, selection, baseline, _, cancel, _| fetch(key, selection, baseline, cancel),
    )
}

type PreliminaryPublisher = Arc<dyn Fn(CurrentLyrics) + Send + Sync>;

fn resolve_with_epoch<F, Fut, Output>(
    services: &AppServices,
    input: CurrentLyricsRequest,
    control: LyricsRequestControl,
    allow_online: bool,
    fetch: F,
) -> Result<Ticket<CurrentLyrics>, AppError>
where
    F: FnOnce(
            OnlineLyricKey,
            OnlineSelection,
            Option<CurrentLyrics>,
            multi::FetchContext,
            Cancellation,
            PreliminaryPublisher,
        ) -> Fut
        + Send
        + 'static,
    Fut: Future<Output = Result<Output, AppError>> + Send + 'static,
    Output: Into<FetchedLyrics> + Send + 'static,
{
    let state = services.state()?;
    control.claim()?;
    let cancel = control.cancellation();
    let captured_state = state.clone();
    let captured = state
        .control
        .submit(move || CurrentTrack::capture(&captured_state))?;
    let owned = state.clone();
    state.online.jobs.spawn_drain(async move {
        let _completion = request::Completion(control.clone());
        let track = Arc::new(captured.result().await?);
        let mut fallback_on_conflict = None;
        let mut online_result = false;
        let mut cache_entry = None;
        let selection = OnlineSelection::from(input.options.clone());
        let result = async {
            if track.path.is_none() {
                return Ok(CurrentLyrics::default());
            }
            let mut snapshot = if allow_online {
                owned.lyric_library.snapshot(
                    &input.lyric_dirs,
                    &owned.db_jobs,
                    &cancel,
                    &owned.closing,
                )?
            } else {
                // Track-local reads leave the desktop's configured lyric index alone.
                super::library::Snapshot::default()
            };
            let input = Arc::new(input);
            let prepare_for = async |snapshot: super::library::Snapshot| {
                let track = track.clone();
                let state = owned.clone();
                let cancel = cancel.clone();
                let input = input.clone();
                let selection = selection.clone();
                owned
                    .db_jobs
                    .spawn_blocking(move |closing| {
                        closing.check()?;
                        prepare(
                            &state,
                            &track,
                            &input,
                            &snapshot,
                            &selection,
                            &cancel,
                            allow_online,
                        )
                    })?
                    .result()
                    .await
            };
            let mut prepared = prepare_for(snapshot.clone()).await;
            if snapshot.refreshing() {
                if let Ok(prepared) = &prepared
                    && let Some(baseline) = prepared.baseline()
                    && !baseline.lyrics.is_empty()
                {
                    publish(&owned, &track, &control, baseline.clone(), false).await?;
                }
                let updated = owned
                    .lyric_library
                    .refreshed(&mut snapshot, &cancel, &owned.closing)
                    .await?;
                if let Some(updated) = updated {
                    prepared = prepare_for(updated).await;
                }
            }
            cancel.check()?;
            track.check(&owned)?;
            let prepared = prepared?;
            match prepared {
                PreparedLyrics::Ready(value) => Ok(value),
                PreparedLyrics::Online {
                    key,
                    fallback,
                    baseline_format,
                    cache_epoch,
                } => {
                    fallback_on_conflict = fallback.clone();
                    if let Some(baseline) = &fallback {
                        publish(&owned, &track, &control, baseline.clone(), false).await?;
                    }
                    if key.requires_ncm_account()
                        && selection.source_order.contains(&LyricProvider::Ncm)
                    {
                        control.bind_ncm(&owned)?;
                    }
                    let source = match &key {
                        OnlineLyricKey::Track { id, .. } => id.provider(),
                        _ => "ncm",
                    };
                    let fetch_cancel = control.fetch_cancellation();
                    let preliminary_state = owned.clone();
                    let preliminary_track = track.clone();
                    let preliminary_control = control.clone();
                    let on_preliminary: PreliminaryPublisher = Arc::new(move |value| {
                        let state = preliminary_state.clone();
                        let check_state = state.clone();
                        let track = preliminary_track.clone();
                        let control = preliminary_control.clone();
                        let _ = state.control.submit(move || {
                            if control.check().is_ok() && track.check(&check_state).is_ok() {
                                control.publish(value, true);
                            }
                            Ok(())
                        });
                    });
                    let request = multi::FetchContext::new(&owned, cache_epoch);
                    let verification = request.verification.clone();
                    let fetched = tokio::select! {
                        biased;
                        _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
                        _ = cancel.cancelled() => return Err(AppError::Cancelled),
                        _ = fetch_cancel.cancelled() => {
                            return fallback.ok_or(AppError::Cancelled);
                        },
                        result = fetch(
                            key.clone(),
                            selection.clone(),
                            fallback.clone(),
                            request,
                            fetch_cancel.clone(),
                            on_preliminary,
                        ) => result.map(Into::into),
                    };
                    cancel.check()?;
                    track.check(&owned)?;
                    let fetched = match control.check().and(fetched) {
                        Ok(fetched) => fetched,
                        Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                        Err(error) => {
                            if let Some(baseline) = fallback {
                                owned.closing.check()?;
                                cancel.check()?;
                                track.check(&owned)?;
                                log::debug!(
                                    "Online lyric upgrade failed; preserving baseline: {error}"
                                );
                                return Ok(baseline);
                            }
                            return Err(error);
                        }
                    };
                    if fetched.lines.is_empty() {
                        return Ok(fallback.unwrap_or_default());
                    }
                    let matched_ncm_id = fetched.matched_ncm_id;
                    let cache_value = CurrentLyrics {
                        format: fetched.format.map(Into::into).unwrap_or_default(),
                        lyrics: fetched.lines,
                        source: Some(fetched.source.unwrap_or_else(|| source.into())),
                    };
                    cache_entry = Some((key, cache_value.clone(), matched_ncm_id, cache_epoch));
                    let mut value = cache_value;
                    if let Some(baseline) = fallback.as_ref() {
                        if !baseline_format
                            .zip(fetched.format)
                            .is_some_and(|(local, online)| {
                                online.priority_in(&selection.format_order)
                                    < local.priority_in(&selection.format_order)
                            })
                        {
                            return Ok(baseline.clone());
                        }
                        // The automatic selector already aligned its winner to this
                        // exact local snapshot. Explicit source selection still needs
                        // validation before replacing a visible baseline.
                        if !fetched.verified_against_local {
                            match verification
                                .local_upgrade(baseline.lyrics.clone(), value.lyrics, &fetch_cancel)
                                .await
                            {
                                Ok(Some(lines)) => value.lyrics = lines,
                                Ok(None) => return Ok(baseline.clone()),
                                Err(error) => {
                                    cancel.check()?;
                                    owned.closing.check()?;
                                    log::debug!("Optional lyric verification failed: {error}");
                                    return Ok(baseline.clone());
                                }
                            }
                        }
                    }
                    online_result = true;
                    Ok(value)
                }
            }
        }
        .await;
        let final_state = owned.clone();
        let final_track = track.clone();
        let final_control = control.clone();
        let result = owned
            .control
            .submit_wait(move || {
                final_control.cancellation().check()?;
                if !final_control.is_current() {
                    return Err(AppError::Conflict("Lyric dependency changed".into()));
                }
                final_track.check(&final_state)?;
                if let Ok(value) = &result {
                    if online_result && let Err(error) = final_control.check() {
                        if let Some(baseline) = fallback_on_conflict {
                            final_control.publish(baseline.clone(), false);
                            return Ok(baseline);
                        }
                        return Err(error);
                    }
                    final_control.publish(value.clone(), online_result);
                }
                result
            })
            .await?
            .result()
            .await?;
        if let Some((key, value, matched_ncm_id, cache_epoch)) = cache_entry {
            let cache_state = owned.clone();
            let cached = match owned.db_jobs.spawn_blocking(move |closing| {
                closing.check()?;
                control.check()?;
                track.check(&cache_state)?;
                #[cfg(test)]
                control.observe_cache_write();
                cache::with_cache_epoch(
                    &cache_state.player_shared.cache_writes,
                    cache_epoch,
                    || {
                        cache::write(
                            &cache_state.runtime_paths.cache_dir,
                            &key,
                            &selection,
                            &value,
                            matched_ncm_id,
                        )
                    },
                );
                Ok(())
            }) {
                Ok(ticket) => tokio::select! {
                    _ = cancel.cancelled() => Ok(()),
                    result = ticket.result() => result,
                },
                Err(error) => Err(error),
            };
            if let Err(error) = cached
                && !matches!(error, AppError::Cancelled | AppError::Conflict(_))
            {
                log::warn!("Could not store resolved lyrics: {error}");
            }
        }
        Ok(result)
    })
}

#[cfg(test)]
mod tests;

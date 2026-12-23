//! Ordered NCM/QQ/Kugou lyric resolution plus the optional AMLL TTML DB.
use super::{FetchedLyrics, OnlineSelection, cache::OnlineLyricKey, verification::Verification};
use crate::application::providers::metadata_match::{
    amll_candidate_score, lyric_candidate_score as candidate_score, normalize,
};
use crate::{
    TrackId,
    application::{
        AppError, AppServices,
        assets::{LyricProvider, LyricResolutionOptions},
        catalog::{
            CatalogEntry, CatalogKind, CatalogQuery, CatalogTrack, Provider as CatalogProvider,
        },
        jobs::Cancellation,
        lyrics::{self, LyricLine, OnlineLyricFormat},
        ncm::types::ResolveNcmTrackLyricsRequest,
    },
    track_metadata::ProviderTrackMetadata,
};
use futures_util::future::join_all;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

const AMLL_API: &str = "https://api.amll.dev/v1/lyrics";
const AMLL_POSITIVE_TTL: u64 = 7 * 24 * 60 * 60;
const AMLL_SEARCH_TTL: u64 = 60 * 60;
const AMLL_NEGATIVE_TTL: u64 = 60 * 60;
const AMLL_MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;
const AMLL_MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const AMLL_MAX_CACHE_ENTRIES: usize = 512;

#[derive(Clone)]
struct TrackContext {
    id: Option<TrackId>,
    metadata: Option<ProviderTrackMetadata>,
    title: String,
    artist: Option<String>,
    duration_secs: Option<f64>,
}

impl From<OnlineLyricKey> for TrackContext {
    fn from(key: OnlineLyricKey) -> Self {
        match key {
            OnlineLyricKey::Track {
                id,
                metadata,
                title,
                artist,
                duration_secs,
            } => Self {
                id: Some(id),
                metadata,
                title,
                artist,
                duration_secs: duration_secs.map(|value| value as f64),
            },
            OnlineLyricKey::Metadata {
                title,
                artist,
                matched_id,
            } => Self {
                id: matched_id,
                metadata: matched_id.map(ProviderTrackMetadata::for_track),
                title,
                artist,
                duration_secs: None,
            },
        }
    }
}

pub(super) async fn fetch(
    services: AppServices,
    key: OnlineLyricKey,
    selection: OnlineSelection,
    baseline: Option<super::CurrentLyrics>,
    request: FetchContext,
    cancel: Cancellation,
    on_preliminary: impl Fn(super::CurrentLyrics) + Send + Sync + 'static,
) -> Result<FetchedLyrics, AppError> {
    let context = TrackContext::from(key);
    let track_provider = context.id.map(LyricProvider::for_track);
    let source_order = selection.ordered_sources(track_provider);
    if selection.prefer_online && selection.source_preference == super::LyricSourcePreference::Auto
    {
        return resolve_verified_online(
            request.verification.clone(),
            &source_order,
            track_provider,
            &selection.format_order,
            baseline.as_ref(),
            super::matching::MatchMetadata {
                title: (!context.title.trim().is_empty()).then_some(context.title.as_str()),
                artist: context.artist.as_deref(),
            },
            selection.amll_mirror.is_some(),
            cancel,
            |source, cancel| {
                Box::pin(fetch_source(
                    &services, source, &context, &selection, &request, cancel,
                ))
            },
            |source, alternatives, baseline, cancel| {
                Box::pin(fetch_fallback_candidates(
                    &services,
                    source,
                    &context,
                    &selection,
                    &request,
                    alternatives,
                    baseline,
                    cancel,
                ))
            },
            move |candidate| {
                on_preliminary(super::CurrentLyrics {
                    format: candidate.format.map(Into::into).unwrap_or_default(),
                    lyrics: candidate.lines.clone(),
                    source: candidate.source.clone(),
                });
            },
        )
        .await;
    }

    fetch_in_source_order(&source_order, cancel, |source, cancel| {
        Box::pin(fetch_source(
            &services, source, &context, &selection, &request, cancel,
        ))
    })
    .await
}

type SourceFetch<'a> =
    Pin<Box<dyn Future<Output = Result<Option<FetchedLyrics>, AppError>> + Send + 'a>>;

fn record_error(previous: &mut Option<AppError>, error: AppError) {
    // A later empty source cannot turn a transport failure into a confirmed miss.
    if previous.is_none() || !matches!(error, AppError::NotFound(_)) {
        *previous = Some(error);
    }
}

const FALLBACK_CANDIDATE_LIMIT: usize = 3;

/// Maximum primary formats each provider can deliver (mirrors SPlayer-Next
/// `PLATFORM_MAIN_FORMATS`), plus optional AMLL TTML overlay.
fn provider_can_beat_rank(
    source: LyricProvider,
    best_rank: usize,
    format_order: &[OnlineLyricFormat],
    amll_enabled: bool,
) -> bool {
    let provider_formats: &[OnlineLyricFormat] = match source {
        LyricProvider::Ncm => &[OnlineLyricFormat::Yrc, OnlineLyricFormat::Lrc],
        LyricProvider::Qq => &[OnlineLyricFormat::Qrc, OnlineLyricFormat::Lrc],
        LyricProvider::Kugou => &[OnlineLyricFormat::Krc, OnlineLyricFormat::Lrc],
    };
    if provider_formats
        .iter()
        .any(|format| format.priority_in(format_order) < best_rank)
    {
        return true;
    }
    amll_enabled && OnlineLyricFormat::Ttml.priority_in(format_order) < best_rank
}

async fn fetch_in_source_order<'a>(
    source_order: &[LyricProvider],
    cancel: Cancellation,
    mut fetch: impl FnMut(LyricProvider, Cancellation) -> SourceFetch<'a>,
) -> Result<FetchedLyrics, AppError> {
    let mut last_error = None;
    for source in source_order.iter().copied() {
        cancel.check()?;
        match fetch(source, cancel.clone()).await {
            Ok(Some(candidate)) if !candidate.lines.is_empty() || candidate.instrumental => {
                return Ok(candidate);
            }
            Ok(_) => {}
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(error) => record_error(&mut last_error, error),
        }
    }
    Err(last_error.unwrap_or_else(|| AppError::NotFound("No matching lyrics were found".into())))
}

// Dropping a Ticket only drops its reply. Signal the service jobs as well when
// the owner wins early or the enclosing resolution is cancelled.
#[derive(Default)]
struct PeerRequests(Cancellation);

impl Drop for PeerRequests {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// SPlayer-Next `resolveVerifiedOnline` equivalent:
/// 1. Kick off all non-owner providers in parallel while awaiting the track's
///    own provider first (and publish it immediately when it arrives).
/// 2. Use the local baseline or the track's own provider lyrics as the
///    verification baseline.
/// 3. Verify every higher-ranked cross-source candidate via `compareLyrics` +
///    t2s fallback + auto time shift, retrying up to 3 same-provider candidates
///    when the first fuzzy match differs from the baseline.
/// 4. Supplement missing translations/romanizations from the baseline/donors.
#[allow(clippy::too_many_arguments)]
async fn resolve_verified_online<'a>(
    verification: Verification,
    source_order: &[LyricProvider],
    track_provider: Option<LyricProvider>,
    format_order: &[OnlineLyricFormat],
    local_baseline: Option<&super::CurrentLyrics>,
    meta: super::matching::MatchMetadata<'_>,
    amll_enabled: bool,
    cancel: Cancellation,
    mut fetch: impl FnMut(LyricProvider, Cancellation) -> SourceFetch<'a>,
    mut fetch_fallback: impl FnMut(
        LyricProvider,
        Vec<CatalogTrack>,
        Arc<Vec<LyricLine>>,
        Cancellation,
    ) -> SourceFetch<'a>,
    on_preliminary: impl Fn(&FetchedLyrics),
) -> Result<FetchedLyrics, AppError> {
    let own_provider = track_provider.filter(|provider| source_order.contains(provider));
    let others: Vec<LyricProvider> = source_order
        .iter()
        .copied()
        .filter(|provider| Some(*provider) != own_provider)
        .collect();

    cancel.check()?;
    let peer_requests = PeerRequests::default();
    let mut peers = join_all(others.iter().copied().map(|source| {
        let request = fetch(source, peer_requests.0.clone());
        async move { (source, request.await) }
    }));
    let mut completed_peers = None;
    let mut last_error: Option<AppError> = None;
    let own_candidate = if let Some(own) = own_provider {
        let mut owner = fetch(own, cancel.clone());
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            result = &mut owner => result,
            results = &mut peers => {
                completed_peers = Some(results);
                owner.await
            }
        };
        match result {
            Ok(Some(candidate)) if candidate.instrumental => return Ok(candidate),
            Ok(Some(candidate)) if !candidate.lines.is_empty() => {
                if local_baseline.is_none() {
                    on_preliminary(&candidate);
                }
                Some(candidate)
            }
            Ok(_) => None,
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(error) => {
                last_error = Some(error);
                None
            }
        }
    } else {
        None
    };

    let mut best_rank: usize = if let Some(local) = local_baseline.filter(|b| !b.lyrics.is_empty())
    {
        local
            .format
            .online()
            .map_or(usize::MAX, |format| format.priority_in(format_order))
    } else if let Some(own) = own_candidate.as_ref() {
        candidate_priority(own, format_order)
    } else {
        usize::MAX
    };

    // If the owner already cannot be beaten by any other provider, skip waiting
    // on slow third-party requests just like SPlayer-Next's `canBeatBest`.
    if local_baseline.is_none()
        && !others
            .iter()
            .any(|source| provider_can_beat_rank(*source, best_rank, format_order, amll_enabled))
        && let Some(own) = own_candidate
    {
        return Ok(own);
    }

    let baseline_lines = local_baseline
        .filter(|b| !b.lyrics.is_empty())
        .map(|b| b.lyrics.clone())
        .or_else(|| own_candidate.as_ref().map(|c| c.lines.clone()));
    let other_results = match completed_peers {
        Some(results) => results,
        None => tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            results = peers => results,
        },
    };

    let mut donors = Vec::new();
    if let Some(own) = own_candidate.as_ref() {
        donors.push(own.lines.clone());
    }
    if let Some(local) = local_baseline {
        donors.push(local.lyrics.clone());
    }

    // Keep the original timeline for donors. Only the final winner is shifted.
    let mut best = if let Some(local) = local_baseline {
        if let Some(own) = own_candidate
            && candidate_priority(&own, format_order) < best_rank
            && let Some(offset) = verification
                .offset(&local.lyrics, &own.lines, meta, &cancel)
                .await?
        {
            best_rank = candidate_priority(&own, format_order);
            Some((own, offset))
        } else {
            None
        }
    } else {
        own_candidate.map(|own| (own, 0.0))
    };

    for (source, result) in other_results {
        cancel.check()?;
        let candidate = match result {
            Ok(Some(candidate)) if candidate.instrumental => return Ok(candidate),
            Ok(Some(candidate)) if !candidate.lines.is_empty() => candidate,
            Ok(_) => continue,
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(error) => {
                record_error(&mut last_error, error);
                continue;
            }
        };
        donors.push(candidate.lines.clone());
        let rank = candidate_priority(&candidate, format_order);
        if rank >= best_rank {
            continue;
        }
        let accepted = if let Some(base) = &baseline_lines {
            if let Some(offset) = verification
                .offset(base, &candidate.lines, meta, &cancel)
                .await?
            {
                (candidate, offset)
            } else {
                match fetch_fallback(source, candidate.alternatives, base.clone(), cancel.clone())
                    .await
                {
                    Ok(Some(fallback))
                        if candidate_priority(&fallback, format_order) < best_rank =>
                    {
                        (fallback, 0.0)
                    }
                    Ok(_) => continue,
                    Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                    Err(error) => {
                        log::debug!("{source:?} fallback lyric verification failed: {error}");
                        continue;
                    }
                }
            }
        } else {
            (candidate, 0.0)
        };
        best_rank = candidate_priority(&accepted.0, format_order);
        best = Some(accepted);
    }

    let (mut winner, offset) = best.ok_or_else(|| {
        last_error.unwrap_or_else(|| AppError::NotFound("No matching lyrics were found".into()))
    })?;
    drop(baseline_lines);
    winner.lines = verification
        .finish(winner.lines, offset, donors, &cancel)
        .await?;
    winner.verified_against_local = local_baseline.is_some();
    Ok(winner)
}

#[cfg(test)]
async fn fetch_in_parallel<'a>(
    source_order: &[LyricProvider],
    format_order: &[OnlineLyricFormat],
    baseline: Option<&super::CurrentLyrics>,
    cancel: Cancellation,
    fetch: impl FnMut(LyricProvider, Cancellation) -> SourceFetch<'a>,
) -> Result<FetchedLyrics, AppError> {
    resolve_verified_online(
        Verification::test(),
        source_order,
        None,
        format_order,
        baseline,
        super::matching::MatchMetadata::default(),
        false,
        cancel,
        fetch,
        |_, _, _, _| Box::pin(async { Ok(None) }),
        |_| {},
    )
    .await
}

#[cfg(test)]
fn select_best_candidate(
    mut candidates: Vec<FetchedLyrics>,
    format_order: &[OnlineLyricFormat],
    baseline: Option<&super::CurrentLyrics>,
) -> Option<FetchedLyrics> {
    let baseline_rank = baseline
        .and_then(|baseline| baseline.format.online())
        .map(|format| format.priority_in(format_order));
    let best_index = candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| {
            let rank = candidate_priority(candidate, format_order);
            let Some(baseline) = baseline else {
                return true;
            };
            let Some(baseline_rank) = baseline_rank else {
                return false;
            };
            rank < baseline_rank
                && super::matching::lyrics_match(&baseline.lyrics, &candidate.lines)
        })
        .min_by_key(|(_, candidate)| candidate_priority(candidate, format_order))
        .map(|(index, _)| index)?;

    let mut winner = candidates.remove(best_index);
    super::auxiliary::supplement(
        &mut winner.lines,
        candidates.iter().map(|d| d.lines.as_slice()),
        &|| false,
    );
    Some(winner)
}

fn candidate_priority(candidate: &FetchedLyrics, format_order: &[OnlineLyricFormat]) -> usize {
    let Some(format) = candidate.format else {
        return usize::MAX;
    };
    let has_word_timing = candidate.lines.iter().any(|line| {
        line.words.as_ref().is_some_and(|words| {
            let mut timed_words = words.iter().filter(|word| word.end_time > word.start_time);
            let Some(first) = timed_words.next() else {
                return false;
            };
            timed_words.any(|word| word.start_time != first.start_time)
        })
    });
    let ranked_format = if format != OnlineLyricFormat::Lrc && !has_word_timing {
        OnlineLyricFormat::Lrc
    } else {
        format
    };
    ranked_format.priority_in(format_order)
}

struct ProviderLyrics {
    result: Result<Option<FetchedLyrics>, AppError>,
    track: TrackContext,
    alternatives: Vec<CatalogTrack>,
}

// A cold catalog search and a lyric fetch can each take twelve seconds. All
// providers, overlays and retries use the same absolute request deadline.
const ONLINE_TIMEOUT: Duration = Duration::from_secs(24);

pub(super) struct FetchContext {
    cache_dir: PathBuf,
    provider_client: reqwest::Client,
    cache_writes: Arc<parking_lot::RwLock<u64>>,
    cache_epoch: u64,
    deadline: tokio::time::Instant,
    pub(super) verification: Verification,
}

impl FetchContext {
    pub(super) fn new(state: &super::AppState, cache_epoch: u64) -> Self {
        Self {
            cache_dir: state.runtime_paths.cache_dir.clone(),
            provider_client: state.network.clients.load_full().provider.clone(),
            cache_writes: state.player_shared.cache_writes.clone(),
            cache_epoch,
            deadline: tokio::time::Instant::now() + ONLINE_TIMEOUT,
            verification: Verification::new(state.online.jobs.clone()),
        }
    }
}

async fn within_deadline<T, F: Future<Output = Result<T, AppError>>>(
    deadline: tokio::time::Instant,
    parent: &Cancellation,
    start: impl FnOnce(Cancellation) -> F,
) -> Result<T, AppError> {
    parent.check()?;
    let timeout = || AppError::Timeout("Online lyric resolution timed out".into());
    if tokio::time::Instant::now() >= deadline {
        return Err(timeout());
    }
    // Ticket holders have independent lifetimes. Dropping this future must
    // also stop their provider jobs, without cancelling the retained winner.
    let child = PeerRequests::default();
    tokio::select! {
        biased;
        _ = parent.cancelled() => Err(AppError::Cancelled),
        _ = tokio::time::sleep_until(deadline) => Err(timeout()),
        result = start(child.0.clone()) => result,
    }
}

async fn fetch_source(
    services: &AppServices,
    source: LyricProvider,
    context: &TrackContext,
    selection: &OnlineSelection,
    request: &FetchContext,
    cancel: Cancellation,
) -> Result<Option<FetchedLyrics>, AppError> {
    let Some(provider) = within_deadline(request.deadline, &cancel, |token| async move {
        match source {
            LyricProvider::Ncm => fetch_ncm(services, context, &selection.format_order, token)
                .await
                .map(Some),
            LyricProvider::Qq | LyricProvider::Kugou => {
                fetch_catalog(services, source, context, &selection.format_order, token).await
            }
        }
    })
    .await?
    else {
        return Ok(None);
    };
    let owner_source = context
        .id
        .is_some_and(|id| LyricProvider::for_track(id) == source);
    let (candidate, mut error) =
        candidate_or_error(provider.result, source, "provider", owner_source)?;
    if owner_source && candidate.as_ref().is_some_and(|value| value.instrumental) {
        return Ok(candidate);
    }
    let overlay = if let Some(mirror) = selection.amll_mirror.as_deref() {
        let result = within_deadline(request.deadline, &cancel, |token| {
            lookup_amll(
                request,
                mirror,
                provider.track.id,
                &provider.track.title,
                provider.track.artist.as_deref(),
                candidate.as_ref().map(|value| &value.lines),
                token,
            )
        })
        .await;
        let (overlay, failed) = candidate_or_error(result, source, "AMLL", false)?;
        if let Some(failed) = failed {
            record_error(&mut error, failed);
        }
        overlay
    } else {
        None
    };
    match choose_format(candidate, overlay, &selection.format_order) {
        Some((mut winner, donor)) => {
            if let Some(donor) = donor {
                winner.lines = request
                    .verification
                    .finish(winner.lines, 0.0, vec![donor.lines], &cancel)
                    .await?;
            }
            winner.alternatives = provider.alternatives;
            Ok(Some(winner))
        }
        None => error.map_or(Ok(None), Err),
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_fallback_candidates(
    services: &AppServices,
    source: LyricProvider,
    context: &TrackContext,
    selection: &OnlineSelection,
    amll: &FetchContext,
    alternatives: Vec<CatalogTrack>,
    baseline_lines: Arc<Vec<LyricLine>>,
    cancel: Cancellation,
) -> Result<Option<FetchedLyrics>, AppError> {
    if context
        .id
        .is_some_and(|id| LyricProvider::for_track(id) == source)
    {
        return Ok(None);
    }
    let title = context.title.trim();
    if title.is_empty() {
        return Ok(None);
    }
    // QQ and Kugou already returned a ranked page. NCM's initial metadata
    // lookup is a different endpoint and only returns the winning track.
    let candidates = if source == LyricProvider::Ncm {
        within_deadline(amll.deadline, &cancel, |token| {
            search_tracks_ranked(
                services,
                source,
                title,
                context.artist.as_deref(),
                context.duration_secs,
                token,
            )
        })
        .await?
        .into_iter()
        .skip(1)
        .take(FALLBACK_CANDIDATE_LIMIT)
        .collect()
    } else {
        alternatives
    };
    let meta = super::matching::MatchMetadata {
        title: Some(title),
        artist: context.artist.as_deref(),
    };
    for found in candidates {
        if tokio::time::Instant::now() >= amll.deadline {
            break;
        }
        cancel.check()?;
        let artist = Some(found.artist_names());
        let found_context = TrackContext {
            id: Some(found.id),
            metadata: Some(found.provider_metadata),
            title: found.title,
            artist,
            duration_secs: found.duration_secs,
        };
        let fetched = fetch_source(
            services,
            source,
            &found_context,
            selection,
            amll,
            cancel.clone(),
        )
        .await;
        let Ok(Some(mut candidate)) = fetched else {
            if let Err(AppError::Cancelled) = fetched {
                return Err(AppError::Cancelled);
            }
            continue;
        };
        if candidate.lines.is_empty() || candidate.instrumental {
            continue;
        }
        if let Some(offset) = amll
            .verification
            .offset(&baseline_lines, &candidate.lines, meta, &cancel)
            .await?
        {
            candidate.lines = amll
                .verification
                .finish(candidate.lines, offset, Vec::new(), &cancel)
                .await?;
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn candidate_or_error(
    result: Result<Option<FetchedLyrics>, AppError>,
    source: LyricProvider,
    stage: &str,
    allow_instrumental: bool,
) -> Result<(Option<FetchedLyrics>, Option<AppError>), AppError> {
    match result {
        Ok(candidate) => Ok((
            candidate.filter(|value| {
                !value.lines.is_empty() || (allow_instrumental && value.instrumental)
            }),
            None,
        )),
        Err(AppError::Cancelled) => Err(AppError::Cancelled),
        Err(error) => {
            log::debug!("{source:?} {stage} lyric lookup failed: {error}");
            Ok((None, Some(error)))
        }
    }
}

async fn fetch_ncm(
    services: &AppServices,
    context: &TrackContext,
    format_order: &[OnlineLyricFormat],
    cancel: Cancellation,
) -> Result<ProviderLyrics, AppError> {
    let mut track = context.clone();
    track.id = track.id.filter(|id| id.ncm().is_some());
    let payload = if let Some(song_id) = track.id {
        services
            .ncm()
            .track_lyrics_with_cancellation(
                ResolveNcmTrackLyricsRequest {
                    song_id,
                    format_order: format_order.to_vec(),
                },
                cancel,
            )?
            .result()
            .await
            .map(Some)
    } else if context.title.trim().is_empty() {
        Ok(None)
    } else {
        services
            .ncm()
            .lyrics_for_metadata(
                context.title.clone(),
                context.artist.clone(),
                None,
                format_order.to_vec(),
                cancel,
            )?
            .result()
            .await
    };
    if let Ok(Some(payload)) = &payload {
        track.id = Some(payload.song_id);
    }
    Ok(ProviderLyrics {
        track,
        result: payload.map(|payload| payload.map(FetchedLyrics::from)),
        alternatives: Vec::new(),
    })
}

async fn fetch_catalog(
    services: &AppServices,
    source: LyricProvider,
    context: &TrackContext,
    format_order: &[OnlineLyricFormat],
    cancel: Cancellation,
) -> Result<Option<ProviderLyrics>, AppError> {
    let (id, track, alternatives) = if let Some(id) = context
        .id
        .filter(|id| LyricProvider::for_track(*id) == source)
    {
        (id, context.clone(), Vec::new())
    } else {
        let title = context.title.trim();
        if title.is_empty() {
            return Ok(None);
        }
        let mut ranked = search_tracks_ranked(
            services,
            source,
            title,
            context.artist.as_deref(),
            context.duration_secs,
            cancel.clone(),
        )
        .await?
        .into_iter();
        let Some(found) = ranked.next() else {
            return Ok(None);
        };
        let artist = Some(found.artist_names());
        (
            found.id,
            TrackContext {
                id: Some(found.id),
                metadata: Some(found.provider_metadata),
                title: found.title,
                artist,
                duration_secs: found.duration_secs,
            },
            ranked.take(FALLBACK_CANDIDATE_LIMIT).collect(),
        )
    };

    let request = crate::application::catalog::CatalogLyricsRequest {
        track_id: id,
        metadata: track.metadata.clone(),
        title: track.title.clone(),
        artist: track.artist.clone(),
        duration_secs: track.duration_secs,
        format_order: format_order.to_vec(),
    };
    let result = services
        .public_catalog()
        .lyrics(request, cancel)?
        .result()
        .await
        .map(|payload| {
            Some(FetchedLyrics {
                lines: payload.lines.into(),
                format: (!payload.instrumental).then_some(payload.format),
                matched_ncm_id: None,
                source: Some(format!(
                    "{}:{}",
                    id.provider(),
                    super::lyric_format_name(payload.format)
                )),
                instrumental: payload.instrumental,
                ..FetchedLyrics::default()
            })
        });
    Ok(Some(ProviderLyrics {
        result,
        track,
        alternatives,
    }))
}

fn choose_format(
    first: Option<FetchedLyrics>,
    second: Option<FetchedLyrics>,
    order: &[OnlineLyricFormat],
) -> Option<(FetchedLyrics, Option<FetchedLyrics>)> {
    match (first, second) {
        (Some(mut first), Some(mut second)) => {
            if candidate_priority(&second, order) < candidate_priority(&first, order) {
                std::mem::swap(&mut first, &mut second);
            }
            Some((first, Some(second)))
        }
        (Some(candidate), None) | (None, Some(candidate)) => Some((candidate, None)),
        (None, None) => None,
    }
}

async fn lookup_amll(
    amll: &FetchContext,
    mirror: &str,
    id: Option<TrackId>,
    title: &str,
    artist: Option<&str>,
    baseline_lines: Option<&Arc<Vec<LyricLine>>>,
    cancel: Cancellation,
) -> Result<Option<FetchedLyrics>, AppError> {
    let mut last_error = None;
    if let Some(id) = id.filter(|id| id.ncm().is_some() || matches!(id, TrackId::Qq(_))) {
        match fetch_amll(amll, mirror, id, cancel.clone()).await {
            Ok(Some(candidate)) => return Ok(Some(candidate)),
            Ok(None) => {}
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(error) => record_error(&mut last_error, error),
        }
    }
    if !title.trim().is_empty() {
        match search_amll_ttml(amll, title, artist, cancel.clone()).await {
            Ok(Some(mut candidate)) => {
                // Metadata-searched TTML is fuzzy; verify against baseline when
                // available (matches SPlayer-Next `resolveTTMLOverlay`).
                if let Some(base) = baseline_lines.filter(|lines| !lines.is_empty()) {
                    let meta = super::matching::MatchMetadata {
                        title: Some(title),
                        artist,
                    };
                    let Some(offset) = amll
                        .verification
                        .offset(base, &candidate.lines, meta, &cancel)
                        .await?
                    else {
                        return Ok(None);
                    };
                    candidate.lines = amll
                        .verification
                        .finish(candidate.lines, offset, Vec::new(), &cancel)
                        .await?;
                }
                return Ok(Some(candidate));
            }
            Ok(None) => {}
            Err(AppError::Cancelled) => return Err(AppError::Cancelled),
            Err(error) => record_error(&mut last_error, error),
        }
    }
    match last_error {
        Some(error) => Err(error),
        None => Ok(None),
    }
}

async fn search_tracks_ranked(
    services: &AppServices,
    source: LyricProvider,
    title: &str,
    artist: Option<&str>,
    duration_secs: Option<f64>,
    cancel: Cancellation,
) -> Result<Vec<crate::application::catalog::CatalogTrack>, AppError> {
    let keywords = match artist.map(str::trim).filter(|value| !value.is_empty()) {
        Some(artist) => format!("{title} {artist}"),
        None => title.to_owned(),
    };
    let provider = match source {
        LyricProvider::Ncm => CatalogProvider::Ncm,
        LyricProvider::Qq => CatalogProvider::Qq,
        LyricProvider::Kugou => CatalogProvider::Kugou,
    };
    let query = CatalogQuery::new(provider, CatalogKind::Track, keywords, 30, 0, None)
        .map_err(|error| AppError::InvalidInput(error.to_string()))?;
    let page = services
        .catalog()
        .search_page(query, None, cancel)?
        .result()
        .await?;
    let mut scored: Vec<(u8, crate::application::catalog::CatalogTrack)> = Vec::new();
    for entry in page.entries {
        let CatalogEntry::Track(track) = entry else {
            continue;
        };
        let Some(score) = candidate_score(&track, title, artist, duration_secs) else {
            continue;
        };
        scored.push((score, track));
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    Ok(scored.into_iter().map(|(_, track)| track).collect())
}

#[derive(Serialize, Deserialize)]
struct RawTtmlEntry {
    fetched_at: u64,
    content: Option<String>,
}

async fn fetch_amll(
    amll: &FetchContext,
    mirror: &str,
    id: TrackId,
    cancel: Cancellation,
) -> Result<Option<FetchedLyrics>, AppError> {
    fetch_amll_at(amll, mirror, id, cancel, &amll_api_url()).await
}

async fn fetch_amll_at(
    amll: &FetchContext,
    mirror: &str,
    id: TrackId,
    cancel: Cancellation,
    api_base: &Url,
) -> Result<Option<FetchedLyrics>, AppError> {
    let platform = match id {
        TrackId::Ncm(_) => "ncm",
        TrackId::Qq(_) => "qq",
        TrackId::Kugou(_) => return Ok(None),
    };
    let native_id = id.local();
    let url = amll_url_at(mirror, platform, &native_id, api_base)?;
    let endpoint = hex::encode(Sha256::digest(url.as_str()));
    let cache_path = amll
        .cache_dir
        .join("online-lyrics")
        .join("amll-ttml")
        .join(format!("{platform}-{native_id}-{endpoint}.json"));
    let source = format!("amll:{platform}:ttml");
    let mut stale_lyrics = None;
    let stale = read_ttml_cache_async(cache_path.clone()).await;
    if let Some((entry, fresh)) = &stale {
        match parse_cached(entry.content.as_deref(), &source, id.ncm()) {
            Ok(cached) if *fresh => return Ok(cached),
            Ok(cached) => stale_lyrics = cached,
            Err(error) => {
                log::debug!(
                    "Ignoring malformed cached AMLL TTML {}: {error}",
                    cache_path.display()
                );
            }
        }
    }

    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        response = amll.provider_client
                    .get(url)
            .header(reqwest::header::USER_AGENT, concat!("Sumi/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(8))
            .send() => response,
    };
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            if let Some(cached) = stale_lyrics {
                return Ok(Some(cached));
            }
            return Err(AppError::Upstream(format!(
                "AMLL TTML request failed: {error}"
            )));
        }
    };
    cancel.check()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    }
    if !response.status().is_success() {
        if let Some(cached) = stale_lyrics {
            return Ok(Some(cached));
        }
        let status = response.status();
        return Err(AppError::Upstream(format!(
            "AMLL TTML returned HTTP {status}"
        )));
    }

    let raw = if mirror.trim().is_empty() {
        let payload: serde_json::Value =
            sumi_provider_http::decode_json(response, "AMLL TTML").await?;
        payload
            .get("data")
            .and_then(|data| data.get("lyrics"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    } else {
        Some(sumi_provider_http::decode_text(response, "AMLL TTML mirror").await?)
    }
    .filter(|content| !content.trim().is_empty());
    let Some(raw) = raw else {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    };
    if raw.len() as u64 > AMLL_MAX_ENTRY_BYTES {
        return Err(AppError::Upstream(
            "AMLL TTML exceeds the lyric size limit".into(),
        ));
    }
    let lines = lyrics::read_lyric_lines_from_source(&raw, "ttml").map_err(AppError::Failed)?;
    lyrics::validate_lyric_lines(&lines).map_err(AppError::Failed)?;
    if lines.is_empty() || lyrics::is_instrumental_placeholder(&lines) {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    }
    write_ttml_cache_async(
        cache_path,
        Some(raw),
        amll.cache_writes.clone(),
        amll.cache_epoch,
    )
    .await;
    Ok(Some(FetchedLyrics {
        lines: lines.into(),
        format: Some(OnlineLyricFormat::Ttml),
        matched_ncm_id: id.ncm(),
        source: Some(source),
        instrumental: false,
        ..FetchedLyrics::default()
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AmllSong {
    id: u64,
    #[serde(default)]
    music_names: Vec<String>,
    #[serde(default)]
    artist_names: Vec<String>,
}

async fn search_amll_ttml(
    amll: &FetchContext,
    title: &str,
    artist: Option<&str>,
    cancel: Cancellation,
) -> Result<Option<FetchedLyrics>, AppError> {
    search_amll_ttml_at(amll, title, artist, cancel, &amll_api_url()).await
}

async fn search_amll_ttml_at(
    amll: &FetchContext,
    title: &str,
    artist: Option<&str>,
    cancel: Cancellation,
    api_base: &Url,
) -> Result<Option<FetchedLyrics>, AppError> {
    if title.trim().is_empty() {
        return Ok(None);
    }
    let cache_path = search_cache_path(&amll.cache_dir, title, artist);
    let mut stale_lyrics = None;
    let stale =
        read_ttml_cache_with_ttl_async(cache_path.clone(), AMLL_SEARCH_TTL, AMLL_NEGATIVE_TTL)
            .await;
    if let Some((entry, fresh)) = &stale {
        match parse_cached(entry.content.as_deref(), "amll:ttml", None) {
            Ok(cached) if *fresh => return Ok(cached),
            Ok(cached) => stale_lyrics = cached,
            Err(error) => {
                log::debug!(
                    "Ignoring malformed cached AMLL search lyric {}: {error}",
                    cache_path.display()
                );
            }
        }
    }
    let mut search_url = api_base.clone();
    search_url
        .path_segments_mut()
        .expect("AMLL API URL is hierarchical")
        .push("search");
    // Keep artist filtering local: AMLL's artistName query requires one exact
    // full string and can omit legitimate multi-singer results.
    search_url
        .query_pairs_mut()
        .append_pair("musicName", title.trim())
        .append_pair("pageSize", "50");
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        response = amll.provider_client
                    .get(search_url)
            .header(reqwest::header::USER_AGENT, concat!("Sumi/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(8))
            .send() => response,
    };
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            if let Some(cached) = stale_lyrics {
                return Ok(Some(cached));
            }
            return Err(AppError::Upstream(format!(
                "AMLL lyric search failed: {error}"
            )));
        }
    };
    cancel.check()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    }
    let payload: serde_json::Value =
        match sumi_provider_http::decode_json(response, "AMLL lyric search").await {
            Ok(payload) => payload,
            Err(error) => {
                if let Some(cached) = stale_lyrics {
                    return Ok(Some(cached));
                }
                return Err(error.into());
            }
        };
    let items = payload
        .get("data")
        .and_then(|data| data.get("items"))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut best: Option<(u8, u64)> = None;
    for item in items {
        let Ok(song) = serde_json::from_value::<AmllSong>(item) else {
            continue;
        };
        if let Some(score) =
            amll_candidate_score(&song.music_names, &song.artist_names, title, artist)
            && best.is_none_or(|(current, _)| score > current)
        {
            best = Some((score, song.id));
        }
    }
    let Some((_, id)) = best else {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    };
    cancel.check()?;
    let mut lyric_url = api_base.clone();
    lyric_url
        .path_segments_mut()
        .expect("AMLL API URL is hierarchical")
        .push("get");
    lyric_url
        .query_pairs_mut()
        .append_pair("id", &id.to_string());
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        response = amll.provider_client
                    .get(lyric_url)
            .header(reqwest::header::USER_AGENT, concat!("Sumi/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(8))
            .send() => response,
    };
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            if let Some(cached) = stale_lyrics {
                return Ok(Some(cached));
            }
            return Err(AppError::Upstream(format!(
                "AMLL lyric fetch failed: {error}"
            )));
        }
    };
    cancel.check()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    }
    let payload: serde_json::Value =
        match sumi_provider_http::decode_json(response, "AMLL lyric").await {
            Ok(payload) => payload,
            Err(error) => {
                if let Some(cached) = stale_lyrics {
                    return Ok(Some(cached));
                }
                return Err(error.into());
            }
        };
    let Some(content) = payload
        .get("data")
        .and_then(|data| data.get("lyrics"))
        .and_then(serde_json::Value::as_str)
        .filter(|text| !text.trim().is_empty())
    else {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    };
    if content.len() as u64 > AMLL_MAX_ENTRY_BYTES {
        return Err(AppError::Upstream(
            "AMLL TTML exceeds the lyric size limit".into(),
        ));
    }
    let lines = lyrics::read_lyric_lines_from_source(content, "ttml").map_err(AppError::Failed)?;
    lyrics::validate_lyric_lines(&lines).map_err(AppError::Failed)?;
    if lines.is_empty() || lyrics::is_instrumental_placeholder(&lines) {
        write_ttml_cache_async(
            cache_path.clone(),
            None,
            amll.cache_writes.clone(),
            amll.cache_epoch,
        )
        .await;
        return Ok(None);
    }
    write_ttml_cache_async(
        cache_path,
        Some(content.to_owned()),
        amll.cache_writes.clone(),
        amll.cache_epoch,
    )
    .await;
    Ok(Some(FetchedLyrics {
        lines: lines.into(),
        format: Some(OnlineLyricFormat::Ttml),
        matched_ncm_id: None,
        source: Some("amll:ttml".into()),
        instrumental: false,
        ..FetchedLyrics::default()
    }))
}

fn search_cache_path(cache_dir: &Path, title: &str, artist: Option<&str>) -> std::path::PathBuf {
    let key = super::cache::metadata_cache_hash(
        &normalize(title),
        &normalize(artist.unwrap_or_default()),
    );
    cache_dir
        .join("online-lyrics")
        .join("amll-ttml")
        .join(format!("search-{key}.json"))
}

fn parse_cached(
    content: Option<&str>,
    source: &str,
    matched_ncm_id: Option<u64>,
) -> Result<Option<FetchedLyrics>, AppError> {
    let Some(content) = content else {
        return Ok(None);
    };
    let lines = lyrics::read_lyric_lines_from_source(content, "ttml").map_err(AppError::Failed)?;
    lyrics::validate_lyric_lines(&lines).map_err(AppError::Failed)?;
    if lines.is_empty() || lyrics::is_instrumental_placeholder(&lines) {
        return Ok(None);
    }
    Ok(Some(FetchedLyrics {
        lines: lines.into(),
        format: Some(OnlineLyricFormat::Ttml),
        matched_ncm_id,
        source: Some(source.into()),
        instrumental: false,
        ..FetchedLyrics::default()
    }))
}

fn amll_api_url() -> Url {
    Url::parse(AMLL_API).expect("static AMLL API URL is valid")
}

#[cfg(test)]
fn amll_url(mirror: &str, platform: &str, id: &str) -> Result<Url, AppError> {
    amll_url_at(mirror, platform, id, &amll_api_url())
}

fn amll_url_at(mirror: &str, platform: &str, id: &str, api_base: &Url) -> Result<Url, AppError> {
    if mirror.trim().is_empty() {
        let mut url = api_base.clone();
        url.path_segments_mut()
            .expect("AMLL API URL is hierarchical")
            .push("get");
        let query = if platform == "ncm" {
            "ncmMusicId"
        } else {
            "qqMusicId"
        };
        url.query_pairs_mut().append_pair(query, id);
        return Ok(url);
    }
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(AppError::InvalidInput(
            "AMLL track ID contains unsupported characters".into(),
        ));
    }
    let template = mirror.trim();
    let options = LyricResolutionOptions {
        amll_db_server: template.to_owned(),
        ..LyricResolutionOptions::default()
    };
    options
        .validate_amll_server()
        .map_err(AppError::InvalidInput)?;
    let expanded = template
        .replace(
            "%p",
            if platform == "ncm" {
                "ncm-lyrics"
            } else {
                "qq-lyrics"
            },
        )
        .replace("%s", id);
    let url = Url::parse(&expanded).map_err(|error| AppError::InvalidInput(error.to_string()))?;
    crate::http_policy::validate_public_url(&url).map_err(AppError::InvalidInput)?;
    Ok(url)
}

fn read_ttml_cache(path: &Path) -> Option<(RawTtmlEntry, bool)> {
    read_ttml_cache_with_ttl(path, AMLL_POSITIVE_TTL, AMLL_NEGATIVE_TTL)
}

fn read_ttml_cache_with_ttl(
    path: &Path,
    positive_ttl: u64,
    negative_ttl: u64,
) -> Option<(RawTtmlEntry, bool)> {
    if std::fs::metadata(path).ok()?.len() > AMLL_MAX_ENTRY_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let entry: RawTtmlEntry = serde_json::from_slice(&bytes).ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    if entry.fetched_at > now {
        return None;
    }
    let ttl = if entry.content.is_some() {
        positive_ttl
    } else {
        negative_ttl
    };
    let fresh = now - entry.fetched_at < ttl;
    Some((entry, fresh))
}

async fn read_ttml_cache_async(path: PathBuf) -> Option<(RawTtmlEntry, bool)> {
    match tokio::task::spawn_blocking(move || read_ttml_cache(&path)).await {
        Ok(entry) => entry,
        Err(error) => {
            log::debug!("AMLL TTML cache read worker failed: {error}");
            None
        }
    }
}

async fn read_ttml_cache_with_ttl_async(
    path: PathBuf,
    positive_ttl: u64,
    negative_ttl: u64,
) -> Option<(RawTtmlEntry, bool)> {
    match tokio::task::spawn_blocking(move || {
        read_ttml_cache_with_ttl(&path, positive_ttl, negative_ttl)
    })
    .await
    {
        Ok(entry) => entry,
        Err(error) => {
            log::debug!("AMLL search cache read worker failed: {error}");
            None
        }
    }
}

fn write_ttml_cache(
    path: &Path,
    content: Option<String>,
    cache_writes: &parking_lot::RwLock<u64>,
    cache_epoch: u64,
) {
    let Some(writer) = cache_writes.try_read() else {
        return;
    };
    if *writer != cache_epoch {
        return;
    }
    let Some(parent) = path.parent() else { return };
    let Ok(fetched_at) = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
    else {
        return;
    };
    let Ok(bytes) = serde_json::to_vec(&RawTtmlEntry {
        fetched_at,
        content,
    }) else {
        return;
    };
    if bytes.len() as u64 > AMLL_MAX_ENTRY_BYTES || std::fs::create_dir_all(parent).is_err() {
        return;
    }
    if let Err(error) = crate::atomic_file::write(path, &bytes) {
        log::debug!("Could not persist AMLL TTML cache: {error}");
    } else {
        prune_ttml_cache(parent, path);
    }
}

async fn write_ttml_cache_async(
    path: PathBuf,
    content: Option<String>,
    cache_writes: Arc<parking_lot::RwLock<u64>>,
    cache_epoch: u64,
) {
    if let Err(error) = tokio::task::spawn_blocking(move || {
        write_ttml_cache(&path, content, &cache_writes, cache_epoch)
    })
    .await
    {
        log::debug!("AMLL TTML cache write worker failed: {error}");
    }
}

fn prune_ttml_cache(directory: &Path, current: &Path) {
    prune_ttml_cache_with_limits(
        directory,
        current,
        AMLL_MAX_CACHE_ENTRIES,
        AMLL_MAX_CACHE_BYTES,
    );
}

fn prune_ttml_cache_with_limits(
    directory: &Path,
    current: &Path,
    max_entries: usize,
    max_bytes: u64,
) {
    static PRUNE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_guard) = PRUNE_LOCK.lock() else {
        return;
    };
    prune_ttml_cache_with_limits_and_remove(directory, current, max_entries, max_bytes, |path| {
        std::fs::remove_file(path)
    });
}

fn prune_ttml_cache_with_limits_and_remove(
    directory: &Path,
    current: &Path,
    max_entries: usize,
    max_bytes: u64,
    mut remove: impl FnMut(&Path) -> std::io::Result<()>,
) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            if !file_type.is_file() || entry.path().extension().is_none_or(|ext| ext != "json") {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            Some((
                entry.path(),
                metadata.len(),
                metadata.modified().unwrap_or(std::time::UNIX_EPOCH),
            ))
        })
        .collect();
    files.sort_by_key(|(path, _, modified)| (*modified, path == current));
    let mut total_bytes: u64 = files.iter().map(|(_, size, _)| *size).sum();
    let mut remaining_entries = files.len();
    while remaining_entries > max_entries || total_bytes > max_bytes {
        let Some(index) = files
            .iter()
            .position(|(path, _, _)| path.as_path() != current)
        else {
            break;
        };
        let (path, size, _) = files.remove(index);
        match remove(&path) {
            Ok(()) => {
                remaining_entries = remaining_entries.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(size);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Another writer/pruner already removed this snapshot entry.
                remaining_entries = remaining_entries.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(size);
            }
            Err(error) => {
                log::debug!(
                    "Could not evict AMLL TTML cache {}: {error}",
                    path.display()
                );
                // Keep the remaining cache intact instead of deleting newer
                // entries to compensate for one file that could not be removed.
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::lyrics::LyricLine;

    #[tokio::test]
    async fn expired_resolution_skips_new_requests_and_drops_cancel_existing_tickets() {
        let parent = Cancellation::default();
        let now = tokio::time::Instant::now();
        let expired = within_deadline(now, &parent, |_| async { panic!("late provider") }).await;
        assert!(matches!(expired, Err::<(), _>(AppError::Timeout(_))));

        let (send, started) = tokio::sync::oneshot::channel();
        let mut pending = Box::pin(within_deadline(
            now + ONLINE_TIMEOUT,
            &parent,
            |child| async move {
                send.send(child).ok().unwrap();
                std::future::pending::<Result<(), AppError>>().await
            },
        ));
        let child = tokio::select! { token = started => token.unwrap(), _ = &mut pending => panic!("provider exited") };
        assert!(!child.is_cancelled());
        drop(pending);
        assert!(child.is_cancelled());
        assert!(!parent.is_cancelled());
    }

    #[test]
    fn empty_peer_does_not_hide_an_upstream_failure() {
        let mut last_error = None;
        record_error(&mut last_error, AppError::Upstream("offline".into()));
        record_error(&mut last_error, AppError::NotFound("no lyrics".into()));
        assert!(matches!(last_error, Some(AppError::Upstream(_))));
    }

    #[tokio::test]
    async fn automatic_upgrade_verifies_and_shifts_once_against_the_local_snapshot() {
        let local = super::super::CurrentLyrics {
            format: crate::application::lyrics::LyricFormat::Lrc,
            lyrics: multi_verse_lines("line", 0.0).into(),
            source: Some("sidecar".into()),
        };
        let result = resolve_verified_online(
            Verification::test(),
            &[LyricProvider::Ncm],
            Some(LyricProvider::Ncm),
            &OnlineLyricFormat::DEFAULT_ORDER,
            Some(&local),
            Default::default(),
            false,
            Cancellation::default(),
            |_, _| {
                Box::pin(async {
                    Ok(Some(FetchedLyrics {
                        format: Some(OnlineLyricFormat::Yrc),
                        lines: word_timed_lines(multi_verse_lines("line", 3.0)).into(),
                        ..Default::default()
                    }))
                })
            },
            |_, _, _, _| Box::pin(async { panic!("unexpected fallback") }),
            |_| panic!("local baseline is already published"),
        )
        .await
        .unwrap();
        assert!(result.verified_against_local);
        assert_eq!(result.lines[0].time, local.lyrics[0].time);
    }

    #[test]
    fn ncm_identity_retains_metadata_for_other_provider_candidates() {
        let context = TrackContext::from(OnlineLyricKey::Track {
            id: TrackId::Ncm(42),
            metadata: Some(ProviderTrackMetadata::for_track(TrackId::Ncm(42))),
            title: "Midnight Walk".into(),
            artist: Some("Visual Study".into()),
            duration_secs: Some(180),
        });
        assert_eq!(context.id, Some(TrackId::Ncm(42)));
        assert_eq!(context.duration_secs, Some(180.));
        for id in [
            TrackId::Qq(*b"001qvvgF38HVc4"),
            TrackId::from_parts("kugou", "0123456789abcdef0123456789abcdef").unwrap(),
        ] {
            let mut candidate = crate::application::catalog::CatalogTrack {
                id,
                title: "Midnight Walk".into(),
                artists: vec![crate::application::catalog::CollectionReference {
                    id: None,
                    name: "Visual Study".into(),
                }],
                album: None,
                artwork_url: None,
                duration_secs: Some(181.),
                quality_label: None,
                provider_metadata: ProviderTrackMetadata::for_track(id),
                ncm: None,
            };
            assert!(
                candidate_score(
                    &candidate,
                    &context.title,
                    context.artist.as_deref(),
                    context.duration_secs
                )
                .is_some()
            );
            candidate.duration_secs = Some(240.);
            assert!(
                candidate_score(
                    &candidate,
                    &context.title,
                    context.artist.as_deref(),
                    context.duration_secs
                )
                .is_none()
            );
        }
    }

    #[test]
    fn candidate_match_requires_a_title_and_artist_or_close_duration() {
        let track = crate::application::catalog::CatalogTrack {
            id: TrackId::Qq(*b"001qvvgF38HVc4"),
            title: "Midnight Walk".into(),
            artists: vec![crate::application::catalog::CollectionReference {
                id: None,
                name: "Visual Study".into(),
            }],
            album: None,
            artwork_url: None,
            duration_secs: Some(180.),
            quality_label: None,
            provider_metadata: ProviderTrackMetadata::default(),
            ncm: None,
        };
        assert!(candidate_score(&track, "Midnight Walk", Some("Visual Study"), None).is_some());
        assert!(candidate_score(&track, "Midnight Walk", None, Some(181.)).is_some());
        assert!(candidate_score(&track, "Midnight Walk", None, None).is_none());
        assert!(
            candidate_score(&track, "Different Song", Some("Visual Study"), Some(180.)).is_none()
        );
    }

    #[test]
    fn format_order_selects_between_provider_and_amll_candidates() {
        let word_timed_fixture = || word_timed_lines(vec![fixture_line("first lyric word")]);
        let provider = FetchedLyrics {
            lines: word_timed_fixture().into(),
            format: Some(OnlineLyricFormat::Qrc),
            source: Some("qq:qrc".into()),
            ..FetchedLyrics::default()
        };
        let amll = FetchedLyrics {
            lines: word_timed_fixture().into(),
            format: Some(OnlineLyricFormat::Ttml),
            source: Some("amll:ttml".into()),
            ..FetchedLyrics::default()
        };
        assert_eq!(
            choose_format(
                Some(provider.clone()),
                Some(amll.clone()),
                &[OnlineLyricFormat::Qrc, OnlineLyricFormat::Ttml],
            )
            .unwrap()
            .0
            .source
            .as_deref(),
            Some("qq:qrc")
        );
        assert_eq!(
            choose_format(
                Some(provider),
                Some(amll),
                &[OnlineLyricFormat::Ttml, OnlineLyricFormat::Qrc],
            )
            .unwrap()
            .0
            .source
            .as_deref(),
            Some("amll:ttml")
        );
    }

    #[test]
    fn smart_selection_filters_each_candidate_against_the_baseline_before_ranking() {
        let matching_lyrics = || {
            vec![
                fixture_line("same matching first verse"),
                fixture_line("same matching second verse"),
                fixture_line("same matching final verse"),
            ]
        };
        let baseline = super::super::CurrentLyrics {
            format: crate::application::assets::LyricFormat::Lrc,
            lyrics: matching_lyrics().into(),
            source: Some("local".into()),
        };
        let candidates = vec![
            FetchedLyrics {
                lines: vec![
                    fixture_line("different unrelated first verse"),
                    fixture_line("different unrelated second verse"),
                    fixture_line("different unrelated final verse"),
                ]
                .into(),
                format: Some(OnlineLyricFormat::Ttml),
                source: Some("ncm:ttml".into()),
                ..FetchedLyrics::default()
            },
            FetchedLyrics {
                lines: word_timed_lines(matching_lyrics()).into(),
                format: Some(OnlineLyricFormat::Qrc),
                source: Some("qq:qrc".into()),
                ..FetchedLyrics::default()
            },
        ];

        let selected = select_best_candidate(
            candidates,
            &[
                OnlineLyricFormat::Ttml,
                OnlineLyricFormat::Qrc,
                OnlineLyricFormat::Lrc,
            ],
            Some(&baseline),
        )
        .unwrap();
        assert_eq!(selected.source.as_deref(), Some("qq:qrc"));
    }

    #[tokio::test]
    async fn smart_auto_source_fetch_starts_all_providers_before_selecting_best_format() {
        use std::sync::Arc;

        let barrier = Arc::new(tokio::sync::Barrier::new(3));
        let candidates = fetch_in_parallel(
            &[LyricProvider::Ncm, LyricProvider::Qq, LyricProvider::Kugou],
            &[
                OnlineLyricFormat::Ttml,
                OnlineLyricFormat::Qrc,
                OnlineLyricFormat::Lrc,
            ],
            None,
            Cancellation::default(),
            {
                let barrier = Arc::clone(&barrier);
                move |provider, _| {
                    let barrier = Arc::clone(&barrier);
                    Box::pin(async move {
                        barrier.wait().await;
                        let (format, source) = match provider {
                            LyricProvider::Ncm => (OnlineLyricFormat::Ttml, "ncm:ttml"),
                            LyricProvider::Qq => (OnlineLyricFormat::Qrc, "qq:qrc"),
                            LyricProvider::Kugou => (OnlineLyricFormat::Lrc, "kugou:lrc"),
                        };
                        Ok(Some(FetchedLyrics {
                            lines: vec![fixture_line("parallel candidate")].into(),
                            format: Some(format),
                            source: Some(source.into()),
                            ..FetchedLyrics::default()
                        }))
                    })
                }
            },
        );

        let selected = tokio::time::timeout(Duration::from_secs(2), candidates)
            .await
            .expect("all source futures should make progress concurrently")
            .unwrap();
        assert_eq!(selected.source.as_deref(), Some("ncm:ttml"));
    }

    #[tokio::test]
    async fn source_resolution_follows_configured_order_and_stops_on_first_match() {
        use std::sync::{Arc, Mutex};

        let calls = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&calls);
        let candidate = fetch_in_source_order(
            &[LyricProvider::Qq, LyricProvider::Ncm, LyricProvider::Kugou],
            Cancellation::default(),
            move |provider, _| {
                let observed = Arc::clone(&observed);
                Box::pin(async move {
                    observed.lock().unwrap().push(provider);
                    match provider {
                        LyricProvider::Qq => Err(AppError::Upstream("fixture outage".into())),
                        LyricProvider::Ncm => Ok(Some(FetchedLyrics {
                            lines: vec![fixture_line("NCM candidate")].into(),
                            source: Some("ncm:lrc".into()),
                            ..FetchedLyrics::default()
                        })),
                        LyricProvider::Kugou => panic!("resolver continued after a match"),
                    }
                })
            },
        )
        .await
        .unwrap();

        assert_eq!(candidate.source.as_deref(), Some("ncm:lrc"));
        assert_eq!(
            *calls.lock().unwrap(),
            [LyricProvider::Qq, LyricProvider::Ncm]
        );
    }

    #[tokio::test]
    async fn amll_id_lookup_parses_background_and_reuses_bounded_cache() {
        let cache_dir = test_cache_dir();
        let cache_writes = Arc::new(parking_lot::RwLock::new(0));
        let body = serde_json::json!({ "data": { "lyrics": FIXTURE_TTML } }).to_string();
        let (api_base, server) = mock_amll_api(vec![body]).await;
        let id = TrackId::Ncm(12345);
        let client = reqwest::Client::new();
        let amll = test_amll_context(&cache_dir, client.clone(), cache_writes.clone());

        let first = fetch_amll_at(&amll, "", id, Cancellation::default(), &api_base)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.source.as_deref(), Some("amll:ncm:ttml"));
        assert_eq!(first.format, Some(OnlineLyricFormat::Ttml));
        assert_eq!(first.matched_ncm_id, Some(12345));
        assert_eq!(first.lines[0].text, "AMLL fixture");
        assert_eq!(first.lines[0].background[0].text, "echo");

        let cached = fetch_amll_at(&amll, "", id, Cancellation::default(), &api_base)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cached.lines, first.lines);
        assert_eq!(cached.source, first.source);
        assert_eq!(cached.matched_ncm_id, first.matched_ncm_id);

        let alternate_body = serde_json::json!({
            "data": { "lyrics": FIXTURE_TTML.replace("AMLL fixture", "Alternate source") }
        })
        .to_string();
        let (alternate_api, alternate_server) = mock_amll_api(vec![alternate_body]).await;
        let alternate_amll =
            test_amll_context(&cache_dir, reqwest::Client::new(), cache_writes.clone());
        let alternate = fetch_amll_at(
            &alternate_amll,
            "",
            id,
            Cancellation::default(),
            &alternate_api,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(alternate.lines[0].text, "Alternate source");
        assert_eq!(alternate_server.await.unwrap().len(), 1);

        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0].starts_with("GET /v1/lyrics/get?"),
            "{}",
            requests[0]
        );
        assert!(requests[0].contains("ncmMusicId=12345"), "{}", requests[0]);
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[tokio::test]
    async fn malformed_fresh_ttml_cache_is_refetched_instead_of_poisoning_the_track() {
        let cache_dir = test_cache_dir();
        let cache_writes = Arc::new(parking_lot::RwLock::new(0));
        let id = TrackId::Ncm(9876);
        let response_body = serde_json::json!({ "data": { "lyrics": FIXTURE_TTML } }).to_string();
        let (api_base, server) = mock_amll_api(vec![response_body]).await;
        let client = reqwest::Client::new();
        let amll = test_amll_context(&cache_dir, client, cache_writes.clone());
        let url = amll_url_at("", "ncm", "9876", &api_base).unwrap();
        let endpoint = hex::encode(Sha256::digest(url.as_str()));
        let cache_path = cache_dir
            .join("online-lyrics/amll-ttml")
            .join(format!("ncm-9876-{endpoint}.json"));
        std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        let fetched_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        crate::atomic_file::write(
            &cache_path,
            &serde_json::to_vec(&RawTtmlEntry {
                fetched_at,
                content: Some("<tt><broken".into()),
            })
            .unwrap(),
        )
        .unwrap();

        let result = fetch_amll_at(&amll, "", id, Cancellation::default(), &api_base)
            .await
            .unwrap()
            .unwrap();

        assert_eq!(result.lines[0].text, "AMLL fixture");
        assert_eq!(server.await.unwrap().len(), 1);
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[tokio::test]
    async fn amll_metadata_search_requires_title_and_artist_then_fetches_best_ttml() {
        let cache_dir = test_cache_dir();
        let cache_writes = Arc::new(parking_lot::RwLock::new(0));
        let search = serde_json::json!({
            "data": { "items": [
                { "id": 100, "musicNames": ["Midnight Walk"], "artistNames": ["Wrong Artist"] },
                { "id": 200, "musicNames": ["Midnight Walk"], "artistNames": ["Visual Study"] }
            ] }
        })
        .to_string();
        let get = serde_json::json!({ "data": { "lyrics": FIXTURE_TTML } }).to_string();
        let (api_base, server) = mock_amll_api(vec![search, get]).await;
        let client = reqwest::Client::new();
        let amll = test_amll_context(&cache_dir, client, cache_writes.clone());

        let result = search_amll_ttml_at(
            &amll,
            "Midnight Walk",
            Some("Visual Study / Tide Echo"),
            Cancellation::default(),
            &api_base,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result.source.as_deref(), Some("amll:ttml"));
        assert_eq!(result.lines[0].text, "AMLL fixture");

        let cached = search_amll_ttml_at(
            &amll,
            "Midnight Walk",
            Some("Visual Study / Tide Echo"),
            Cancellation::default(),
            &api_base,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(cached.lines, result.lines);
        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("/search?"), "{}", requests[0]);
        assert!(
            requests[0].contains("musicName=Midnight+Walk"),
            "{}",
            requests[0]
        );
        assert!(requests[1].contains("/get?id=200"), "{}", requests[1]);
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[tokio::test]
    async fn malformed_fresh_search_cache_is_refetched_instead_of_poisoning_metadata() {
        let cache_dir = test_cache_dir();
        let cache_writes = Arc::new(parking_lot::RwLock::new(0));
        let search = serde_json::json!({
            "data": { "items": [
                { "id": 200, "musicNames": ["Midnight Walk"], "artistNames": ["Visual Study"] }
            ] }
        })
        .to_string();
        let get = serde_json::json!({ "data": { "lyrics": FIXTURE_TTML } }).to_string();
        let (api_base, server) = mock_amll_api(vec![search, get]).await;
        let client = reqwest::Client::new();
        let amll = test_amll_context(&cache_dir, client, cache_writes.clone());
        let cache_path = search_cache_path(&cache_dir, "Midnight Walk", Some("Visual Study"));
        std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        let fetched_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        crate::atomic_file::write(
            &cache_path,
            &serde_json::to_vec(&RawTtmlEntry {
                fetched_at,
                content: Some("<tt><broken".into()),
            })
            .unwrap(),
        )
        .unwrap();

        let result = search_amll_ttml_at(
            &amll,
            "Midnight Walk",
            Some("Visual Study"),
            Cancellation::default(),
            &api_base,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(result.lines[0].text, "AMLL fixture");
        assert_eq!(server.await.unwrap().len(), 2);
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    const FIXTURE_TTML: &str = r#"<tt xmlns:ttm="urn:ttm"><head><ttm:agent xml:id="lead"/></head><body><p begin="1s" end="3s" ttm:agent="lead"><span begin="1s" end="2s">AMLL fixture</span><span role="x-bg" begin="2s" end="3s"><span begin="2s" end="3s">echo</span></span><span role="x-translation">fixture translation</span></p></body></tt>"#;

    fn fixture_line(text: &str) -> LyricLine {
        LyricLine {
            time: 0.,
            end_time: Some(1.),
            text: text.into(),
            translated: None,
            roman: None,
            words: None,
            speaker: None,
            background: Vec::new(),
        }
    }

    fn word_timed_lines(mut lines: Vec<LyricLine>) -> Vec<LyricLine> {
        for line in &mut lines {
            let words = line.text.split_whitespace().collect::<Vec<_>>();
            if words.len() < 2 {
                continue;
            }
            line.words = Some(
                words
                    .into_iter()
                    .enumerate()
                    .map(|(index, text)| {
                        let start_time = line.time + index as f64 * 0.05;
                        crate::application::lyrics::LyricWord {
                            text: text.to_owned(),
                            start_time,
                            end_time: start_time + 0.05,
                            roman: None,
                            ruby: None,
                        }
                    })
                    .collect(),
            );
        }
        lines
    }

    fn test_cache_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("sumi-amll-{}", rand::random::<u64>()))
    }

    fn test_amll_context(
        cache_dir: &Path,
        provider_client: reqwest::Client,
        cache_writes: Arc<parking_lot::RwLock<u64>>,
    ) -> FetchContext {
        FetchContext {
            cache_dir: cache_dir.to_path_buf(),
            provider_client,
            cache_writes,
            cache_epoch: 0,
            deadline: tokio::time::Instant::now() + ONLINE_TIMEOUT,
            verification: Verification::test(),
        }
    }

    #[test]
    fn ttml_cache_writer_skips_writes_while_cache_clear_holds_exclusive_lock() {
        let cache_dir = test_cache_dir();
        let path = cache_dir.join("online-lyrics/amll-ttml/fixture.json");
        let cache_writes = parking_lot::RwLock::new(0);
        let clear = cache_writes.write();
        write_ttml_cache(&path, Some(FIXTURE_TTML.to_owned()), &cache_writes, 0);
        assert!(!path.exists());
        drop(clear);

        write_ttml_cache(&path, Some(FIXTURE_TTML.to_owned()), &cache_writes, 0);
        assert!(path.is_file());
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[test]
    fn ttml_cache_writer_rejects_an_in_flight_result_after_clear() {
        let cache_dir = test_cache_dir();
        let path = cache_dir.join("online-lyrics/amll-ttml/fixture.json");
        let cache_writes = parking_lot::RwLock::new(1);

        write_ttml_cache(&path, Some(FIXTURE_TTML.to_owned()), &cache_writes, 0);
        assert!(!path.exists());

        write_ttml_cache(&path, Some(FIXTURE_TTML.to_owned()), &cache_writes, 1);
        assert!(path.is_file());
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[test]
    fn cache_pruning_enforces_entry_and_byte_limits_without_evicting_current() {
        let cache_dir = test_cache_dir();
        std::fs::create_dir_all(&cache_dir).unwrap();
        let mut current = None;
        for index in 0..5 {
            let path = cache_dir.join(format!("{index}.json"));
            std::fs::write(&path, [index as u8; 16]).unwrap();
            if index == 4 {
                current = Some(path);
            }
        }
        let current = current.unwrap();

        prune_ttml_cache_with_limits(&cache_dir, &current, 3, 48);

        let files = std::fs::read_dir(&cache_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 3);
        assert!(current.exists());
        assert!(
            files
                .iter()
                .map(|entry| entry.metadata().unwrap().len())
                .sum::<u64>()
                <= 48
        );
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[test]
    fn cache_pruning_stops_after_delete_failure_and_keeps_current_and_newer_entries() {
        let cache_dir = test_cache_dir();
        std::fs::create_dir_all(&cache_dir).unwrap();
        let mut paths = Vec::new();
        for index in 0..4 {
            let path = cache_dir.join(format!("{index}.json"));
            std::fs::write(&path, [index as u8; 16]).unwrap();
            paths.push(path);
        }
        let current = paths.last().unwrap().clone();
        let mut removals = 0;

        prune_ttml_cache_with_limits_and_remove(&cache_dir, &current, 1, 16, |_| {
            removals += 1;
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "fixture delete failure",
            ))
        });

        assert_eq!(removals, 1, "a failed eviction must stop the pruning pass");
        assert!(paths.iter().all(|path| path.is_file()));
        assert!(current.is_file());
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[test]
    fn cache_pruning_counts_a_stale_not_found_snapshot_without_panicking() {
        let cache_dir = test_cache_dir();
        std::fs::create_dir_all(&cache_dir).unwrap();
        let mut current = None;
        for index in 0..5 {
            let path = cache_dir.join(format!("{index}.json"));
            std::fs::write(&path, [index as u8; 16]).unwrap();
            if index == 4 {
                current = Some(path);
            }
        }
        let current = current.unwrap();
        let mut first = true;

        prune_ttml_cache_with_limits_and_remove(&cache_dir, &current, 3, 48, |path| {
            if first {
                first = false;
                std::fs::remove_file(path)?;
                return Err(std::io::ErrorKind::NotFound.into());
            }
            std::fs::remove_file(path)
        });

        let files = std::fs::read_dir(&cache_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 3);
        assert!(current.exists());
        assert!(
            files
                .iter()
                .map(|entry| entry.metadata().unwrap().len())
                .sum::<u64>()
                <= 48
        );
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    async fn mock_amll_api(responses: Vec<String>) -> (Url, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut requests = Vec::with_capacity(responses.len());
            for body in responses {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut request = String::new();
                socket.read_line(&mut request).await.unwrap();
                let request_line = request.trim().to_owned();
                loop {
                    request.clear();
                    if socket.read_line(&mut request).await.unwrap() == 0 || request == "\r\n" {
                        break;
                    }
                }
                requests.push(request_line);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
            requests
        });
        (
            Url::parse(&format!("http://{address}/v1/lyrics")).unwrap(),
            server,
        )
    }

    #[test]
    fn amll_id_and_search_cache_ttls_are_distinct_and_bounded() {
        let cache_dir = test_cache_dir();
        let path = cache_dir.join("online-lyrics/amll-ttml/search-fixture.json");
        let old = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - 2 * 60 * 60;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::to_vec(&RawTtmlEntry {
                fetched_at: old,
                content: Some(FIXTURE_TTML.into()),
            })
            .unwrap(),
        )
        .unwrap();

        assert!(
            read_ttml_cache_with_ttl(&path, AMLL_SEARCH_TTL, AMLL_NEGATIVE_TTL)
                .is_some_and(|(_, fresh)| !fresh)
        );
        assert!(read_ttml_cache(&path).is_some_and(|(_, fresh)| fresh));
        std::fs::remove_dir_all(cache_dir).unwrap();
    }

    #[test]
    fn mirror_templates_are_restricted_and_map_provider_paths() {
        assert_eq!(
            amll_url("https://mirror.example/%p/%s.ttml", "ncm", "12345")
                .unwrap()
                .as_str(),
            "https://mirror.example/ncm-lyrics/12345.ttml"
        );
        assert!(amll_url("file:///tmp/%s.ttml", "ncm", "12345").is_err());
        assert!(amll_url("https://mirror.example/no-id.ttml", "ncm", "12345").is_err());
        assert!(amll_url("https://mirror.example/%s/%s.ttml", "ncm", "12345").is_err());
        assert!(amll_url("https://mirror.example/%x/%s.ttml", "ncm", "12345").is_err());
    }

    #[test]
    fn choose_format_prefers_word_timed_ttml_over_line_only_yrc() {
        let line_only_yrc = FetchedLyrics {
            lines: vec![LyricLine {
                time: 1.0,
                end_time: Some(3.0),
                text: "Hello world".into(),
                translated: None,
                roman: None,
                words: None,
                speaker: None,
                background: Vec::new(),
            }]
            .into(),
            format: Some(OnlineLyricFormat::Yrc),
            matched_ncm_id: None,
            source: Some("ncm:yrc".into()),
            instrumental: false,
            ..FetchedLyrics::default()
        };
        let word_timed_ttml = FetchedLyrics {
            lines: vec![LyricLine {
                time: 1.0,
                end_time: Some(3.0),
                text: "Hello world".into(),
                translated: None,
                roman: None,
                words: Some(vec![
                    crate::application::lyrics::LyricWord {
                        text: "Hello ".into(),
                        start_time: 1.0,
                        end_time: 1.8,
                        roman: None,
                        ruby: None,
                    },
                    crate::application::lyrics::LyricWord {
                        text: "world".into(),
                        start_time: 1.8,
                        end_time: 3.0,
                        roman: None,
                        ruby: None,
                    },
                ]),
                speaker: None,
                background: Vec::new(),
            }]
            .into(),
            format: Some(OnlineLyricFormat::Ttml),
            matched_ncm_id: None,
            source: Some("amll:ttml".into()),
            instrumental: false,
            ..FetchedLyrics::default()
        };
        let order = [
            OnlineLyricFormat::Yrc,
            OnlineLyricFormat::Ttml,
            OnlineLyricFormat::Lrc,
        ];
        let (winner, _) =
            choose_format(Some(line_only_yrc), Some(word_timed_ttml), &order).unwrap();
        assert_eq!(winner.format, Some(OnlineLyricFormat::Ttml));
    }

    #[test]
    fn select_best_candidate_preserves_owner_translation_when_krc_lacks_it() {
        let ncm_lrc = FetchedLyrics {
            lines: vec![
                LyricLine {
                    time: 10.0,
                    end_time: Some(13.0),
                    text: "忙しく時は過ぎて".into(),
                    translated: Some("时光匆匆而过".into()),
                    roman: Some("isogashiku".into()),
                    words: None,
                    speaker: None,
                    background: Vec::new(),
                },
                LyricLine {
                    time: 15.0,
                    end_time: Some(18.0),
                    text: "またひとつ大きくなって".into(),
                    translated: Some("年纪又大了一岁".into()),
                    roman: Some("mata hitotsu".into()),
                    words: None,
                    speaker: None,
                    background: Vec::new(),
                },
            ]
            .into(),
            format: Some(OnlineLyricFormat::Lrc),
            matched_ncm_id: Some(1311345874),
            source: Some("ncm:lrc".into()),
            instrumental: false,
            ..FetchedLyrics::default()
        };
        let kugou_krc = FetchedLyrics {
            lines: vec![
                LyricLine {
                    time: 10.7,
                    end_time: Some(13.7),
                    text: "忙しく時は過ぎて".into(),
                    translated: None,
                    roman: None,
                    words: Some(vec![
                        crate::application::lyrics::LyricWord {
                            text: "忙しく".into(),
                            start_time: 10.7,
                            end_time: 11.7,
                            roman: None,
                            ruby: None,
                        },
                        crate::application::lyrics::LyricWord {
                            text: "時は過ぎて".into(),
                            start_time: 11.7,
                            end_time: 13.7,
                            roman: None,
                            ruby: None,
                        },
                    ]),
                    speaker: None,
                    background: Vec::new(),
                },
                LyricLine {
                    time: 15.7,
                    end_time: Some(18.7),
                    text: "またひとつ大きくなって".into(),
                    translated: None,
                    roman: None,
                    words: Some(vec![
                        crate::application::lyrics::LyricWord {
                            text: "またひとつ".into(),
                            start_time: 15.7,
                            end_time: 17.0,
                            roman: None,
                            ruby: None,
                        },
                        crate::application::lyrics::LyricWord {
                            text: "大きくなって".into(),
                            start_time: 17.0,
                            end_time: 18.7,
                            roman: None,
                            ruby: None,
                        },
                    ]),
                    speaker: None,
                    background: Vec::new(),
                },
            ]
            .into(),
            format: Some(OnlineLyricFormat::Krc),
            matched_ncm_id: None,
            source: Some("kugou:krc".into()),
            instrumental: false,
            ..FetchedLyrics::default()
        };

        let winner = select_best_candidate(
            vec![ncm_lrc, kugou_krc],
            &OnlineLyricFormat::DEFAULT_ORDER,
            None,
        )
        .unwrap();
        assert_eq!(winner.format, Some(OnlineLyricFormat::Krc));
        assert_eq!(winner.lines[0].translated.as_deref(), Some("时光匆匆而过"));
        assert_eq!(winner.lines[0].roman.as_deref(), Some("isogashiku"));
        assert_eq!(
            winner.lines[1].translated.as_deref(),
            Some("年纪又大了一岁")
        );
    }

    #[tokio::test]
    async fn authoritative_instrumental_stops_fallback_in_ordered_and_parallel_fetches() {
        let called = Arc::new(std::sync::Mutex::new(Vec::new()));
        let ordered_called = called.clone();
        let ordered = fetch_in_source_order(
            &[LyricProvider::Ncm, LyricProvider::Qq, LyricProvider::Kugou],
            Cancellation::default(),
            move |source, _| {
                let ordered_called = ordered_called.clone();
                Box::pin(async move {
                    ordered_called.lock().unwrap().push(source);
                    match source {
                        LyricProvider::Ncm => Ok(Some(FetchedLyrics {
                            instrumental: true,
                            ..FetchedLyrics::default()
                        })),
                        _ => Ok(Some(FetchedLyrics {
                            lines: vec![LyricLine {
                                time: 1.0,
                                end_time: None,
                                text: "Wrong vocal cover".into(),
                                translated: None,
                                roman: None,
                                words: None,
                                speaker: None,
                                background: Vec::new(),
                            }]
                            .into(),
                            format: Some(OnlineLyricFormat::Lrc),
                            ..FetchedLyrics::default()
                        })),
                    }
                })
            },
        )
        .await
        .unwrap();
        assert!(ordered.instrumental);
        assert!(ordered.lines.is_empty());
        assert_eq!(*called.lock().unwrap(), vec![LyricProvider::Ncm]);

        let parallel = fetch_in_parallel(
            &[LyricProvider::Ncm, LyricProvider::Qq],
            &OnlineLyricFormat::DEFAULT_ORDER,
            None,
            Cancellation::default(),
            |source, _| {
                Box::pin(async move {
                    match source {
                        LyricProvider::Ncm => Ok(Some(FetchedLyrics {
                            instrumental: true,
                            ..FetchedLyrics::default()
                        })),
                        _ => Ok(Some(FetchedLyrics {
                            lines: vec![LyricLine {
                                time: 1.0,
                                end_time: None,
                                text: "Wrong vocal cover".into(),
                                translated: None,
                                roman: None,
                                words: None,
                                speaker: None,
                                background: Vec::new(),
                            }]
                            .into(),
                            format: Some(OnlineLyricFormat::Lrc),
                            ..FetchedLyrics::default()
                        })),
                    }
                })
            },
        )
        .await
        .unwrap();
        assert!(parallel.instrumental);
        assert!(parallel.lines.is_empty());
    }

    fn multi_verse_lines(prefix: &str, offset_secs: f64) -> Vec<LyricLine> {
        (0..6)
            .map(|index| {
                let time = 1.0 + index as f64 * 4.0 + offset_secs;
                LyricLine {
                    time,
                    end_time: Some(time + 2.0),
                    text: format!(
                        "{prefix}{index} {prefix}alpha{index} {prefix}bravo{index} {prefix}charlie{index}"
                    ),
                    translated: Some(format!("译文{index}")),
                    roman: None,
                    words: None,
                    speaker: None,
                    background: Vec::new(),
                }
            })
            .collect()
    }

    #[tokio::test]
    async fn verified_online_publishes_owner_first_verifies_cross_source_and_shifts_offset() {
        let published = Arc::new(std::sync::Mutex::new(Vec::new()));
        let published_cb = published.clone();
        let winner = resolve_verified_online(
            Verification::test(),
            &[LyricProvider::Ncm, LyricProvider::Qq, LyricProvider::Kugou],
            Some(LyricProvider::Ncm),
            &[
                OnlineLyricFormat::Yrc,
                OnlineLyricFormat::Qrc,
                OnlineLyricFormat::Krc,
                OnlineLyricFormat::Lrc,
            ],
            None,
            super::super::matching::MatchMetadata::default(),
            false,
            Cancellation::default(),
            |source, _| {
                Box::pin(async move {
                    match source {
                        LyricProvider::Ncm => Ok(Some(FetchedLyrics {
                            lines: multi_verse_lines("line", 0.0).into(),
                            format: Some(OnlineLyricFormat::Lrc),
                            source: Some("ncm:lrc".into()),
                            ..FetchedLyrics::default()
                        })),
                        // Higher priority format, but wrong version -> must be rejected.
                        LyricProvider::Qq => Ok(Some(FetchedLyrics {
                            lines: word_timed_lines(multi_verse_lines("wrong", 0.0)).into(),
                            format: Some(OnlineLyricFormat::Qrc),
                            source: Some("qq:qrc".into()),
                            ..FetchedLyrics::default()
                        })),
                        // Matching version shifted by +3s -> accepted, shifted back, and keeps NCM translation.
                        LyricProvider::Kugou => {
                            let mut lines = word_timed_lines(multi_verse_lines("line", 3.0));
                            for line in &mut lines {
                                line.translated = None;
                            }
                            Ok(Some(FetchedLyrics {
                                lines: lines.into(),
                                format: Some(OnlineLyricFormat::Krc),
                                source: Some("kugou:krc".into()),
                                ..FetchedLyrics::default()
                            }))
                        }
                    }
                })
            },
            |_, _, _, _| Box::pin(async { Ok(None) }),
            move |candidate| {
                published_cb.lock().unwrap().push(candidate.source.clone());
            },
        )
        .await
        .unwrap();

        assert_eq!(*published.lock().unwrap(), vec![Some("ncm:lrc".to_owned())]);
        assert_eq!(winner.source.as_deref(), Some("kugou:krc"));
        assert!((winner.lines[0].time - 1.0).abs() < 1e-6);
        assert_eq!(winner.lines[0].translated.as_deref(), Some("译文0"));
    }

    #[tokio::test]
    async fn verified_online_accepts_traditional_vs_simplified_and_retries_fallback_on_mismatch() {
        let base_lines = (0..6)
            .map(|index| {
                let time = 1.0 + index as f64 * 4.0;
                LyricLine {
                    time,
                    end_time: Some(time + 2.0),
                    text: format!("风吹过爱情的记忆里第{index}段回忆"),
                    translated: None,
                    roman: None,
                    words: None,
                    speaker: None,
                    background: Vec::new(),
                }
            })
            .collect::<Vec<_>>();
        let trad_lines = (0..6)
            .map(|index| {
                let time = 1.0 + index as f64 * 4.0;
                LyricLine {
                    time,
                    end_time: Some(time + 2.0),
                    text: format!("風吹過愛情的記憶裡第{index}段回憶"),
                    translated: None,
                    roman: None,
                    words: Some(vec![
                        crate::application::lyrics::LyricWord {
                            text: "風吹過".into(),
                            start_time: time,
                            end_time: time + 0.5,
                            roman: None,
                            ruby: None,
                        },
                        crate::application::lyrics::LyricWord {
                            text: format!("愛情的記憶裡第{index}段回憶"),
                            start_time: time + 0.5,
                            end_time: time + 2.0,
                            roman: None,
                            ruby: None,
                        },
                    ]),
                    speaker: None,
                    background: Vec::new(),
                }
            })
            .collect::<Vec<_>>();

        // First: t2s retry accepts traditional candidate against simplified owner.
        let trad_clone = trad_lines.clone();
        let base_clone = base_lines.clone();
        let t2s_winner = resolve_verified_online(
            Verification::test(),
            &[LyricProvider::Ncm, LyricProvider::Kugou],
            Some(LyricProvider::Ncm),
            &OnlineLyricFormat::DEFAULT_ORDER,
            None,
            super::super::matching::MatchMetadata::default(),
            false,
            Cancellation::default(),
            move |source, _| {
                let base = base_clone.clone();
                let trad = trad_clone.clone();
                Box::pin(async move {
                    match source {
                        LyricProvider::Ncm => Ok(Some(FetchedLyrics {
                            lines: base.into(),
                            format: Some(OnlineLyricFormat::Lrc),
                            source: Some("ncm:lrc".into()),
                            ..FetchedLyrics::default()
                        })),
                        LyricProvider::Kugou => Ok(Some(FetchedLyrics {
                            lines: trad.into(),
                            format: Some(OnlineLyricFormat::Krc),
                            source: Some("kugou:krc".into()),
                            ..FetchedLyrics::default()
                        })),
                        LyricProvider::Qq => Ok(None),
                    }
                })
            },
            |_, _, _, _| Box::pin(async { Ok(None) }),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(t2s_winner.source.as_deref(), Some("kugou:krc"));

        // Second: mismatched first Kugou candidate triggers fallback retry and accepts the verified fallback.
        let fallback_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fallback_flag = fallback_called.clone();
        let fallback_winner = resolve_verified_online(
            Verification::test(),
            &[LyricProvider::Ncm, LyricProvider::Kugou],
            Some(LyricProvider::Ncm),
            &OnlineLyricFormat::DEFAULT_ORDER,
            None,
            super::super::matching::MatchMetadata::default(),
            false,
            Cancellation::default(),
            move |source, _| {
                let base = base_lines.clone();
                Box::pin(async move {
                    match source {
                        LyricProvider::Ncm => Ok(Some(FetchedLyrics {
                            lines: base.into(),
                            format: Some(OnlineLyricFormat::Lrc),
                            source: Some("ncm:lrc".into()),
                            ..FetchedLyrics::default()
                        })),
                        LyricProvider::Kugou => Ok(Some(FetchedLyrics {
                            lines: word_timed_lines(multi_verse_lines("unrelated", 0.0)).into(),
                            format: Some(OnlineLyricFormat::Krc),
                            source: Some("kugou:krc".into()),
                            ..FetchedLyrics::default()
                        })),
                        LyricProvider::Qq => Ok(None),
                    }
                })
            },
            move |source, _, _, _| {
                let trad = trad_lines.clone();
                let flag = fallback_flag.clone();
                Box::pin(async move {
                    assert_eq!(source, LyricProvider::Kugou);
                    flag.store(true, std::sync::atomic::Ordering::Release);
                    Ok(Some(FetchedLyrics {
                        lines: trad.into(),
                        format: Some(OnlineLyricFormat::Krc),
                        source: Some("kugou:krc".into()),
                        ..FetchedLyrics::default()
                    }))
                })
            },
            |_| {},
        )
        .await
        .unwrap();
        assert!(fallback_called.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(fallback_winner.source.as_deref(), Some("kugou:krc"));
    }

    #[tokio::test]
    async fn verified_online_polls_peers_while_the_owner_is_pending() {
        let barrier = Arc::new(tokio::sync::Barrier::new(3));
        let resolution = resolve_verified_online(
            Verification::test(),
            &[LyricProvider::Ncm, LyricProvider::Qq, LyricProvider::Kugou],
            Some(LyricProvider::Ncm),
            &OnlineLyricFormat::DEFAULT_ORDER,
            None,
            super::super::matching::MatchMetadata::default(),
            false,
            Cancellation::default(),
            move |provider, _| {
                let barrier = barrier.clone();
                Box::pin(async move {
                    barrier.wait().await;
                    Ok((provider == LyricProvider::Ncm).then(|| FetchedLyrics {
                        lines: vec![fixture_line("owner")].into(),
                        format: Some(OnlineLyricFormat::Lrc),
                        ..FetchedLyrics::default()
                    }))
                })
            },
            |_, _, _, _| Box::pin(async { Ok(None) }),
            |candidate| assert_eq!(candidate.lines[0].text, "owner"),
        );
        let result = tokio::time::timeout(Duration::from_secs(2), resolution)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.lines[0].text, "owner");
    }

    #[tokio::test]
    async fn verified_online_returns_immediately_when_owner_cannot_be_beaten() {
        let started = tokio::sync::Notify::new();
        let peer = std::sync::OnceLock::new();
        let parent = Cancellation::default();
        let winner = tokio::time::timeout(
            Duration::from_secs(1),
            resolve_verified_online(
                Verification::test(),
                &[LyricProvider::Ncm, LyricProvider::Kugou],
                Some(LyricProvider::Ncm),
                &[
                    OnlineLyricFormat::Yrc,
                    OnlineLyricFormat::Krc,
                    OnlineLyricFormat::Lrc,
                ],
                None,
                super::super::matching::MatchMetadata::default(),
                false,
                parent.clone(),
                |source, cancel| {
                    let started = &started;
                    let peer = &peer;
                    Box::pin(async move {
                        if source == LyricProvider::Ncm {
                            started.notified().await;
                            Ok(Some(FetchedLyrics {
                                lines: word_timed_lines(multi_verse_lines("line", 0.0)).into(),
                                format: Some(OnlineLyricFormat::Yrc),
                                source: Some("ncm:yrc".into()),
                                ..FetchedLyrics::default()
                            }))
                        } else {
                            assert!(peer.set(cancel).is_ok());
                            started.notify_one();
                            std::future::pending().await
                        }
                    })
                },
                |_, _, _, _| Box::pin(async { Ok(None) }),
                |_| {},
            ),
        )
        .await
        .expect("should not wait for slow providers that cannot beat owner YRC")
        .unwrap();
        assert_eq!(winner.source.as_deref(), Some("ncm:yrc"));
        assert!(peer.get().unwrap().is_cancelled());
        assert!(!parent.is_cancelled());
    }
}

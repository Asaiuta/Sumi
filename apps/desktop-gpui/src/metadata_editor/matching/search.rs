//! Bounded catalog requests return candidate sets bound to the account that produced them.
use super::candidate::{Candidate, MatchTarget};
use futures_util::{StreamExt, stream};
use sumi_application::application::{
    AppError, AppServices, catalog::CatalogEntry, jobs::Cancellation, ncm::browse::Kind,
};

pub(super) struct Request {
    pub draft: usize,
    pub target: MatchTarget,
}

pub(in crate::metadata_editor) struct CandidateMatches {
    pub account: u64,
    pub entries: Vec<Candidate>,
}

pub(super) struct SearchResult {
    pub draft: usize,
    pub candidates: anyhow::Result<CandidateMatches>,
}

pub(super) async fn search(
    app: &AppServices,
    requests: Vec<Request>,
    cancel: Cancellation,
) -> anyhow::Result<Vec<SearchResult>> {
    const CONCURRENT_SEARCHES: usize = 4;
    const MAX_RETAINED_BYTES: usize = 4 * 1024 * 1024;
    cancel.check()?;
    let account = app.accounts().snapshot()?.result().await?.revision;
    let mut results = Vec::with_capacity(requests.len());
    let mut searches = stream::iter(requests.into_iter().map(|request| {
        let cancel = &cancel;
        async move {
            SearchResult {
                draft: request.draft,
                candidates: search_one(app, request.target, cancel)
                    .await
                    .map(|entries| CandidateMatches { account, entries }),
            }
        }
    }))
    .buffer_unordered(CONCURRENT_SEARCHES);
    let mut retained = 0usize;
    while let Some(result) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled.into()),
        result = searches.next() => result,
    } {
        if let Ok(matches) = &result.candidates {
            retained = retained.saturating_add(
                matches
                    .entries
                    .iter()
                    .map(|entry| {
                        entry.name.len()
                            + entry.artist.len()
                            + entry.album.len()
                            + entry.cover.as_ref().map_or(0, String::len)
                    })
                    .sum::<usize>(),
            );
            anyhow::ensure!(
                retained <= MAX_RETAINED_BYTES,
                crate::tm!("metadata_editor.candidates_exceed_4_mib_select_fewer_tracks")
            );
        }
        results.push(result);
    }
    results.sort_unstable_by_key(|result| result.draft);
    anyhow::ensure!(
        app.accounts().snapshot()?.result().await?.revision == account,
        crate::tm!("metadata_editor.the_account_changed_match_again")
    );
    cancel.check()?;
    Ok(results)
}

async fn search_one(
    app: &AppServices,
    target: MatchTarget,
    cancel: &Cancellation,
) -> anyhow::Result<Vec<Candidate>> {
    cancel.check()?;
    let query = target.query();
    anyhow::ensure!(
        !query.is_empty(),
        crate::tm!("metadata_editor.enter_a_title_or_artist_first")
    );
    let ticket =
        app.ncm_catalog()
            .search_catalog_with_cancellation(query, Kind::Song, 0, cancel.clone())?;
    let page = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled.into()),
        result = ticket.result() => result?,
    };
    let tracks = page
        .items
        .into_iter()
        .filter_map(|entry| match entry {
            CatalogEntry::Track(track) => Some(track),
            CatalogEntry::Collection(_) => None,
        })
        .collect();
    Ok(target.candidates(tracks))
}

//! Limits CPU work independently of provider concurrency. The application job
//! owner keeps each blocking operation joined even if its waiter changes track.
use super::{
    auxiliary,
    matching::{self, AlignmentBudget, MatchMetadata},
};
use crate::application::{
    AppError,
    jobs::{Cancellation, Jobs},
    lyrics::LyricLine,
};
use std::sync::Arc;
use tokio::sync::Semaphore;

// Leave space in the runtime's blocking pool for playback and database work.
static SLOTS: Semaphore = Semaphore::const_new(2);

#[derive(Clone)]
pub(super) struct Verification {
    jobs: Arc<Jobs>,
    budget: Arc<AlignmentBudget>,
}

impl Verification {
    pub(super) fn new(jobs: Arc<Jobs>) -> Self {
        Self {
            jobs,
            budget: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn test() -> Self {
        Self::new(Arc::new(Jobs::new(tokio::runtime::Handle::current(), 8)))
    }

    async fn run<T: Send + 'static>(
        &self,
        cancel: &Cancellation,
        work: impl FnOnce(&dyn Fn() -> bool) -> T + Send + 'static,
    ) -> Result<T, AppError> {
        let permit = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            slot = SLOTS.acquire() => slot.map_err(|_| AppError::Closing)?,
        };
        let cancel = cancel.clone();
        self.jobs
            .spawn_blocking(move |closing| {
                let _slot = permit;
                closing.check()?;
                cancel.check()?;
                let result = work(&|| cancel.is_cancelled() || closing.is_cancelled());
                cancel.check()?;
                closing.check()?;
                Ok(result)
            })?
            .result()
            .await
    }

    pub(super) async fn offset(
        &self,
        baseline: &Arc<Vec<LyricLine>>,
        candidate: &Arc<Vec<LyricLine>>,
        meta: MatchMetadata<'_>,
        cancel: &Cancellation,
    ) -> Result<Option<f64>, AppError> {
        let (base, other, budget) = (baseline.clone(), candidate.clone(), self.budget.clone());
        let title = meta.title.map(str::to_owned);
        let artist = meta.artist.map(str::to_owned);
        self.run(cancel, move |cancelled| {
            let meta = MatchMetadata {
                title: title.as_deref(),
                artist: artist.as_deref(),
            };
            matching::verify_candidate_offset(&base, &other, meta, &budget, cancelled)
        })
        .await
    }

    pub(super) async fn local_upgrade(
        &self,
        baseline: Arc<Vec<LyricLine>>,
        mut candidate: Arc<Vec<LyricLine>>,
        cancel: &Cancellation,
    ) -> Result<Option<Arc<Vec<LyricLine>>>, AppError> {
        let budget = self.budget.clone();
        self.run(cancel, move |cancelled| {
            let offset = matching::verify_candidate_offset(
                &baseline,
                &candidate,
                MatchMetadata::default(),
                &budget,
                cancelled,
            )?;
            if offset != 0.0 {
                matching::shift_lyrics(Arc::make_mut(&mut candidate).as_mut_slice(), -offset);
            }
            auxiliary::supplement(&mut candidate, [baseline.as_slice()], cancelled);
            Some(candidate)
        })
        .await
    }

    pub(super) async fn finish(
        &self,
        target: Arc<Vec<LyricLine>>,
        offset: f64,
        mut donors: Vec<Arc<Vec<LyricLine>>>,
        cancel: &Cancellation,
    ) -> Result<Arc<Vec<LyricLine>>, AppError> {
        donors.retain(|other| !Arc::ptr_eq(other, &target));
        if offset == 0.0 && donors.is_empty() {
            return Ok(target);
        }
        self.run(cancel, move |cancelled| {
            let mut target = target;
            if offset != 0.0 {
                matching::shift_lyrics(Arc::make_mut(&mut target).as_mut_slice(), -offset);
            }
            auxiliary::supplement(
                &mut target,
                donors.iter().map(|lines| lines.as_slice()),
                cancelled,
            );
            target
        })
        .await
    }
}

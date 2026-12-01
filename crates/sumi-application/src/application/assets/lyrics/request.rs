//! Cancellation and the account dependency of one current-lyric request.
use crate::application::{jobs::Cancellation, state::AppState, AppError};
use parking_lot::Mutex;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Weak,
};

#[derive(Default)]
enum Dependency {
    #[default]
    Independent,
    Ncm {
        revision: u64,
        state: Weak<AppState>,
    },
}

impl Dependency {
    fn is_current(&self) -> bool {
        match self {
            Self::Independent => true,
            Self::Ncm { revision, state } => state.upgrade().is_some_and(|state| {
                state.online.account_revision.load(Ordering::Acquire) == *revision
            }),
        }
    }
}

#[derive(Default)]
struct Request {
    started: AtomicBool,
    cancel: Cancellation,
    dependency: Mutex<Dependency>,
}

/// Retain this with the displayed lyrics. Only an actual NCM fetch binds an
/// account; local preparation, cache hits and public providers stay independent.
/// Each control belongs to one request and its result. Retries need a new control;
/// clones observe or cancel that same request.
#[derive(Clone, Default)]
pub struct LyricsRequestControl(Arc<Request>);

impl LyricsRequestControl {
    pub fn cancel(&self) {
        self.0.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancel.is_cancelled()
    }

    /// Checks late publication without treating the track's provider as proof
    /// that its lyrics used that provider or its account.
    pub fn is_current(&self) -> bool {
        !self.is_cancelled() && self.0.dependency.lock().is_current()
    }

    /// Account notifications can arrive during local preparation or after a
    /// newer account was captured. Invalidate only a bound, obsolete account.
    pub fn invalidate_account(&self) -> bool {
        let dependency = self.0.dependency.lock();
        if dependency.is_current() {
            return false;
        }
        self.cancel();
        true
    }

    pub(super) fn claim(&self) -> Result<(), AppError> {
        self.0
            .started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| {
                AppError::InvalidInput("Lyrics request control has already been used".into())
            })
    }

    pub(super) fn bind_ncm(&self, state: &Arc<AppState>) -> Result<(), AppError> {
        let mut dependency = self.0.dependency.lock();
        self.0.cancel.check()?;
        *dependency = Dependency::Ncm {
            revision: state.online.account_revision.load(Ordering::Acquire),
            state: Arc::downgrade(state),
        };
        Ok(())
    }

    pub(super) fn check(&self) -> Result<(), AppError> {
        self.0.cancel.check()?;
        if !self.0.dependency.lock().is_current() {
            return Err(AppError::Conflict(
                "NCM account changed while loading lyrics".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn cancellation(&self) -> Cancellation {
        self.0.cancel.clone()
    }
}

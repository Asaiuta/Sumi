//! Publication, cancellation and source dependencies of one lyric request.
use super::CurrentLyrics;
use crate::application::{AppError, jobs::Cancellation, state::AppState};
use parking_lot::Mutex;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

#[derive(Clone, Default)]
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

/// One request's latest publication. Versions and completion belong to the service.
#[derive(Clone, Debug, Default)]
pub struct LyricsUpdate {
    pub version: u64,
    pub value: Option<CurrentLyrics>,
    pub finished: bool,
}

#[derive(Default)]
struct RequestState {
    published_dependency: Dependency,
    fetch_dependency: Dependency,
    publication: LyricsUpdate,
}

#[cfg(test)]
type CacheWriteObserver = Box<dyn FnOnce(LyricsUpdate) + Send>;

#[derive(Default)]
struct Request {
    started: AtomicBool,
    cancel: Cancellation,
    fetch_cancel: Cancellation,
    state: Mutex<RequestState>,
    changed: Notify,
    #[cfg(test)]
    before_cache_write: Mutex<Option<CacheWriteObserver>>,
}

/// Each control belongs to one request and its publications. A local baseline
/// remains independent while an optional upgrade captures its own account.
/// Clones observe or cancel that same request; retries need a new control.
#[derive(Clone, Default)]
pub struct LyricsRequestControl(Arc<Request>);

impl LyricsRequestControl {
    #[cfg(test)]
    pub(super) fn before_cache_write(&self, hook: impl FnOnce(LyricsUpdate) + Send + 'static) {
        *self.0.before_cache_write.lock() = Some(Box::new(hook));
    }

    #[cfg(test)]
    pub(super) fn observe_cache_write(&self) {
        let observer = self.0.before_cache_write.lock().take();
        if let Some(hook) = observer {
            let update = self.0.state.lock().publication.clone();
            hook(update);
        }
    }

    pub fn cancel(&self) {
        let _state = self.0.state.lock();
        self.0.cancel.cancel();
        self.0.fetch_cancel.cancel();
        self.0.changed.notify_waiters();
    }

    /// Await a newer publication or terminal state without occupying a thread.
    pub async fn wait_update(&self, after: u64) -> LyricsUpdate {
        loop {
            let changed = self.0.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let state = self.0.state.lock();
                if state.publication.version > after
                    || state.publication.finished
                    || self.is_cancelled()
                {
                    return state.publication.clone();
                }
            }
            changed.await;
        }
    }

    pub(super) fn publish(&self, value: CurrentLyrics, online: bool) {
        let mut state = self.0.state.lock();
        if self.is_cancelled() {
            return;
        }
        state.published_dependency = if online {
            state.fetch_dependency.clone()
        } else {
            Dependency::Independent
        };
        if state.publication.value.as_ref().is_some_and(|previous| {
            Arc::ptr_eq(&previous.lyrics, &value.lyrics)
                && previous.format == value.format
                && previous.source == value.source
        }) {
            return;
        }
        state.publication.version = state.publication.version.wrapping_add(1);
        let previous = state.publication.value.replace(value);
        drop(state);
        self.0.changed.notify_waiters();
        drop(previous);
    }

    /// The desktop reader keeps the dependency checks alive for account changes.
    /// Once it has consumed the ticket, it no longer needs the raw document.
    pub fn release_finished_value(&self) {
        let mut state = self.0.state.lock();
        if state.publication.finished {
            let value = state.publication.value.take();
            drop(state);
            drop(value);
        }
    }

    pub(super) fn finish(&self) {
        self.0.state.lock().publication.finished = true;
        self.0.changed.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancel.is_cancelled()
    }

    /// Only the dependency of displayed content determines its validity.
    pub fn is_current(&self) -> bool {
        !self.is_cancelled() && self.0.state.lock().published_dependency.is_current()
    }

    /// Stop an obsolete optional fetch without invalidating a local publication.
    pub fn invalidate_account(&self) -> bool {
        let state = self.0.state.lock();
        if !state.fetch_dependency.is_current() {
            self.0.fetch_cancel.cancel();
        }
        if state.published_dependency.is_current() {
            return false;
        }
        drop(state);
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
        let mut request = self.0.state.lock();
        self.0.cancel.check()?;
        request.fetch_dependency = Dependency::Ncm {
            revision: state.online.account_revision.load(Ordering::Acquire),
            state: Arc::downgrade(state),
        };
        if request.publication.value.is_none() {
            request.published_dependency = request.fetch_dependency.clone();
        }
        Ok(())
    }

    pub(super) fn check(&self) -> Result<(), AppError> {
        self.0.cancel.check()?;
        if !self.0.state.lock().fetch_dependency.is_current() {
            return Err(AppError::Conflict(
                "NCM account changed while loading lyrics".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn fetch_cancellation(&self) -> Cancellation {
        self.0.fetch_cancel.clone()
    }
    pub(super) fn cancellation(&self) -> Cancellation {
        self.0.cancel.clone()
    }
}

/// Always wake adapters when an admitted supervisor exits, including a panic.
pub(super) struct Completion(pub LyricsRequestControl);
impl Drop for Completion {
    fn drop(&mut self) {
        self.0.finish();
    }
}

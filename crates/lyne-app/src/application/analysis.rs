//! Owned analysis workers. A timed-out or dropped reply never detaches the
//! blocking operation; cancellation and actual exit remain owned by this runtime.
use super::{
    jobs::{Jobs, Ticket},
    state::AppState,
    AppError,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

pub(crate) const ANALYSIS_TIMEOUT_JOIN_GRACE_MS: u64 = 500;

pub(crate) fn analysis_cancelled_error() -> String {
    "Analysis task canceled".into()
}

pub(crate) fn is_analysis_timeout_error(error: &str) -> bool {
    error.to_ascii_lowercase().contains("timed out")
}

pub(crate) fn is_analysis_cancelled_error(error: &str) -> bool {
    error.to_ascii_lowercase().contains("cancel")
}

#[derive(Clone, Debug)]
pub(crate) struct AnalysisCancelToken(Arc<AtomicBool>, Arc<Mutex<()>>);

impl AnalysisCancelToken {
    pub(crate) fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(())))
    }
    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Release);
        let _commit = self.1.lock();
    }
    /// Serialize the last cancellation check with persistent scan writes.
    /// Once cancel returns, no worker can start a later database commit.
    pub(crate) fn commit(&self) -> Result<parking_lot::MutexGuard<'_, ()>, String> {
        let guard = self.1.lock();
        self.check()?;
        Ok(guard)
    }
    pub(crate) fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err(analysis_cancelled_error())
        } else {
            Ok(())
        }
    }
    pub(crate) fn decode_token(&self) -> crate::decoder::DecodeCancelToken {
        crate::decoder::DecodeCancelToken::from_flag(Arc::clone(&self.0))
    }
}

impl Default for AnalysisCancelToken {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Default)]
struct Tokens {
    closed: bool,
    next: u64,
    active: HashMap<u64, AnalysisCancelToken>,
}

struct Registration {
    id: u64,
    tokens: Arc<Mutex<Tokens>>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.tokens.lock().active.remove(&self.id);
    }
}

struct CancelOnDrop(Option<AnalysisCancelToken>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(token) = &self.0 {
            token.cancel();
        }
    }
}

pub struct AnalysisRuntime {
    owner: Mutex<Option<std::thread::JoinHandle<Result<(), AppError>>>>,
    stop: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    #[cfg(test)]
    runtime_handle: tokio::runtime::Handle,
    jobs: Arc<Jobs>,
    tokens: Arc<Mutex<Tokens>>,
}

impl AnalysisRuntime {
    pub(crate) fn start(blocking_threads: usize, capacity: usize) -> Result<Self, AppError> {
        let (ready, readiness) = std::sync::mpsc::sync_channel(1);
        let (stop, stopped) = std::sync::mpsc::channel();
        // Construct and destroy Tokio on this thread. A failed OS-thread spawn
        // has no Runtime to drop on an async caller during error unwinding.
        let owner = std::thread::Builder::new()
            .name("lyne-analysis-owner".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .max_blocking_threads(blocking_threads.max(1))
                    .thread_name("audio-analysis")
                    .enable_time()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let error = AppError::Failed(format!("Create analysis executor: {error}"));
                        let _ = ready.send(Err(error.clone()));
                        return Err(error);
                    }
                };
                let jobs = Arc::new(Jobs::new(runtime.handle().clone(), capacity.max(1)));
                let _ = ready.send(Ok((jobs.clone(), runtime.handle().clone())));
                let _ = stopped.recv();
                jobs.close();
                let result = runtime.block_on(jobs.drain());
                drop(runtime);
                result
            })
            .map_err(|error| AppError::Failed(format!("Start analysis owner: {error}")))?;
        let (jobs, _runtime_handle) = match readiness.recv() {
            Ok(Ok(ready)) => ready,
            failed => {
                drop(stop);
                let _ = owner.join();
                return Err(match failed {
                    Ok(Err(error)) => error,
                    _ => AppError::Failed("Analysis startup worker terminated".into()),
                });
            }
        };
        Ok(Self {
            owner: Mutex::new(Some(owner)),
            stop: Mutex::new(Some(stop)),
            #[cfg(test)]
            runtime_handle: _runtime_handle,
            jobs,
            tokens: Arc::new(Mutex::new(Tokens::default())),
        })
    }

    #[cfg(test)]
    pub(crate) fn handle(&self) -> Option<tokio::runtime::Handle> {
        self.owner
            .lock()
            .as_ref()
            .map(|_| self.runtime_handle.clone())
    }

    fn submit<T: Send + 'static>(
        &self,
        token: AnalysisCancelToken,
        operation: impl FnOnce(AnalysisCancelToken) -> Result<T, String> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let registration = {
            let mut tokens = self.tokens.lock();
            if tokens.closed {
                return Err(AppError::Closing);
            }
            let id = tokens.next;
            tokens.next += 1;
            tokens.active.insert(id, token.clone());
            Registration {
                id,
                tokens: Arc::clone(&self.tokens),
            }
        };
        // Close may cancel the registration before admission. The worker checks
        // the same token, and rejection drops the registration outside its lock.
        self.jobs.spawn_blocking(move |_| {
            let _registration = registration;
            token.check().map_err(AppError::Failed)?;
            operation(token).map_err(AppError::Failed)
        })
    }

    pub(crate) fn close(&self) {
        let active = {
            let mut tokens = self.tokens.lock();
            tokens.closed = true;
            tokens.active.values().cloned().collect::<Vec<_>>()
        };
        for token in active {
            token.cancel();
        }
        self.jobs.close();
    }

    /// Joins the existing owner; shutdown needs no new thread allocation.
    /// Production invokes this off GPUI, and test teardown may call from Tokio.
    pub(crate) fn shutdown(&self) -> Result<(), AppError> {
        self.close();
        // Hold the owner lock through join so concurrent close callers observe
        // actual worker exit, not merely that somebody took the JoinHandle.
        let mut owner = self.owner.lock();
        if let Some(stop) = self.stop.lock().take() {
            let _ = stop.send(());
        }
        match owner.take() {
            Some(owner) => owner
                .join()
                .map_err(|_| AppError::Failed("Analysis owner panicked".into()))?,
            None => Ok(()),
        }
    }
}

impl Drop for AnalysisRuntime {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            log::error!("{error}");
        }
    }
}

pub(crate) async fn run_analysis_job<T, F>(data: &Arc<AppState>, job: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(AnalysisCancelToken) -> Result<T, String> + Send + 'static,
{
    run_analysis_job_with_token(data, AnalysisCancelToken::new(), job).await
}

pub(crate) async fn run_analysis_job_with_token<T, F>(
    data: &Arc<AppState>,
    cancel_token: AnalysisCancelToken,
    job: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(AnalysisCancelToken) -> Result<T, String> + Send + 'static,
{
    data.closing.check().map_err(|error| error.to_string())?;
    let permit = Arc::clone(&data.analysis.analysis_semaphore)
        .try_acquire_owned()
        .map_err(|_| "Too many analysis jobs or application closing".to_string())?;
    let mut cancel_when_dropped = CancelOnDrop(Some(cancel_token.clone()));
    let ticket = data
        .analysis
        .analysis_runtime
        .submit(cancel_token.clone(), move |token| {
            let _permit = permit;
            job(token)
        })
        .map_err(|error| error.to_string())?;
    let result = ticket.result();
    tokio::pin!(result);
    let seconds = data.analysis.analysis_task_timeout_secs.max(1);
    let error = tokio::select! {
        biased;
        _ = data.closing.cancelled() => analysis_cancelled_error(),
        result = &mut result => {
            cancel_when_dropped.0.take();
            return result.map_err(|error| error.to_string());
        },
        _ = tokio::time::sleep(Duration::from_secs(seconds)) => format!("Analysis task timed out after {seconds}s"),
    };
    cancel_token.cancel();
    // Allow cooperative work to finish promptly for existing API semantics.
    // If it does not, the runtime still retains its handle and capacity.
    let _ = tokio::time::timeout(
        Duration::from_millis(ANALYSIS_TIMEOUT_JOIN_GRACE_MS),
        &mut result,
    )
    .await;
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_drains_commit_without_holding_token_registry() {
        let owner = Arc::new(AnalysisRuntime::start(1, 1).unwrap());
        let token = AnalysisCancelToken::new();
        let observed = token.clone();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let reply = owner
            .submit(token, move |token| {
                let _commit = token.commit()?;
                entered.send(()).unwrap();
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let closing = owner.clone();
        let joiner = std::thread::spawn(move || closing.close());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !observed.is_cancelled() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        let registry_released = owner.tokens.try_lock().is_some();
        release.send(()).unwrap();
        joiner.join().unwrap();
        assert!(observed.is_cancelled());
        assert!(
            registry_released,
            "close held the registry while draining a commit"
        );
        assert!(observed.commit().is_err());
        drop(reply);
        owner.shutdown().unwrap();
    }

    #[tokio::test]
    async fn dropping_request_cancels_decode_but_retains_the_running_worker() {
        let directory =
            std::env::temp_dir().join(format!("lyne-analysis-request-{}", rand::random::<u64>()));
        let state =
            crate::application::test_support::test_app_state_for_analysis(&directory, 30, 1);
        let token = AnalysisCancelToken::new();
        let observed = token.clone();
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let request_state = state.clone();
        let request = tokio::spawn(async move {
            run_analysis_job_with_token(&request_state, token, move |_| {
                entered.send(()).unwrap();
                wait.recv().unwrap();
                Ok(())
            })
            .await
        });
        started.await.unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(observed.is_cancelled());
        assert_eq!(state.analysis.analysis_semaphore.available_permits(), 0);
        assert_eq!(
            state.analysis.analysis_runtime.tokens.lock().active.len(),
            1
        );
        release.send(()).unwrap();
        state.analysis.analysis_runtime.shutdown().unwrap();
        assert_eq!(state.analysis.analysis_semaphore.available_permits(), 1);
        drop(state);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn discarded_reply_retains_worker_until_actual_exit_and_blocks_new_admission() {
        let owner = Arc::new(AnalysisRuntime::start(1, 1).unwrap());
        let token = AnalysisCancelToken::new();
        let observed = token.clone();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let reply = owner
            .submit(token, move |_| {
                entered.send(()).unwrap();
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        started.recv().unwrap();
        drop(reply);
        assert!(matches!(
            owner.submit(AnalysisCancelToken::new(), |_| Ok(())),
            Err(AppError::Busy)
        ));
        owner.close();
        assert!(observed.is_cancelled());
        let closing = owner.clone();
        let (closed, completion) = std::sync::mpsc::channel();
        let joiner = std::thread::spawn(move || closed.send(closing.shutdown()).unwrap());
        assert!(completion.recv_timeout(Duration::from_millis(20)).is_err());
        release.send(()).unwrap();
        completion
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        joiner.join().unwrap();
        assert!(owner.tokens.lock().active.is_empty());
    }
}

pub mod automix;
pub mod library;
pub(crate) mod library_root;
pub(crate) mod library_scheduler;
pub(crate) mod library_worker;
mod loudness;
mod service;
pub mod tasks;
pub use library::LibraryScanRequest;
pub use service::{AnalysisService, AnalysisSource, LoudnessAnalysis, LoudnessSnapshot};

#[cfg(test)]
#[path = "analysis/tests.rs"]
mod service_tests;

pub(crate) use service::analysis_error;

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use crate::application::test_support::test_app_state_for_analysis;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::time::timeout;

    fn temp_dir_for(test_name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "audio-player-{}-{}-{}",
            test_name,
            std::process::id(),
            unique
        ))
    }

    #[tokio::test]
    async fn analysis_timeout_cancels_worker_and_releases_permit() {
        let temp_dir = temp_dir_for("analysis-timeout-cancel");
        let state = test_app_state_for_analysis(&temp_dir, 1, 1);
        let data = state;
        let observed_cancel = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));

        let observed_cancel_for_job = Arc::clone(&observed_cancel);
        let exited_for_job = Arc::clone(&exited);
        let result: Result<(), String> =
            run_analysis_job_with_token(&data, AnalysisCancelToken::new(), move |token| {
                while !token.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                observed_cancel_for_job.store(true, Ordering::Release);
                exited_for_job.store(true, Ordering::Release);
                Err::<(), String>(analysis_cancelled_error())
            })
            .await;

        assert!(result
            .as_ref()
            .is_err_and(|error| is_analysis_timeout_error(error)));
        assert!(observed_cancel.load(Ordering::Acquire));
        assert!(exited.load(Ordering::Acquire));
        assert_eq!(data.analysis.analysis_semaphore.available_permits(), 1);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn registered_task_cancel_stops_running_analysis_job() {
        let temp_dir = temp_dir_for("analysis-explicit-cancel");
        let state = test_app_state_for_analysis(&temp_dir, 30, 1);
        let data = state;
        let task_id = 42;
        let task_token = AnalysisCancelToken::new();
        data.analysis
            .scan_task_cancels
            .lock()
            .insert(task_id, task_token.clone());

        let started = Arc::new(AtomicBool::new(false));
        let observed_cancel = Arc::new(AtomicBool::new(false));
        let started_for_cancel = Arc::clone(&started);
        let data_for_cancel = data.clone();
        tokio::spawn(async move {
            while !started_for_cancel.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if let Some(token) = data_for_cancel
                .analysis
                .scan_task_cancels
                .lock()
                .get(&task_id)
            {
                token.cancel();
            }
        });

        let started_for_job = Arc::clone(&started);
        let observed_cancel_for_job = Arc::clone(&observed_cancel);
        let result: Result<(), String> = timeout(
            Duration::from_secs(2),
            run_analysis_job_with_token(&data, task_token, move |token| {
                started_for_job.store(true, Ordering::Release);
                while !token.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                observed_cancel_for_job.store(true, Ordering::Release);
                Err::<(), String>(analysis_cancelled_error())
            }),
        )
        .await
        .expect("explicit cancellation should stop the worker promptly");

        assert!(result
            .as_ref()
            .is_err_and(|error| is_analysis_cancelled_error(error)));
        assert!(observed_cancel.load(Ordering::Acquire));
        assert_eq!(data.analysis.analysis_semaphore.available_permits(), 1);

        data.analysis.scan_task_cancels.lock().remove(&task_id);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}

//! Bounded work admission with cancellation, terminal replies and joined tasks.
//! Blocking closures retain their permit and join handle until the closure exits.

use std::{future::Future, sync::Arc};

use parking_lot::Mutex;
use tokio::{
    runtime::Handle,
    sync::{Semaphore, oneshot, watch},
    task::JoinSet,
};

use super::AppError;

#[derive(Clone)]
pub struct Cancellation(watch::Sender<bool>);

impl Default for Cancellation {
    fn default() -> Self {
        Self(watch::channel(false).0)
    }
}

impl Cancellation {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    pub fn check(&self) -> Result<(), AppError> {
        if self.is_cancelled() {
            Err(AppError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        let _ = receiver.wait_for(|cancelled| *cancelled).await;
    }
}

/// A reply for one accepted operation, independent of lossy state notifications.
pub struct Ticket<T> {
    pub id: u64,
    pub(crate) result: oneshot::Receiver<Result<T, AppError>>,
}

impl<T> Ticket<T> {
    pub async fn result(self) -> Result<T, AppError> {
        self.result
            .await
            .map_err(|_| AppError::WorkerTerminated("Application"))?
    }

    /// For ordinary background threads only; never call on GPUI or an executor.
    pub fn blocking_result(self) -> Result<T, AppError> {
        self.result
            .blocking_recv()
            .map_err(|_| AppError::WorkerTerminated("Application"))?
    }
}

struct State {
    closing: bool,
    next_id: u64,
    tasks: JoinSet<()>,
    failure: Option<String>,
}

/// The runtime owns this group. Handles may submit work, but cannot reopen it.
pub struct Jobs {
    runtime: Handle,
    permits: Arc<Semaphore>,
    cancel: Cancellation,
    state: Mutex<State>,
}

impl Jobs {
    pub(crate) fn executor(&self) -> Handle {
        self.runtime.clone()
    }

    pub fn new(runtime: Handle, capacity: usize) -> Self {
        Self {
            runtime,
            permits: Arc::new(Semaphore::new(capacity)),
            cancel: Cancellation::default(),
            state: Mutex::new(State {
                closing: false,
                next_id: 1,
                tasks: JoinSet::new(),
                failure: None,
            }),
        }
    }

    pub fn cancellation(&self) -> Cancellation {
        self.cancel.clone()
    }

    fn admission(
        &self,
    ) -> Result<
        (
            parking_lot::MutexGuard<'_, State>,
            tokio::sync::OwnedSemaphorePermit,
        ),
        AppError,
    > {
        let mut state = self.state.lock();
        while let Some(result) = state.tasks.try_join_next() {
            if let Err(error) = result {
                state.failure.get_or_insert_with(|| error.to_string());
                // A failed read/decode job must not close every service lane.
                // Keep the failure for shutdown; Tokio has isolated this task.
            }
        }
        if state.closing {
            return Err(AppError::Closing);
        }
        let permit = self
            .permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| AppError::Busy)?;
        Ok((state, permit))
    }

    pub fn spawn<T, F>(&self, operation: F) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        self.spawn_async(operation, true)
    }

    /// Accepted supervisors finish their terminal persistence after cooperative
    /// cancellation of their underlying work. They must not be dropped on close.
    pub(crate) fn spawn_drain<T, F>(&self, operation: F) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        self.spawn_async(operation, false)
    }

    /// Reserve the supervisor before admitting a control-side mutation. The
    /// preparation is queued before returning, preserving caller FIFO order.
    /// The caller owns deadlines, cancellation and the eventual commit.
    pub(crate) fn spawn_prepared<P, T, F>(
        &self,
        control: &super::ordered::OrderedJobs,
        prepare: impl FnOnce() -> Result<P, AppError> + Send + 'static,
        run: impl FnOnce(Result<Ticket<P>, AppError>) -> F,
    ) -> Result<Ticket<T>, AppError>
    where
        P: Send + 'static,
        T: Send + 'static,
        F: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        self.spawn_async_with(|| run(control.submit(prepare)), false)
    }

    fn spawn_async<T, F>(&self, operation: F, cancel_on_close: bool) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        self.spawn_async_with(|| operation, cancel_on_close)
    }

    fn spawn_async_with<T, F>(
        &self,
        operation: impl FnOnce() -> F,
        cancel_on_close: bool,
    ) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        let (mut state, permit) = self.admission()?;
        let operation = operation();
        let id = state.next_id;
        state.next_id += 1;
        let (sender, result) = oneshot::channel();
        let cancel = self.cancel.clone();
        state.tasks.spawn_on(
            async move {
                let outcome = if cancel_on_close {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(AppError::Cancelled),
                        outcome = operation => outcome,
                    }
                } else {
                    operation.await
                };
                // A caller may submit more work as soon as its ticket resolves.
                drop(permit);
                let _ = sender.send(outcome);
            },
            &self.runtime,
        );
        Ok(Ticket { id, result })
    }

    /// Cancellation is cooperative. A cancelled caller never detaches this
    /// closure, and drain waits for the actual blocking worker to finish.
    pub fn spawn_blocking<T, F>(&self, operation: F) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: FnOnce(Cancellation) -> Result<T, AppError> + Send + 'static,
    {
        let (mut state, permit) = self.admission()?;
        let id = state.next_id;
        state.next_id += 1;
        let (sender, result) = oneshot::channel();
        let cancel = self.cancel.clone();
        state.tasks.spawn_blocking_on(
            move || {
                // Accepted persistence work must still execute during drain.
                // Read-only/decode closures opt into cancellation via the token.
                let outcome = operation(cancel);
                // A caller may submit more work as soon as its ticket resolves.
                drop(permit);
                let _ = sender.send(outcome);
            },
            &self.runtime,
        );
        Ok(Ticket { id, result })
    }

    pub fn close(&self) {
        self.state.lock().closing = true;
        self.cancel.cancel();
    }

    /// Called once by the runtime owner after stopping every submission source.
    /// Does not abort blocking work or mistake a dropped waiter for completion.
    pub async fn drain(&self) -> Result<(), AppError> {
        self.close();
        let (mut tasks, mut failure) = {
            let mut state = self.state.lock();
            (std::mem::take(&mut state.tasks), state.failure.take())
        };
        while let Some(result) = tasks.join_next().await {
            if let Err(error) = result {
                failure.get_or_insert_with(|| error.to_string());
            }
        }
        failure.map_or(Ok(()), |error| {
            Err(AppError::Failed(format!(
                "Application worker failed: {error}"
            )))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn prepared_job_reserves_before_mutation_and_queues_preparation_before_returning() {
        let control = super::super::ordered::OrderedJobs::new("prepared-order", 8).unwrap();
        let jobs = Jobs::new(Handle::current(), 1);
        let (release, wait) = oneshot::channel::<()>();
        let occupied = jobs
            .spawn_drain(async {
                wait.await.unwrap();
                Ok(())
            })
            .unwrap();
        let called = Arc::new(AtomicBool::new(false));
        let written = called.clone();
        let rejected = jobs.spawn_prepared(
            &control,
            move || {
                written.store(true, Ordering::Release);
                Ok(())
            },
            |prepared| async { prepared?.result().await },
        );
        assert!(matches!(rejected, Err(AppError::Busy)));
        control.submit(|| Ok(())).unwrap().result().await.unwrap();
        assert!(!called.load(Ordering::Acquire));
        release.send(()).unwrap();
        occupied.result().await.unwrap();

        let values = Arc::new(Mutex::new(Vec::new()));
        let prepared_values = values.clone();
        let (release, wait) = oneshot::channel::<()>();
        let ticket = jobs
            .spawn_prepared(
                &control,
                move || {
                    prepared_values.lock().push(1);
                    Ok(7)
                },
                |prepared| async {
                    let value = prepared?.result().await?;
                    wait.await.unwrap();
                    Ok(value)
                },
            )
            .unwrap();
        let next_values = values.clone();
        control
            .submit(move || {
                next_values.lock().push(2);
                Ok(())
            })
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(*values.lock(), [1, 2]);
        jobs.close();
        release.send(()).unwrap();
        jobs.drain().await.unwrap();
        assert_eq!(ticket.result().await.unwrap(), 7);
        control.drain().unwrap();
    }

    #[tokio::test]
    async fn rejected_control_preparation_returns_terminal_error_and_releases_job_capacity() {
        let control = super::super::ordered::OrderedJobs::new("prepared-error", 1).unwrap();
        let jobs = Jobs::new(Handle::current(), 1);
        control.close();
        let ticket = jobs
            .spawn_prepared(
                &control,
                || Ok(()),
                |prepared| async { prepared?.result().await },
            )
            .unwrap();
        assert!(matches!(ticket.result().await, Err(AppError::Closing)));
        assert_eq!(
            jobs.spawn(async { Ok(42) })
                .unwrap()
                .result()
                .await
                .unwrap(),
            42
        );
        jobs.drain().await.unwrap();
        control.drain().unwrap();
    }

    #[tokio::test]
    async fn accepted_supervisor_persists_terminal_state_during_close_without_a_waiter() {
        let jobs = Jobs::new(Handle::current(), 1);
        let cancel = jobs.cancellation();
        let persisted = Arc::new(AtomicBool::new(false));
        let written = persisted.clone();
        drop(
            jobs.spawn_drain(async move {
                cancel.cancelled().await;
                tokio::task::yield_now().await;
                written.store(true, Ordering::Release);
                Ok(())
            })
            .unwrap(),
        );
        jobs.close();
        jobs.drain().await.unwrap();
        assert!(persisted.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn admission_is_bounded_and_every_accepted_async_job_gets_a_terminal_reply() {
        let jobs = Jobs::new(Handle::current(), 1);
        let pending = jobs
            .spawn(std::future::pending::<Result<(), AppError>>())
            .unwrap();
        assert!(matches!(jobs.spawn(async { Ok(()) }), Err(AppError::Busy)));
        jobs.close();
        assert!(matches!(
            jobs.spawn(async { Ok(()) }),
            Err(AppError::Closing)
        ));
        assert!(matches!(pending.result().await, Err(AppError::Cancelled)));
        jobs.drain().await.unwrap();
    }

    #[tokio::test]
    async fn drain_waits_for_actual_blocking_completion() {
        let jobs = Jobs::new(Handle::current(), 1);
        let (started, start) = oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let finished = Arc::new(AtomicBool::new(false));
        let completed = finished.clone();
        let ticket = jobs
            .spawn_blocking(move |cancel| {
                started.send(()).unwrap();
                wait.recv().unwrap();
                assert!(cancel.is_cancelled());
                completed.store(true, Ordering::Release);
                Ok(42)
            })
            .unwrap();
        start.await.unwrap();
        jobs.close();
        assert!(!finished.load(Ordering::Acquire));
        release.send(()).unwrap();
        jobs.drain().await.unwrap();
        assert!(finished.load(Ordering::Acquire));
        assert_eq!(ticket.result().await.unwrap(), 42);
    }

    #[tokio::test]
    async fn cancellation_drops_async_io_before_late_publication() {
        let jobs = Jobs::new(Handle::current(), 1);
        let (started, start) = oneshot::channel();
        let (_release, wait) = oneshot::channel::<()>();
        let published = Arc::new(AtomicBool::new(false));
        let publication = published.clone();
        let ticket = jobs
            .spawn(async move {
                started.send(()).unwrap();
                wait.await.unwrap();
                publication.store(true, Ordering::Release);
                Ok(())
            })
            .unwrap();
        start.await.unwrap();
        jobs.drain().await.unwrap();
        assert!(matches!(ticket.result().await, Err(AppError::Cancelled)));
        assert!(!published.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn worker_panic_is_reported_to_ticket_and_shutdown() {
        let jobs = Jobs::new(Handle::current(), 1);
        let ticket = jobs
            .spawn_blocking::<(), _>(|_| panic!("fixture panic"))
            .unwrap();
        assert!(matches!(
            ticket.result().await,
            Err(AppError::WorkerTerminated("Application"))
        ));
        assert!(matches!(jobs.drain().await, Err(AppError::Failed(_))));
    }

    #[tokio::test]
    async fn async_worker_panic_does_not_close_admission() {
        let jobs = Jobs::new(Handle::current(), 1);
        let failed = jobs
            .spawn::<(), _>(async { panic!("fixture panic") })
            .unwrap();
        assert!(matches!(
            failed.result().await,
            Err(AppError::WorkerTerminated("Application"))
        ));
        // The next admission reaps the failed task, then accepts fresh work.
        let next = jobs.spawn(async { Ok(42) }).unwrap();
        assert_eq!(next.result().await.unwrap(), 42);
        assert!(!jobs.cancellation().is_cancelled());
        assert!(matches!(jobs.drain().await, Err(AppError::Failed(_))));
    }

    #[test]
    fn accepted_blocking_persistence_is_not_discarded_before_worker_start() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let jobs = Jobs::new(runtime.handle().clone(), 2);
        let (release, wait) = std::sync::mpsc::channel();
        let (started, start) = std::sync::mpsc::channel();
        let first = jobs
            .spawn_blocking(move |_| {
                started.send(()).unwrap();
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        start.recv().unwrap();
        let committed = Arc::new(AtomicBool::new(false));
        let published = Arc::clone(&committed);
        let second = jobs
            .spawn_blocking(move |cancel| {
                assert!(cancel.is_cancelled());
                published.store(true, Ordering::Release);
                Ok(())
            })
            .unwrap();
        jobs.close();
        release.send(()).unwrap();
        runtime.block_on(jobs.drain()).unwrap();
        first.blocking_result().unwrap();
        second.blocking_result().unwrap();
        assert!(committed.load(Ordering::Acquire));
    }
}

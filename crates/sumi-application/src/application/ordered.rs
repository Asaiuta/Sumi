//! Bounded FIFO mutations with independent terminal replies. Accepted work drains
//! on close; dropping the caller's ticket never cancels a persistent mutation.

use super::{jobs::Ticket, AppError};
use crossbeam::channel::{bounded, Sender, TrySendError};
use parking_lot::Mutex;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
    thread::{self, JoinHandle},
};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};

type Work = Box<dyn FnOnce() + Send>;

struct Admission {
    sender: Option<Sender<Work>>,
    next_id: u64,
}

pub(crate) struct OrderedJobs {
    admission: Mutex<Admission>,
    capacity: Arc<Semaphore>,
    worker: Mutex<Option<JoinHandle<()>>>,
    failure: Arc<Mutex<Option<AppError>>>,
}

impl OrderedJobs {
    pub fn new(name: &str, capacity: usize) -> Result<Self, AppError> {
        let (sender, receiver) = bounded::<Work>(capacity);
        let failure = Arc::new(Mutex::new(None));
        let worker = thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                while let Ok(work) = receiver.recv() {
                    work();
                }
            })
            .map_err(|error| AppError::Failed(format!("Start {name}: {error}")))?;
        Ok(Self {
            admission: Mutex::new(Admission {
                sender: Some(sender),
                next_id: 1,
            }),
            capacity: Arc::new(Semaphore::new(capacity)),
            worker: Mutex::new(Some(worker)),
            failure,
        })
    }

    pub fn submit<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let permit = Arc::clone(&self.capacity)
            .try_acquire_owned()
            .map_err(|error| {
                if error == tokio::sync::TryAcquireError::Closed {
                    AppError::Closing
                } else {
                    AppError::Busy
                }
            })?;
        self.submit_with_permit(permit, operation)
    }

    /// Internal producers can await space instead of losing required effects.
    pub async fn submit_wait<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let permit = Arc::clone(&self.capacity)
            .acquire_owned()
            .await
            .map_err(|_| AppError::Closing)?;
        self.submit_with_permit(permit, operation)
    }

    fn submit_with_permit<T: Send + 'static>(
        &self,
        permit: OwnedSemaphorePermit,
        operation: impl FnOnce() -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let mut admission = self.admission.lock();
        let sender = admission.sender.as_ref().ok_or(AppError::Closing)?;
        let id = admission.next_id;
        let (reply, result) = oneshot::channel();
        let failure = Arc::clone(&self.failure);
        let work = Box::new(move || {
            let outcome = catch_unwind(AssertUnwindSafe(operation)).unwrap_or_else(|_| {
                let error = AppError::Failed(format!("Ordered operation {id} panicked"));
                failure.lock().get_or_insert_with(|| error.clone());
                Err(error)
            });
            // Completion makes the slot available before waking the caller.
            drop(permit);
            let _ = reply.send(outcome);
        });
        sender.try_send(work).map_err(|error| match error {
            TrySendError::Full(_) => AppError::Busy,
            TrySendError::Disconnected(_) => AppError::Closing,
        })?;
        admission.next_id += 1;
        Ok(Ticket { id, result })
    }

    pub fn close(&self) {
        self.admission.lock().sender.take();
        self.capacity.close();
    }

    /// Actual join, called only by the lifetime owner on a background thread.
    pub fn drain(&self) -> Result<(), AppError> {
        self.close();
        if let Some(worker) = self.worker.lock().take() {
            if worker.join().is_err() {
                self.failure
                    .lock()
                    .get_or_insert_with(|| AppError::Failed("Ordered worker panicked".into()));
            }
        }
        self.failure.lock().take().map_or(Ok(()), Err)
    }
}

impl Drop for OrderedJobs {
    fn drop(&mut self) {
        if let Err(error) = self.drain() {
            log::error!("{error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn fifo_survives_dropped_replies_and_close_drains_accepted_mutations() {
        let jobs = OrderedJobs::new("ordered-test", 3).unwrap();
        let values = Arc::new(Mutex::new(Vec::new()));
        let (release, wait) = mpsc::channel();
        let first = jobs
            .submit(move || {
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        for value in [1, 2] {
            let values = Arc::clone(&values);
            drop(
                jobs.submit(move || {
                    values.lock().push(value);
                    Ok(())
                })
                .unwrap(),
            );
        }
        assert!(matches!(jobs.submit(|| Ok(())), Err(AppError::Busy)));
        jobs.close();
        assert!(matches!(jobs.submit(|| Ok(())), Err(AppError::Closing)));
        release.send(()).unwrap();
        first.blocking_result().unwrap();
        jobs.drain().unwrap();
        assert_eq!(*values.lock(), [1, 2]);
    }

    #[test]
    fn panic_has_terminal_reply_and_does_not_strand_following_operations() {
        let jobs = OrderedJobs::new("ordered-panic", 2).unwrap();
        let panicked = jobs.submit::<()>(|| panic!("test panic")).unwrap();
        let next = jobs.submit(|| Ok(42)).unwrap();
        assert!(matches!(
            panicked.blocking_result(),
            Err(AppError::Failed(_))
        ));
        assert_eq!(next.blocking_result().unwrap(), 42);
        assert!(jobs.drain().is_err());
    }

    #[tokio::test]
    async fn blocked_internal_admission_wakes_on_close() {
        let jobs = OrderedJobs::new("ordered-close", 1).unwrap();
        let (release, wait) = mpsc::channel();
        let ticket = jobs
            .submit(move || {
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        let waiting = jobs.submit_wait(|| Ok(()));
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut waiting)
                .await
                .is_err()
        );
        jobs.close();
        assert!(matches!(waiting.await, Err(AppError::Closing)));
        release.send(()).unwrap();
        ticket.result().await.unwrap();
        jobs.drain().unwrap();
    }
}

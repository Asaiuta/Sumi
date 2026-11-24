//! Owned non-realtime work. Reservations bound actual threads, including cancelled
//! work that has not exited yet. No method is called from an audio callback.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};

use parking_lot::{Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Decode,
    Preload,
    Loudness,
}

struct Worker {
    kind: Kind,
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
struct State {
    closed: bool,
    workers: Vec<Worker>,
    failure: Option<String>,
}

#[derive(Default)]
pub(super) struct Workers(Mutex<State>);

pub(super) struct Reservation<'a> {
    state: MutexGuard<'a, State>,
    kind: Kind,
    cancel: Arc<AtomicBool>,
}

impl Workers {
    pub fn reserve(&self, kind: Kind) -> Result<Reservation<'_>, String> {
        let mut state = self.0.lock();
        if state.closed {
            return Err("Player workers are closing".into());
        }
        let mut index = 0;
        while index < state.workers.len() {
            if state.workers[index].thread.is_finished() {
                let worker = state.workers.swap_remove(index);
                if worker.thread.join().is_err() {
                    state
                        .failure
                        .get_or_insert_with(|| format!("Player {:?} worker panicked", worker.kind));
                }
            } else {
                index += 1;
            }
        }
        // One replacement may start while its cancelled predecessor unwinds.
        // A third must wait: cancellation does not free capacity prematurely.
        if state
            .workers
            .iter()
            .filter(|worker| worker.kind == kind)
            .count()
            >= 2
        {
            return Err(format!("Player {kind:?} workers are busy"));
        }
        for worker in &state.workers {
            if worker.kind == kind || kind == Kind::Decode {
                worker.cancel.store(true, Ordering::Release);
            }
        }
        Ok(Reservation {
            state,
            kind,
            cancel: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn cancel(&self, kind: Kind) {
        for worker in &self.0.lock().workers {
            if worker.kind == kind {
                worker.cancel.store(true, Ordering::Release);
            }
        }
    }

    /// Threads of `kind` that have not exited. Unlike `join`, this does not
    /// cancel them.
    #[cfg(test)]
    pub fn running(&self, kind: Kind) -> usize {
        self.0
            .lock()
            .workers
            .iter()
            .filter(|worker| worker.kind == kind && !worker.thread.is_finished())
            .count()
    }

    pub fn close(&self) {
        let mut state = self.0.lock();
        state.closed = true;
        for worker in &state.workers {
            worker.cancel.store(true, Ordering::Release);
        }
    }

    /// The owner calls this after stopping submission sources, off UI/executors.
    pub fn join(&self) -> Result<(), String> {
        self.close();
        let (workers, mut failure) = {
            let mut state = self.0.lock();
            (std::mem::take(&mut state.workers), state.failure.take())
        };
        for worker in workers {
            if worker.thread.join().is_err() {
                failure.get_or_insert_with(|| format!("Player {:?} worker panicked", worker.kind));
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl Reservation<'_> {
    pub fn cancellation(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    pub fn spawn(mut self, operation: impl FnOnce() + Send + 'static) -> Result<(), String> {
        let thread = thread::Builder::new()
            .name(format!("sumi-{:?}", self.kind).to_lowercase())
            .spawn(operation)
            .map_err(|error| format!("Start player {:?} worker: {error}", self.kind))?;
        self.state.workers.push(Worker {
            kind: self.kind,
            cancel: self.cancel,
            thread,
        });
        Ok(())
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            log::error!("{error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn cancellation_does_not_release_capacity_until_threads_exit() {
        let workers = Workers::default();
        let first = workers.reserve(Kind::Decode).unwrap();
        let cancelled = first.cancellation();
        let (release, wait) = mpsc::channel();
        first
            .spawn(move || {
                wait.recv().unwrap();
            })
            .unwrap();
        let second = workers.reserve(Kind::Decode).unwrap();
        assert!(cancelled.load(Ordering::Acquire));
        let (release_second, wait_second) = mpsc::channel();
        second
            .spawn(move || {
                wait_second.recv().unwrap();
            })
            .unwrap();
        assert!(workers.reserve(Kind::Decode).is_err());
        workers.close();
        assert!(workers.reserve(Kind::Preload).is_err());
        release.send(()).unwrap();
        release_second.send(()).unwrap();
        workers.join().unwrap();
    }

    #[test]
    fn join_waits_for_actual_exit_and_reports_panics() {
        let workers = Arc::new(Workers::default());
        let reservation = workers.reserve(Kind::Preload).unwrap();
        let cancel = reservation.cancellation();
        let (release, wait) = mpsc::channel();
        reservation
            .spawn(move || {
                wait.recv().unwrap();
            })
            .unwrap();
        let (done, complete) = mpsc::channel();
        let owner = Arc::clone(&workers);
        let joiner = thread::spawn(move || done.send(owner.join()).unwrap());
        while !cancel.load(Ordering::Acquire) {
            thread::yield_now();
        }
        assert!(complete.recv_timeout(Duration::from_millis(20)).is_err());
        release.send(()).unwrap();
        complete
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        joiner.join().unwrap();

        let workers = Workers::default();
        workers
            .reserve(Kind::Loudness)
            .unwrap()
            .spawn(|| panic!("test worker"))
            .unwrap();
        assert!(workers.join().unwrap_err().contains("Loudness"));
    }
}

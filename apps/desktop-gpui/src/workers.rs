use std::sync::Mutex;
use std::thread::{self, JoinHandle};
pub struct Workers {
    executor: tokio::runtime::Handle,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    handles: Mutex<Vec<JoinHandle<()>>>,
    shutdown: Mutex<Shutdown>,
}
#[derive(Default)]
struct Shutdown {
    requested: bool,
    callbacks: Vec<Box<dyn Fn() + Send + Sync>>,
}
impl Workers {
    pub fn new(executor: tokio::runtime::Handle) -> Self {
        Self {
            executor,
            tasks: Mutex::new(Vec::new()),
            handles: Mutex::new(Vec::new()),
            shutdown: Mutex::new(Shutdown::default()),
        }
    }

    pub fn spawn_task(&self, operation: impl std::future::Future<Output = ()> + Send + 'static) {
        self.tasks
            .lock()
            .expect("worker registry poisoned")
            .push(self.executor.spawn(operation));
    }

    pub fn on_shutdown(&self, cancel: impl Fn() + Send + Sync + 'static) {
        let mut shutdown = self.shutdown.lock().expect("worker registry poisoned");
        if shutdown.requested {
            drop(shutdown);
            cancel();
        } else {
            shutdown.callbacks.push(Box::new(cancel));
        }
    }
    pub fn spawn(
        &self,
        name: &str,
        operation: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<()> {
        let shutdown = self.shutdown.lock().expect("worker registry poisoned");
        if shutdown.requested {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "desktop workers are shutting down",
            ));
        }
        let worker = thread::Builder::new().name(name.into()).spawn(operation)?;
        let mut handles = self.handles.lock().expect("worker registry poisoned");
        handles.retain(|handle| !handle.is_finished());
        handles.push(worker);
        drop(handles);
        drop(shutdown);
        Ok(())
    }
    pub fn request_shutdown(&self) {
        let callbacks = {
            let mut shutdown = self.shutdown.lock().expect("worker registry poisoned");
            if shutdown.requested {
                return;
            }
            shutdown.requested = true;
            std::mem::take(&mut shutdown.callbacks)
        };
        for cancel in callbacks {
            cancel();
        }
    }
    pub fn join(&self) -> anyhow::Result<()> {
        self.request_shutdown();
        let mut failed = false;
        let tasks = std::mem::take(&mut *self.tasks.lock().expect("worker registry poisoned"));
        for task in tasks {
            // The application owner may finish shutdown first, cancelling its
            // executor's remaining adapter tasks. Await the terminal receipt.
            if let Err(error) = futures_lite::future::block_on(task) {
                failed |= !error.is_cancelled();
            }
        }
        let handles = std::mem::take(&mut *self.handles.lock().expect("worker registry poisoned"));
        for handle in handles {
            failed |= handle.join().is_err();
        }
        anyhow::ensure!(
            !failed,
            "A desktop projection worker failed during shutdown"
        );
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
    use super::Workers;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn shutdown_callbacks_run_once_across_request_join_and_drop() {
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let workers = Workers::new(runtime.handle().clone());
        let callback_calls = calls.clone();
        workers.on_shutdown(move || {
            callback_calls.fetch_add(1, Ordering::SeqCst);
        });

        workers.request_shutdown();
        workers.request_shutdown();
        workers.join().unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let late_calls = calls.clone();
        workers.on_shutdown(move || {
            late_calls.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn registered_threads_are_joined_after_shutdown_and_rejected_afterward() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let workers = Workers::new(runtime.handle().clone());
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_completed = completed.clone();
        workers
            .spawn("workers-join-test", move || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                thread_completed.store(true, Ordering::Release);
            })
            .unwrap();

        workers.join().unwrap();

        assert!(completed.load(Ordering::Acquire));
        assert!(workers.spawn("workers-late-test", || {}).is_err());
    }
}

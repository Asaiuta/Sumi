use std::{
    sync::Mutex,
    thread::{self, JoinHandle},
};
#[derive(Default)]
pub struct Workers {
    handles: Mutex<Vec<JoinHandle<()>>>,
    cancellation: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
}
impl Workers {
    pub fn on_shutdown(&self, cancel: impl Fn() + Send + Sync + 'static) {
        self.cancellation
            .lock()
            .expect("worker registry poisoned")
            .push(Box::new(cancel));
    }
    pub fn spawn(
        &self,
        name: &str,
        operation: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<()> {
        let worker = thread::Builder::new().name(name.into()).spawn(operation)?;
        self.handles
            .lock()
            .expect("worker registry poisoned")
            .push(worker);
        Ok(())
    }
    pub fn request_shutdown(&self) {
        for cancel in self
            .cancellation
            .lock()
            .expect("worker registry poisoned")
            .iter()
        {
            cancel();
        }
    }
    pub fn join(&self) -> anyhow::Result<()> {
        self.request_shutdown();
        let handles = std::mem::take(&mut *self.handles.lock().expect("worker registry poisoned"));
        let mut failed = false;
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

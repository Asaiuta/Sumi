use std::cell::Cell;

use parking_lot::RwLock;

/// A callback can close its own window while temporarily taken out of its slot.
/// Retirement must also prevent that in-flight callback from being restored.
pub(crate) struct WindowCallback<T> {
    value: Cell<Option<T>>,
    retired: Cell<bool>,
}

impl<T> Default for WindowCallback<T> {
    fn default() -> Self {
        Self {
            value: Cell::new(None),
            retired: Cell::new(false),
        }
    }
}

impl<T> WindowCallback<T> {
    pub(crate) fn take(&self) -> Option<T> {
        self.value.take()
    }

    pub(crate) fn set(&self, value: Option<T>) {
        if !self.retired.get() {
            self.value.set(value);
        }
    }

    pub(crate) fn retire(&self) {
        self.retired.set(true);
        self.value.take();
    }

    pub(crate) fn is_retired(&self) -> bool {
        self.retired.get()
    }
}

/// Serializes background invalidation with the beginning of native destruction.
/// Never hold this gate across DestroyWindow or a synchronous UI message.
pub(crate) struct RedrawGate(RwLock<bool>);

impl Default for RedrawGate {
    fn default() -> Self {
        Self(RwLock::new(true))
    }
}

impl RedrawGate {
    pub(crate) fn while_live(&self, redraw: impl FnOnce()) {
        let live = self.0.read();
        if *live {
            redraw();
        }
    }

    pub(crate) fn retire(&self) {
        *self.0.write() = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, mpsc};

    #[test]
    fn closing_inside_callback_cannot_resurrect_it() {
        let slot = std::rc::Rc::new(WindowCallback::<Box<dyn Fn()>>::default());
        let captured = slot.clone();
        slot.set(Some(Box::new(move || captured.retire())));
        let callback = slot.take().unwrap();
        callback();
        slot.set(Some(callback));
        assert!(slot.take().is_none());
    }

    #[test]
    fn retiring_drops_pending_callback_and_rejects_new_registration() {
        let value = std::rc::Rc::new(());
        let slot = WindowCallback::default();
        slot.set(Some(value.clone()));
        slot.retire();
        slot.set(Some(value.clone()));
        assert!(slot.take().is_none());
        assert_eq!(std::rc::Rc::strong_count(&value), 1);
    }

    #[test]
    fn retirement_drains_in_flight_redraw_and_rejects_later_redraws() {
        let gate = Arc::new(RedrawGate::default());
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (retired_tx, retired_rx) = mpsc::channel();
        let worker_gate = gate.clone();
        let worker = std::thread::spawn(move || {
            worker_gate.while_live(|| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        });
        started_rx.recv().unwrap();
        assert!(gate.0.try_write().is_none());
        let retiring_gate = gate.clone();
        let retiring = std::thread::spawn(move || {
            retiring_gate.retire();
            retired_tx.send(()).unwrap();
        });
        assert!(retired_rx.try_recv().is_err());
        release_tx.send(()).unwrap();
        worker.join().unwrap();
        retired_rx.recv().unwrap();
        retiring.join().unwrap();
        gate.while_live(|| panic!("redraw after native destruction began"));
        gate.retire(); // Repeated native/app closure remains safe.
    }
}

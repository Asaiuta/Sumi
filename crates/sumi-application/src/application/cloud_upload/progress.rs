//! Upload byte accounting and throttled queue notifications.
use parking_lot::Mutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

const NOTIFY_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone)]
pub(super) struct Progress(Arc<State>);

struct State {
    sent: AtomicU64,
    changed: watch::Sender<u64>,
    last_notification: Mutex<Option<Instant>>,
}

impl Progress {
    pub(super) fn new(changed: watch::Sender<u64>) -> Self {
        Self(Arc::new(State {
            sent: AtomicU64::new(0),
            changed,
            last_notification: Mutex::new(None),
        }))
    }

    pub(super) fn sent(&self) -> u64 {
        self.0.sent.load(Ordering::Relaxed)
    }

    pub(super) fn record_bytes(&self, count: u64, total: u64) {
        self.record_at(count, total, Instant::now());
    }

    fn record_at(&self, count: u64, total: u64, now: Instant) {
        let sent = self.0.sent.fetch_add(count, Ordering::Relaxed) + count;
        let mut last = self.0.last_notification.lock();
        if last.is_none_or(|last| now.duration_since(last) >= NOTIFY_INTERVAL) || sent >= total {
            self.0
                .changed
                .send_modify(|revision| *revision = revision.wrapping_add(1));
            *last = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_are_throttled_without_losing_bytes_or_the_final_update() {
        let (changed, mut receiver) = watch::channel(0);
        let progress = Progress::new(changed);
        let start = Instant::now();
        progress.record_at(10, 40, start);
        assert_eq!(*receiver.borrow_and_update(), 1);

        progress.record_at(10, 40, start + Duration::from_millis(50));
        assert_eq!(progress.sent(), 20);
        assert!(!receiver.has_changed().unwrap());

        progress.record_at(10, 40, start + NOTIFY_INTERVAL);
        assert_eq!(*receiver.borrow_and_update(), 2);

        progress.record_at(10, 40, start + NOTIFY_INTERVAL + Duration::from_millis(1));
        assert_eq!(progress.sent(), 40);
        assert_eq!(*receiver.borrow_and_update(), 3);
    }
}

use std::time::{Duration, Instant};

pub(super) struct OutputWatchdog {
    heartbeat: u64,
    last_activity: Instant,
    retries: u8,
}

impl OutputWatchdog {
    pub(super) fn new() -> Self {
        Self {
            heartbeat: 0,
            last_activity: Instant::now(),
            retries: 0,
        }
    }

    pub(super) fn started(&mut self, now: Instant) {
        self.last_activity = now;
    }

    pub(super) fn stalled(&mut self, active: bool, heartbeat: u64, now: Instant) -> bool {
        if !active || self.heartbeat != heartbeat {
            self.heartbeat = heartbeat;
            self.last_activity = now;
            self.retries = 0;
            return false;
        }
        if now.duration_since(self.last_activity) < Duration::from_secs(2) {
            return false;
        }
        self.last_activity = now;
        self.retries = self.retries.saturating_add(1);
        true
    }

    pub(super) fn retries(&self) -> u8 {
        self.retries
    }
}

#[cfg(test)]
mod tests {
    use super::OutputWatchdog;
    use std::time::{Duration, Instant};

    #[test]
    fn watchdog_covers_midtrack_loss_but_ignores_pause_and_activity() {
        let mut watchdog = OutputWatchdog::new();
        let now = Instant::now();
        assert!(!watchdog.stalled(true, 10, now));
        assert!(!watchdog.stalled(true, 11, now + Duration::from_secs(3)));
        assert!(watchdog.stalled(true, 11, now + Duration::from_secs(6)));
        assert_eq!(watchdog.retries(), 1);
        assert!(!watchdog.stalled(false, 11, now + Duration::from_secs(30)));
        assert!(!watchdog.stalled(true, 11, now + Duration::from_secs(31)));
        assert!(watchdog.stalled(true, 11, now + Duration::from_secs(33)));
    }
}

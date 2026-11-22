//! Coalesced cross-thread notifications. Models own data; subscribers own wakeups.
use async_channel::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

pub const PLAYBACK: u16 = 1;
pub const TRACK: u16 = 2;
pub const CATALOG: u16 = 4;
pub const COVERS: u16 = 8;
pub const LYRICS: u16 = 16;
pub const ARTWORK: u16 = 32;
pub const HISTORY: u16 = 64;
pub const LIKES: u16 = 128;
pub const PLAYLISTS: u16 = 256;
pub const ACCOUNTS: u16 = 512;
pub const PROVIDERS: u16 = 1024;
pub const SETTINGS: u16 = 2048;
/// Transport/output invalidation, excluding periodic position events.
pub const OUTPUT: u16 = 4096;
/// Committed queue rows or cursor changes; excludes position ticks and metadata.
pub const QUEUE: u16 = 8192;
pub const DOWNLOADS: u16 = 16384;

type Subscribers = Vec<(u16, Sender<()>)>;

#[derive(Clone, Default)]
pub struct Updates(Arc<Mutex<Subscribers>>);

impl Updates {
    fn subscribers(&self) -> MutexGuard<'_, Subscribers> {
        self.0.lock().unwrap_or_else(|poison| {
            // Each entry is an independent valid sender/mask. Retain/push cannot
            // leave a cross-entry transaction half-applied; rebuilding playback
            // data would need a separate policy and must not use this recovery.
            log::error!("Recovering poisoned UI subscriber registry");
            self.0.clear_poison();
            poison.into_inner()
        })
    }
    pub fn subscribe(&self, topics: u16) -> Receiver<()> {
        let (sender, receiver) = async_channel::bounded(1);
        // Subscribe before reading the initial snapshot so no publication is lost.
        let _ = sender.try_send(());
        let mut subscribers = self.subscribers();
        subscribers.retain(|(_, sender)| !sender.is_closed());
        subscribers.push((topics, sender));
        receiver
    }

    pub fn publish(&self, topics: u16) {
        self.subscribers().retain(|(mask, sender)| {
            if mask & topics != 0 {
                let _ = sender.try_send(());
            }
            !sender.is_closed()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn poisoned_registry_retains_existing_and_new_subscriber_delivery() {
        let updates = Updates::default();
        let existing = updates.subscribe(TRACK);
        existing.try_recv().unwrap();
        let damaged = updates.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = damaged.0.lock().unwrap();
                panic!("injected registry failure");
            })
            .join()
            .is_err()
        );
        let new = updates.subscribe(TRACK);
        new.try_recv().unwrap();
        updates.publish(TRACK);
        assert!(existing.try_recv().is_ok());
        assert!(new.try_recv().is_ok());
        assert!(!updates.0.is_poisoned());
    }

    #[test]
    fn slow_subscribers_coalesce_without_stealing_other_subscribers_wakeups() {
        let updates = Updates::default();
        let first = updates.subscribe(TRACK);
        let second = updates.subscribe(TRACK);
        let unrelated = updates.subscribe(CATALOG);
        first.try_recv().unwrap();
        second.try_recv().unwrap();
        unrelated.try_recv().unwrap();
        for _ in 0..10_000 {
            updates.publish(TRACK);
        }
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert!(unrelated.is_empty());
        first.try_recv().unwrap();
        updates.publish(TRACK);
        assert_eq!(first.len(), 1);
        drop(first);
        updates.publish(TRACK);
        assert_eq!(updates.0.lock().unwrap().len(), 2);
    }
}

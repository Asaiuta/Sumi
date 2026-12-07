//! Coalesced cross-thread notifications. Models own data; subscribers own wakeups.
use async_channel::{Receiver, Sender};
use gpui_kit::{Context, Task};
use std::{
    ops::Deref,
    sync::{Arc, Mutex, MutexGuard, Weak},
};

pub const PLAYBACK: u32 = 1;
pub const TRACK: u32 = 2;
pub const CATALOG: u32 = 4;
pub const LYRICS: u32 = 16;
pub const ARTWORK: u32 = 32;
pub const HISTORY: u32 = 64;
pub const LIKES: u32 = 128;
pub const PLAYLISTS: u32 = 256;
pub const ACCOUNTS: u32 = 512;
pub const PROVIDERS: u32 = 1024;
pub const SETTINGS: u32 = 2048;
/// Transport/output invalidation, excluding periodic position events.
pub const OUTPUT: u32 = 4096;
/// Committed queue rows or cursor changes; excludes position ticks and metadata.
pub const QUEUE: u32 = 8192;
pub const DOWNLOADS: u32 = 16384;
pub const FEEDBACK: u32 = 32768;
pub const LISTENING: u32 = 1 << 16;
pub const LOCAL_LIKES: u32 = 1 << 17;

type Subscribers = Vec<(u32, Sender<()>)>;

#[derive(Clone, Default)]
pub struct Updates(Arc<Mutex<Subscribers>>);

/// The entity owns the returned task; dropping it cancels a pending receive.
/// Registration stays separate so callers can subscribe before their initial read.
pub fn observe<T: 'static>(
    wakeups: Subscription,
    cx: &Context<T>,
    mut on_wake: impl FnMut(&mut T, &mut Context<T>) + 'static,
) -> Task<()> {
    cx.spawn(async move |entity, cx| {
        while wakeups.recv().await.is_ok() {
            if entity.update(cx, &mut on_wake).is_err() {
                break;
            }
        }
    })
}

/// A wake receiver whose registry entry is removed as soon as its owner drops it.
pub struct Subscription {
    receiver: Receiver<()>,
    sender: async_channel::WeakSender<()>,
    subscribers: Weak<Mutex<Subscribers>>,
}

impl Deref for Subscription {
    type Target = Receiver<()>;

    fn deref(&self) -> &Self::Target {
        &self.receiver
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let (Some(subscribers), Some(sender)) = (self.subscribers.upgrade(), self.sender.upgrade())
        else {
            return;
        };
        let mut subscribers = subscribers.lock().unwrap_or_else(|poison| {
            log::error!("Recovering poisoned UI subscriber registry");
            subscribers.clear_poison();
            poison.into_inner()
        });
        subscribers.retain(|(_, candidate)| !candidate.same_channel(&sender));
    }
}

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
    pub fn subscribe(&self, topics: u32) -> Subscription {
        let (sender, receiver) = async_channel::bounded(1);
        // Subscribe before reading the initial snapshot so no publication is lost.
        let _ = sender.try_send(());
        let mut subscribers = self.subscribers();
        subscribers.retain(|(_, sender)| !sender.is_closed());
        let weak_sender = sender.downgrade();
        subscribers.push((topics, sender));
        Subscription {
            receiver,
            sender: weak_sender,
            subscribers: Arc::downgrade(&self.0),
        }
    }

    pub fn publish(&self, topics: u32) {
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
    fn dropping_the_last_publisher_closes_subscriber_wakeups() {
        let changes = Updates::default().subscribe(TRACK);
        assert_eq!(changes.try_recv(), Ok(()));
        assert_eq!(changes.try_recv(), Err(async_channel::TryRecvError::Closed));
    }

    #[test]
    fn dropping_during_publication_keeps_other_subscribers_registered() {
        let updates = Updates::default();
        let removed = updates.subscribe(TRACK);
        let retained = updates.subscribe(TRACK);
        removed.try_recv().unwrap();
        retained.try_recv().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let publisher = {
            let updates = updates.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..1_000 {
                    updates.publish(TRACK);
                }
            })
        };
        barrier.wait();
        drop(removed);
        publisher.join().unwrap();
        updates.publish(TRACK);
        assert_eq!(updates.0.lock().unwrap().len(), 1);
        assert!(retained.try_recv().is_ok());
    }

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
        assert_eq!(updates.0.lock().unwrap().len(), 2);
        updates.publish(TRACK);
        assert_eq!(updates.0.lock().unwrap().len(), 2);
    }
}

//! Coalesced domain revisions. Register before reading the initial revision so
//! a racing publication is visible either initially or through `changed`.
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Revisions {
    pub sequence: u64,
    pub transport: u64,
    pub clock: u64,
    pub settings: u64,
    pub queue: u64,
    pub catalog: u64,
    pub playlists: u64,
    pub likes: u64,
    pub history: u64,
    pub listening: u64,
    pub accounts: u64,
    pub analysis: u64,
    pub providers: u64,
}

#[derive(Clone, Copy)]
pub enum Domain {
    Transport,
    Clock,
    Settings,
    Queue,
    Catalog,
    Playlists,
    Likes,
    History,
    Listening,
    Accounts,
    Analysis,
    Providers,
}

pub(crate) struct Changes(watch::Sender<Revisions>);

impl Default for Changes {
    fn default() -> Self {
        Self(watch::channel(Revisions::default()).0)
    }
}

impl Changes {
    /// Off realtime only. Call after the state/persistence change is visible.
    pub fn publish(&self, domains: &[Domain]) {
        if domains.is_empty() {
            return;
        }
        self.0.send_modify(|revisions| {
            revisions.sequence += 1;
            let sequence = revisions.sequence;
            for domain in domains {
                *match domain {
                    Domain::Transport => &mut revisions.transport,
                    Domain::Clock => &mut revisions.clock,
                    Domain::Settings => &mut revisions.settings,
                    Domain::Queue => &mut revisions.queue,
                    Domain::Catalog => &mut revisions.catalog,
                    Domain::Playlists => &mut revisions.playlists,
                    Domain::Likes => &mut revisions.likes,
                    Domain::History => &mut revisions.history,
                    Domain::Listening => &mut revisions.listening,
                    Domain::Accounts => &mut revisions.accounts,
                    Domain::Analysis => &mut revisions.analysis,
                    Domain::Providers => &mut revisions.providers,
                } = sequence;
            }
        });
    }

    pub fn subscribe(&self) -> Subscription {
        let mut receiver = self.0.subscribe();
        let initial = *receiver.borrow_and_update();
        Subscription { initial, receiver }
    }
}

/// Dirty revisions request one coalesced typed query for the affected domain.
/// Terminal operation replies use tickets, independent of this subscription.
pub struct Subscription {
    pub initial: Revisions,
    receiver: watch::Receiver<Revisions>,
}

impl Subscription {
    pub async fn changed(&mut self) -> Result<Revisions, super::AppError> {
        self.receiver
            .changed()
            .await
            .map_err(|_| super::AppError::Closing)?;
        Ok(*self.receiver.borrow_and_update())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[tokio::test]
    async fn subscribe_race_and_lag_retain_latest_independent_domains() {
        for _ in 0..64 {
            let changes = Arc::new(Changes::default());
            let barrier = Arc::new(Barrier::new(2));
            let writer = {
                let changes = changes.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..500 {
                        changes.publish(&[Domain::Catalog]);
                    }
                    changes.publish(&[Domain::Playlists, Domain::Likes]);
                })
            };
            barrier.wait();
            let mut subscription = changes.subscribe();
            writer.join().unwrap();
            let mut latest = subscription.initial;
            while latest.sequence < 501 {
                latest =
                    tokio::time::timeout(std::time::Duration::from_secs(1), subscription.changed())
                        .await
                        .unwrap()
                        .unwrap();
            }
            assert_eq!(latest.catalog, 500);
            assert_eq!(latest.playlists, 501);
            assert_eq!(latest.likes, 501);
            assert_eq!(latest.transport, 0);
        }
    }

    #[tokio::test]
    async fn state_survives_zero_subscribers_and_close_is_observable() {
        let changes = Changes::default();
        changes.publish(&[Domain::Accounts, Domain::Analysis, Domain::Providers]);
        let mut subscription = changes.subscribe();
        assert_eq!(subscription.initial.accounts, 1);
        drop(changes);
        assert_eq!(
            subscription.changed().await,
            Err(super::super::AppError::Closing)
        );
    }
}

//! Coalesced domain revisions. Register before reading the initial revision so
//! a racing publication is visible either initially or through `changed`.
use super::messages::Event;
use std::collections::HashMap;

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
    pub downloads: u64,
    pub metadata: u64,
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
    Downloads,
    Metadata,
}

#[derive(Clone, Debug)]
pub struct QueueProjectionDelta {
    pub from_revision: u64,
    pub revision: u64,
    pub entries: Vec<crate::app_database::QueueEntryRecord>,
}

#[derive(Clone, Debug)]
struct PendingQueueProjectionDelta {
    from_revision: u64,
    revision: u64,
    entries: HashMap<i64, crate::app_database::QueueEntryRecord>,
}

pub(crate) struct Changes {
    events: tokio::sync::broadcast::Sender<Event>,
    revisions: watch::Sender<Revisions>,
    queue_delta: parking_lot::Mutex<Option<PendingQueueProjectionDelta>>,
}

impl Default for Changes {
    fn default() -> Self {
        Self {
            events: super::messages::channel(),
            revisions: watch::channel(Revisions::default()).0,
            queue_delta: parking_lot::Mutex::new(None),
        }
    }
}

impl Changes {
    pub(crate) fn publish_event(&self, event: Event) {
        let domains: &[Domain] = match &event {
            Event::LoadComplete { .. } | Event::TrackChanged(_) => {
                &[Domain::Transport, Domain::Clock, Domain::Catalog]
            }
            Event::LoadError(_) => &[Domain::Transport],
            Event::Play { .. }
            | Event::Pause { .. }
            | Event::Stop { .. }
            | Event::PlaybackEnded(_) => &[Domain::Transport, Domain::Clock],
            Event::Position { .. } => &[Domain::Clock],
            Event::Seek { .. } => &[Domain::Transport, Domain::Clock],
            Event::QueueUpdated | Event::PreloadReset => &[Domain::Queue],
            Event::HistoryUpdated(_) => &[Domain::History, Domain::Listening],
            Event::LikesUpdated => &[Domain::Likes],
            Event::SettingsChanged(_) => &[Domain::Settings],
        };
        self.publish(domains);
        let _ = self.events.send(event);
    }

    pub(crate) fn subscribe_events(&self) -> tokio::sync::broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    #[cfg(test)]
    pub(crate) fn event_receiver_count(&self) -> usize {
        self.events.receiver_count()
    }

    /// Queue callers have already published either a delta or full revision.
    pub(crate) fn notify_queue_updated(&self) {
        let _ = self.events.send(Event::QueueUpdated);
    }

    /// Off realtime only. Call after the state/persistence change is visible.
    pub fn publish(&self, domains: &[Domain]) {
        self.publish_inner(domains, None);
    }

    pub fn publish_queue_delta(
        &self,
        from_revision: u64,
        entries: Vec<crate::app_database::QueueEntryRecord>,
    ) -> bool {
        self.publish_inner(&[Domain::Queue], Some((from_revision, entries)))
            .1
    }

    fn publish_inner(
        &self,
        domains: &[Domain],
        queue_delta: Option<(u64, Vec<crate::app_database::QueueEntryRecord>)>,
    ) -> (u64, bool) {
        if domains.is_empty() {
            return (self.snapshot().queue, false);
        }
        let queue_changed = domains.iter().any(|domain| matches!(domain, Domain::Queue));
        let mut queue_revision = 0;
        let mut delta_accepted = false;
        self.revisions.send_modify(|revisions| {
            let previous_queue_revision = revisions.queue;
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
                    Domain::Downloads => &mut revisions.downloads,
                    Domain::Metadata => &mut revisions.metadata,
                } = sequence;
            }
            if queue_changed {
                queue_revision = revisions.queue;
                let delta = queue_delta
                    .filter(|(from_revision, _)| *from_revision == previous_queue_revision);
                delta_accepted = delta.is_some();
                let mut pending = self.queue_delta.lock();
                match delta {
                    Some((from_revision, entries)) => {
                        if let Some(current) = pending
                            .as_mut()
                            .filter(|current| current.revision == from_revision)
                        {
                            current.revision = queue_revision;
                            current
                                .entries
                                .extend(entries.into_iter().map(|entry| (entry.entry_id, entry)));
                        } else {
                            *pending = Some(PendingQueueProjectionDelta {
                                from_revision,
                                revision: queue_revision,
                                entries: entries
                                    .into_iter()
                                    .map(|entry| (entry.entry_id, entry))
                                    .collect(),
                            });
                        }
                    }
                    None => *pending = None,
                }
            }
        });
        (queue_revision, delta_accepted)
    }

    pub fn snapshot(&self) -> Revisions {
        *self.revisions.borrow()
    }

    pub fn queue_delta(&self, from_revision: u64, revision: u64) -> Option<QueueProjectionDelta> {
        self.queue_delta
            .lock()
            .as_ref()
            .filter(|delta| delta.from_revision == from_revision && delta.revision == revision)
            .map(|delta| QueueProjectionDelta {
                from_revision: delta.from_revision,
                revision: delta.revision,
                entries: delta.entries.values().cloned().collect(),
            })
    }

    pub fn subscribe(&self) -> Subscription {
        let mut receiver = self.revisions.subscribe();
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
    use crate::app_database::{QueueEntrySource, QueueEntryStatus, QueueSourceAccess};
    use std::sync::{Arc, Barrier};

    fn queue_entry(entry_id: i64, title: &str) -> crate::app_database::QueueEntryRecord {
        crate::app_database::QueueEntryRecord {
            queue_id: "active".to_string(),
            entry_id,
            position_index: entry_id,
            shuffle_index: None,
            source: QueueEntrySource::Path {
                path: format!("{title}.wav"),
                access: QueueSourceAccess::Public,
                online: None,
            },
            media_id: None,
            status: QueueEntryStatus::Queued,
            added_at_epoch_secs: 0,
            updated_at_epoch_secs: 0,
            title: Some(title.to_string()),
            artist: None,
            album: None,
            duration_secs: None,
            has_cover_art: false,
            external_artwork_url: None,
        }
    }

    #[test]
    fn queue_delta_chains_across_unrelated_revisions_and_merges_rows() {
        let changes = Changes::default();
        assert!(changes.publish_queue_delta(0, vec![queue_entry(1, "old")]));
        let first_queue_revision = changes.snapshot().queue;
        let mut events = changes.subscribe_events();
        changes.notify_queue_updated();
        assert!(matches!(events.try_recv().unwrap(), Event::QueueUpdated));
        assert_eq!(changes.snapshot().queue, first_queue_revision);
        assert!(changes.queue_delta(0, first_queue_revision).is_some());

        changes.publish(&[Domain::Transport]);

        assert!(changes.publish_queue_delta(
            first_queue_revision,
            vec![queue_entry(1, "updated"), queue_entry(2, "new")],
        ));
        let revision = changes.snapshot().queue;
        let delta = changes.queue_delta(0, revision).unwrap();

        assert_eq!(delta.entries.len(), 2);
        assert_eq!(
            delta
                .entries
                .iter()
                .find(|entry| entry.entry_id == 1)
                .and_then(|entry| entry.title.as_deref()),
            Some("updated")
        );
        assert!(delta.entries.iter().any(|entry| entry.entry_id == 2));
    }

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
        assert!(matches!(
            subscription.changed().await,
            Err(super::super::AppError::Closing)
        ));
    }
}

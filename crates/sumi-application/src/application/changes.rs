//! Coalesced domain revisions. Register before reading the initial revision so
//! a racing publication is visible either initially or through `changed`.
use super::messages::Event;
use std::collections::{HashMap, VecDeque};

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

const MAX_QUEUE_REVISIONS: usize = 64;
pub(super) const MAX_QUEUE_DELTA_ROWS: usize = 4096;

#[derive(Default)]
struct QueueHistory {
    revisions: VecDeque<QueueProjectionDelta>,
    rows: usize,
}

impl QueueHistory {
    fn push(&mut self, delta: QueueProjectionDelta) {
        self.rows += delta.entries.len();
        self.revisions.push_back(delta);
        while self.rows > MAX_QUEUE_DELTA_ROWS || self.revisions.len() > MAX_QUEUE_REVISIONS {
            self.rows -= self.revisions.pop_front().unwrap().entries.len();
        }
    }

    fn merge(&self, from_revision: u64, revision: u64) -> Option<QueueProjectionDelta> {
        // Other domains share the sequence counter. Follow actual queue links.
        let mut cursor = from_revision;
        let mut rows = HashMap::new();
        for delta in self
            .revisions
            .iter()
            .skip_while(|delta| delta.from_revision != from_revision)
        {
            if delta.from_revision != cursor || delta.revision > revision {
                return None;
            }
            rows.extend(delta.entries.iter().map(|entry| (entry.entry_id, entry)));
            cursor = delta.revision;
            if cursor == revision {
                return Some(QueueProjectionDelta {
                    from_revision,
                    revision,
                    entries: rows.into_values().cloned().collect(),
                });
            }
        }
        None
    }
}

pub(crate) struct Changes {
    events: tokio::sync::broadcast::Sender<Event>,
    revisions: watch::Sender<Revisions>,
    queue_delta: parking_lot::Mutex<QueueHistory>,
}

impl Default for Changes {
    fn default() -> Self {
        Self {
            events: super::messages::channel(),
            revisions: watch::channel(Revisions::default()).0,
            queue_delta: Default::default(),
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
            Event::HistoryUpdated(_) => &[Domain::History],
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
                let mut history = self.queue_delta.lock();
                if let Some((from_revision, entries)) = queue_delta.filter(|(from, entries)| {
                    *from == previous_queue_revision && entries.len() <= MAX_QUEUE_DELTA_ROWS
                }) {
                    history.push(QueueProjectionDelta {
                        from_revision,
                        revision: queue_revision,
                        entries,
                    });
                    delta_accepted = true;
                } else {
                    *history = QueueHistory::default();
                }
            }
        });
        (queue_revision, delta_accepted)
    }

    pub fn snapshot(&self) -> Revisions {
        *self.revisions.borrow()
    }

    pub fn queue_delta(&self, from_revision: u64, revision: u64) -> Option<QueueProjectionDelta> {
        self.queue_delta.lock().merge(from_revision, revision)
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
    fn sequential_and_lagging_queue_readers_share_bounded_history() {
        let changes = Changes::default();
        for from in 0..100 {
            assert!(changes.publish_queue_delta(from, vec![queue_entry(from as i64, "item")]));
            let delta = changes.queue_delta(from, from + 1).unwrap();
            assert_eq!(delta.entries.len(), 1);
            assert_eq!(delta.entries[0].entry_id, from as i64);
        }
        assert!(changes.queue_delta(35, 100).is_none());
        assert_eq!(changes.queue_delta(36, 100).unwrap().entries.len(), 64);
        assert_eq!(changes.queue_delta(52, 70).unwrap().entries.len(), 18);
        changes.publish(&[Domain::Queue]);
        assert!(changes.queue_delta(99, 101).is_none());
        assert!(!changes.publish_queue_delta(100, vec![]));
        assert!(changes.publish_queue_delta(102, vec![queue_entry(1, "a"); MAX_QUEUE_DELTA_ROWS]));
        assert!(changes.publish_queue_delta(103, vec![queue_entry(2, "b")]));
        assert!(changes.queue_delta(102, 104).is_none());
        assert!(changes.queue_delta(103, 104).is_some());
        assert!(
            !changes.publish_queue_delta(104, vec![queue_entry(1, "a"); MAX_QUEUE_DELTA_ROWS + 1])
        );
        assert!(changes.queue_delta(104, 105).is_none());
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

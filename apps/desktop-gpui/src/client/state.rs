use super::{Artwork, Catalog, Lyrics, QueueEntry};
use crate::model::Playback;
use std::sync::{Arc, RwLock};

/// The current immutable UI projection of the application services.
///
/// Readers retain the shared projection they are rendering while producers
/// publish a new root snapshot. Large catalog and lyric payloads remain shared
/// through their existing `Arc` fields.
#[derive(Clone)]
pub struct Snapshot {
    pub playback: Arc<Playback>,
    pub catalog: Arc<Catalog>,
    pub(super) queue_revision: Option<u64>,
    pub lyrics: Arc<Lyrics>,
    pub artwork: Arc<Artwork>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            playback: Arc::new(Playback::default()),
            catalog: Arc::new(Catalog::default()),
            queue_revision: None,
            lyrics: Arc::new(Lyrics::default()),
            artwork: Arc::new(Artwork::default()),
        }
    }
}

#[derive(Clone, Default)]
pub struct State(Arc<RwLock<Arc<Snapshot>>>);

impl State {
    pub fn snapshot(&self) -> Arc<Snapshot> {
        // A poisoned projection may be partially mutated; fail closed on every access.
        let current = self.0.read().expect("client projection state poisoned");
        Arc::clone(&current)
    }

    pub fn update<R>(&self, update: impl FnOnce(&mut Snapshot) -> R) -> R {
        let mut current = self.0.write().expect("client projection state poisoned");
        update(Arc::make_mut(&mut current))
    }

    pub fn update_playback(&self, update: impl FnOnce(&mut Playback) -> bool) -> bool {
        let mut current = self.0.write().expect("client projection state poisoned");
        let mut playback = current.playback.as_ref().clone();
        if !update(&mut playback) {
            return false;
        }
        let mut snapshot = current.as_ref().clone();
        snapshot.playback = Arc::new(playback);
        *current = Arc::new(snapshot);
        true
    }

    /// Commit rows prepared outside the root lock without replacing unrelated domains.
    /// `None` keeps the existing rows when a full read confirms the same projection.
    pub(super) fn publish_queue(
        &self,
        base: &Snapshot,
        revision: u64,
        rows: Option<Arc<Vec<Arc<QueueEntry>>>>,
    ) -> bool {
        let mut current = self.0.write().expect("client projection state poisoned");
        if current.queue_revision != base.queue_revision
            || current
                .queue_revision
                .is_some_and(|current| revision < current)
            || !Arc::ptr_eq(&current.catalog.queue, &base.catalog.queue)
        {
            return false;
        }
        let next = Arc::make_mut(&mut current);
        if let Some(rows) = rows {
            let catalog = Arc::make_mut(&mut next.catalog);
            catalog.queue = rows;
            catalog.revision += 1;
        }
        next.queue_revision = Some(revision);
        true
    }

    pub fn update_catalog<R>(&self, update: impl FnOnce(&mut Catalog) -> R) -> R {
        self.update(|snapshot| update(Arc::make_mut(&mut snapshot.catalog)))
    }

    pub fn update_lyrics<R>(&self, update: impl FnOnce(&mut Lyrics) -> R) -> R {
        self.update(|snapshot| update(Arc::make_mut(&mut snapshot.lyrics)))
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::Arc,
    };

    #[test]
    fn panicking_update_invalidates_projection_access() {
        let state = State::default();
        let previous = state.snapshot();

        let interrupted = catch_unwind(AssertUnwindSafe(|| {
            state.update(|snapshot| {
                Arc::make_mut(&mut snapshot.playback).title = "Partial update".into();
                panic!("interrupted projection update");
            });
        }));

        assert!(interrupted.is_err());
        assert_eq!(previous.playback.title, "");
        assert!(catch_unwind(AssertUnwindSafe(|| state.snapshot())).is_err());

        let mut ran = false;
        let rejected = catch_unwind(AssertUnwindSafe(|| {
            state.update(|_| ran = true);
        }));
        assert!(rejected.is_err());
        assert!(!ran);
    }

    #[test]
    fn publishing_a_domain_snapshot_preserves_older_root_readers() {
        let state = State::default();
        let previous = state.snapshot();

        state.update_playback(|playback| {
            playback.title = "Updated title".into();
            true
        });

        let current = state.snapshot();
        assert_eq!(previous.playback.title, "");
        assert_eq!(current.playback.title, "Updated title");
        assert!(!Arc::ptr_eq(&previous, &current));
        assert!(Arc::ptr_eq(&previous.catalog, &current.catalog));
        assert!(Arc::ptr_eq(&previous.lyrics, &current.lyrics));
        assert!(Arc::ptr_eq(&previous.artwork, &current.artwork));
    }
}

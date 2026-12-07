//! Gapless preload ownership and cancellation.

use std::sync::atomic::Ordering;

use super::state::SharedState;

pub struct GaplessManager;

impl GaplessManager {
    /// Cancel only while the callback has not claimed the preload. `false`
    /// means the callback or app publication already owns the transition.
    pub fn cancel_preload(shared: &SharedState) -> bool {
        let generation = shared.preload_generation();
        Self::cancel_preload_generation(shared, generation)
    }

    pub(crate) fn cancel_preload_generation(shared: &SharedState, generation: u64) -> bool {
        let _publication = shared.preload.preload_publication.lock();
        if !shared.request_preload_cancel(generation) {
            return false;
        }
        Self::clear_pending(shared);
        true
    }

    pub(super) fn discard_preload(shared: &SharedState) -> bool {
        let _publication = shared.preload.preload_publication.lock();
        if !shared.discard_gapless_swap() {
            return false;
        }
        Self::clear_pending(shared);
        true
    }

    fn clear_pending(shared: &SharedState) {
        *shared.preload.pending_file_path.write() = None;
        shared.set_pending_queue_entry_id(None);
        *shared.pending_metadata.write() = None;
        *shared.pending_cached_loudness.write() = None;
        shared.preload.needs_preload.store(false, Ordering::Relaxed);
        shared.clear_preload_failure();
        log::info!("Gapless preload cancelled");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::GaplessManager;
    use crate::decoder::TrackMetadata;
    use crate::player::SharedState;

    #[test]
    fn cancellation_serializes_with_publication_and_repeated_preloads_have_distinct_identity() {
        let shared = Arc::new(SharedState::new());
        let old = shared.begin_preload("same.wav".into(), Some(7)).unwrap();
        let publication = shared.lock_preload_publication(old).unwrap();
        let cancelling = Arc::clone(&shared);
        let (entered, start) = std::sync::mpsc::channel();
        let (finished, completion) = std::sync::mpsc::channel();
        let cancel = std::thread::spawn(move || {
            entered.send(()).unwrap();
            GaplessManager::cancel_preload(&cancelling);
            finished.send(()).unwrap();
        });
        start.recv().unwrap();
        assert!(
            completion
                .recv_timeout(std::time::Duration::from_millis(20))
                .is_err()
        );
        drop(publication);
        completion
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        cancel.join().unwrap();
        assert!(shared.lock_preload_publication(old).is_none());
        let replacement = shared.begin_preload("same.wav".into(), Some(7)).unwrap();
        assert!(replacement > old);
        assert!(shared.lock_preload_publication(old).is_none());
        assert!(shared.lock_preload_publication(replacement).is_some());
        assert_eq!(
            shared.preload.pending_file_path.read().as_deref(),
            Some("same.wav")
        );
        assert_eq!(shared.pending_queue_entry_id(), Some(7));
    }

    #[test]
    fn cancel_and_discard_preserve_a_callback_claimed_swap() {
        let shared = SharedState::new();
        let generation = shared
            .begin_preload("promoted.wav".into(), Some(7))
            .unwrap();
        assert!(shared.publish_pending_preload_owner(generation));
        assert_eq!(shared.claim_preload_for_activation(generation), Some(false));
        assert!(shared.mark_preload_swapped(generation, false));

        assert!(!GaplessManager::cancel_preload(&shared));
        assert!(!GaplessManager::discard_preload(&shared));
        assert!(shared.gapless_swap_pending());
        assert_eq!(
            shared.preload.pending_file_path.read().as_deref(),
            Some("promoted.wav")
        );
        assert_eq!(shared.pending_queue_entry_id(), Some(7));
        assert_eq!(shared.preload_generation(), generation);
    }

    #[test]
    fn cancel_preload_invalidates_and_clears_pending_state() {
        let shared = SharedState::new();
        let generation = shared.begin_preload("old.flac".into(), Some(7)).unwrap();
        *shared.pending_metadata.write() = Some(TrackMetadata::default());
        shared.preload.needs_preload.store(true, Ordering::Relaxed);

        assert!(GaplessManager::cancel_preload(&shared));

        assert_eq!(shared.preload_generation(), generation);
        assert!(shared.preload_cancelled(generation));
        assert!(shared.lock_preload_publication(generation).is_none());
        assert_eq!(shared.pending_queue_entry_id(), None);
        assert!(shared.preload.pending_file_path.read().is_none());
        assert!(shared.pending_metadata.read().is_none());
        assert!(!shared.preload.needs_preload.load(Ordering::Relaxed));
    }
}

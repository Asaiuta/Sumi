//! Gapless preload ownership and cancellation.

use std::sync::atomic::Ordering;

use super::state::{SharedState, MAX_PRELOAD_CLAIM_GENERATION};

pub struct GaplessManager;

impl GaplessManager {
    /// Cancel only while the callback has not claimed the preload. `false`
    /// means the callback or app publication already owns the transition.
    pub fn cancel_preload(shared: &SharedState) -> bool {
        let generation = shared.preload.preload_generation.load(Ordering::Acquire);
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

    /// Drop an unpublished swap when replacing the current track.
    pub(super) fn discard_preload(shared: &SharedState) {
        let _publication = shared.preload.preload_publication.lock();
        shared.discard_gapless_swap();
        Self::clear_pending(shared);
    }

    fn clear_pending(shared: &SharedState) {
        let _ = shared.preload.preload_generation.try_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |generation| (generation < MAX_PRELOAD_CLAIM_GENERATION).then_some(generation + 1),
        );
        shared
            .preload
            .preload_inflight_generation
            .store(0, Ordering::Release);
        shared
            .preload
            .cancel_preload_signal
            .store(true, Ordering::Release);
        shared
            .preload
            .pending_total_frames
            .store(0, Ordering::Relaxed);
        shared
            .preload
            .pending_sample_rate
            .store(44_100, Ordering::Relaxed);
        shared.preload.pending_channels.store(2, Ordering::Relaxed);
        *shared.preload.pending_file_path.write() = None;
        shared.set_pending_queue_entry_id(None);
        *shared.pending_metadata.write() = None;
        *shared.pending_cached_loudness.write() = None;
        shared.preload.needs_preload.store(false, Ordering::Relaxed);
        shared.clear_preload_failure();
        shared
            .preload
            .pending_target_gain_db
            .store(0.0_f64.to_bits(), Ordering::Relaxed);
        log::info!("Gapless preload cancelled");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::sync::Arc;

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
        assert!(completion
            .recv_timeout(std::time::Duration::from_millis(20))
            .is_err());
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
    fn cancel_leaves_a_completed_swap_and_track_replacement_drops_it() {
        let shared = SharedState::new();
        let generation = shared
            .begin_preload("promoted.wav".into(), Some(7))
            .unwrap();
        assert!(shared.claim_staged_preload());
        shared
            .preload
            .gapless_swap_pending
            .store(true, Ordering::Release);

        assert!(!GaplessManager::cancel_preload(&shared));
        assert!(shared.preload.gapless_swap_pending.load(Ordering::Acquire));
        assert_eq!(
            shared.preload.pending_file_path.read().as_deref(),
            Some("promoted.wav")
        );
        assert_eq!(shared.pending_queue_entry_id(), Some(7));
        assert_eq!(
            shared.preload.preload_generation.load(Ordering::Acquire),
            generation
        );

        GaplessManager::discard_preload(&shared);
        assert!(!shared.preload.gapless_swap_pending.load(Ordering::Acquire));
        assert!(shared.preload.pending_file_path.read().is_none());
        assert!(!shared.claim_staged_preload());
        assert!(shared.begin_preload("next.wav".into(), Some(8)).is_ok());
        assert!(shared.claim_staged_preload());
    }

    #[test]
    fn cancel_preload_invalidates_and_clears_pending_state() {
        let shared = Arc::new(SharedState::new());
        let initial_generation = shared.preload.preload_generation.load(Ordering::Acquire);

        shared
            .preload
            .pending_total_frames
            .store(1, Ordering::Relaxed);
        shared
            .preload
            .pending_sample_rate
            .store(48_000, Ordering::Relaxed);
        shared.preload.pending_channels.store(1, Ordering::Relaxed);
        *shared.preload.pending_file_path.write() = Some("old.flac".to_string());
        *shared.pending_metadata.write() = Some(TrackMetadata::default());
        shared.preload.needs_preload.store(true, Ordering::Relaxed);
        shared
            .preload
            .pending_target_gain_db
            .store(3.0_f64.to_bits(), Ordering::Relaxed);

        GaplessManager::cancel_preload(&shared);

        assert_eq!(
            shared.preload.preload_generation.load(Ordering::Acquire),
            initial_generation + 1
        );
        assert_eq!(
            shared.preload.pending_total_frames.load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            shared.preload.pending_sample_rate.load(Ordering::Relaxed),
            44_100
        );
        assert_eq!(shared.preload.pending_channels.load(Ordering::Relaxed), 2);
        assert!(shared.preload.pending_file_path.read().is_none());
        assert!(shared.pending_metadata.read().is_none());
        assert!(!shared.preload.needs_preload.load(Ordering::Relaxed));
        assert_eq!(
            f64::from_bits(
                shared
                    .preload
                    .pending_target_gain_db
                    .load(Ordering::Relaxed)
            ),
            0.0
        );
    }
}

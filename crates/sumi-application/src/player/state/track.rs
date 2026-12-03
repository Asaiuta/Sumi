//! Non-realtime track identity. Readers see one record; only the player mutates it.
use super::{CachedLoudness, SharedState};
use crate::decoder::TrackMetadata;
use std::sync::atomic::Ordering;

#[derive(Default)]
pub(crate) struct TrackIdentity {
    /// Retained decoder source; it may outlive removal from the library.
    pub file_path: Option<String>,
    /// Public queue identity, cleared when library cleanup removes the track.
    pub current_path: Option<String>,
    pub metadata: TrackMetadata,
    pub cached_loudness: Option<CachedLoudness>,
}
impl TrackIdentity {
    pub(crate) fn path(&self) -> Option<&str> {
        self.current_path.as_deref().or(self.file_path.as_deref())
    }
}
/// Owned event input; no guard survives asynchronous metadata enrichment.
pub(crate) struct TrackMetadataSnapshot {
    pub generation: u64,
    pub entry_id: Option<i64>,
    pub metadata: TrackMetadata,
    pub duration_secs: f64,
    pub sample_rate: u32,
    pub channels: usize,
}
impl SharedState {
    pub(crate) fn track_identity(&self) -> parking_lot::RwLockReadGuard<'_, TrackIdentity> {
        self.identity.read()
    }

    pub(crate) fn capture_track_metadata(&self, path: &str) -> Option<TrackMetadataSnapshot> {
        let _load = self.loading.load_publication.lock();
        let _preload = self.preload.preload_publication.lock();
        let identity = self.identity.read();
        if identity.path() != Some(path) {
            return None;
        }
        Some(TrackMetadataSnapshot {
            generation: self.loading.load_generation.load(Ordering::Acquire),
            entry_id: self.current_queue_entry_id(),
            metadata: identity.metadata.clone(),
            duration_secs: self.duration_secs(),
            sample_rate: self.sample_rate.load(Ordering::Relaxed) as u32,
            channels: self.channels.load(Ordering::Relaxed) as usize,
        })
    }

    /// Enrichment may finish after a load or gapless promotion. Check identity
    /// under the same publication boundaries as those transitions.
    pub(crate) fn publish_enriched_metadata(
        &self,
        generation: u64,
        entry_id: Option<i64>,
        path: &str,
        metadata: TrackMetadata,
    ) -> bool {
        let Some(_load) = self.lock_load_publication(generation) else {
            return false;
        };
        let _preload = self.preload.preload_publication.lock();
        let mut identity = self.identity.write();
        if self.current_queue_entry_id() != entry_id
            || identity.current_path.as_deref() != Some(path)
        {
            return false;
        }
        identity.metadata = metadata;
        true
    }

    #[cfg(test)]
    pub(crate) fn test_track_identity(&self) -> parking_lot::RwLockWriteGuard<'_, TrackIdentity> {
        self.identity.write()
    }
}
impl crate::player::AudioPlayer {
    /// Reconcile library removal without discarding audio already being played.
    pub(crate) fn reconcile_removed_sources(&mut self, removed: impl Fn(&str) -> bool) {
        let shared = self.shared_state.clone();
        let pending_removed = shared
            .preload
            .pending_file_path
            .read()
            .as_deref()
            .is_some_and(&removed);
        if pending_removed {
            self.cancel_preload();
        }
        if !shared.track_identity().path().is_some_and(&removed) {
            return;
        }
        let stopped_loading = shared.loading.is_loading.load(Ordering::Acquire);
        if stopped_loading {
            self.stop();
        }
        let _load = shared.loading.load_publication.lock();
        let _preload = shared.preload.preload_publication.lock();
        let mut identity = shared.identity.write();
        if identity.current_path.as_deref().is_some_and(&removed) {
            identity.current_path = None;
        }
        if stopped_loading && identity.file_path.as_deref().is_some_and(&removed) {
            identity.file_path = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{mpsc, Arc},
        time::Duration,
    };

    fn metadata(title: &str) -> TrackMetadata {
        TrackMetadata {
            title: Some(title.into()),
            ..Default::default()
        }
    }

    #[test]
    fn enrichment_rejects_each_stale_identity_component() {
        let shared = SharedState::new();
        let generation = shared.next_load_generation();
        shared.identity.write().current_path = Some("current.wav".into());
        shared.set_current_queue_entry_id(Some(7));
        assert!(!shared.publish_enriched_metadata(
            generation - 1,
            Some(7),
            "current.wav",
            metadata("stale load")
        ));
        assert!(!shared.publish_enriched_metadata(
            generation,
            Some(6),
            "current.wav",
            metadata("stale entry")
        ));
        assert!(!shared.publish_enriched_metadata(
            generation,
            Some(7),
            "old.wav",
            metadata("stale path")
        ));
        assert!(shared.track_identity().metadata.title.is_none());
        assert!(shared.capture_track_metadata("old.wav").is_none());
        let captured = shared.capture_track_metadata("current.wav").unwrap();
        assert_eq!(captured.generation, generation);
        assert_eq!(captured.entry_id, Some(7));
        assert!(shared.publish_enriched_metadata(
            generation,
            Some(7),
            "current.wav",
            metadata("current")
        ));
        assert_eq!(
            shared.track_identity().metadata.title.as_deref(),
            Some("current")
        );
    }

    #[test]
    fn enrichment_waits_for_gapless_publication_and_cannot_overwrite_duplicate_path() {
        let shared = Arc::new(SharedState::new());
        let load = shared.next_load_generation();
        shared.identity.write().current_path = Some("same.wav".into());
        shared.set_current_queue_entry_id(Some(7));
        let preload = shared.begin_preload("same.wav".into(), Some(8)).unwrap();
        *shared.pending_metadata.write() = Some(metadata("next entry"));
        assert!(shared.publish_pending_preload_owner(preload));
        assert_eq!(shared.claim_preload_for_activation(preload), Some(false));
        assert!(shared.mark_preload_swapped(preload, false));
        assert_eq!(shared.mark_preload_installed(preload), Some(false));
        shared.publish_gapless_owner_receipt();
        let crate::player::GaplessTrackPublicationAttempt::Published(mut publication) =
            shared.publish_gapless_track_identity(load, preload, None)
        else {
            panic!("installed preload must publish");
        };
        let (started, ready) = mpsc::channel();
        let (finished, result) = mpsc::channel();
        let writer = shared.clone();
        let worker = std::thread::spawn(move || {
            started.send(()).unwrap();
            finished
                .send(writer.publish_enriched_metadata(
                    load,
                    Some(7),
                    "same.wav",
                    metadata("old entry"),
                ))
                .unwrap();
        });
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(result.recv_timeout(Duration::from_millis(25)).is_err());
        publication.complete();
        drop(publication);
        assert!(!result.recv_timeout(Duration::from_secs(2)).unwrap());
        worker.join().unwrap();
        assert_eq!(shared.current_queue_entry_id(), Some(8));
        assert_eq!(
            shared.track_identity().metadata.title.as_deref(),
            Some("next entry")
        );
    }
}

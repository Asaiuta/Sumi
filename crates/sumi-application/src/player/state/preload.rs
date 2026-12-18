use super::*;

/// Control-side completion of one preload. Internal callback phases stay in player.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GaplessCompletion {
    Pending,
    Activated,
    Abandoned,
    Stale,
}

struct GaplessIdentityPublicationGuard<'a> {
    pending: &'a AtomicBool,
}

impl Drop for GaplessIdentityPublicationGuard<'_> {
    fn drop(&mut self) {
        self.pending.store(false, Ordering::Release);
    }
}

/// Holds both publication boundaries until the application has updated its queue.
/// Field order releases the identity marker before the preload and load locks.
pub(crate) struct GaplessTrackPublication<'a> {
    pub previous_entry_id: Option<i64>,
    pub next_entry_id: Option<i64>,
    pub manual: bool,
    shared: &'a SharedState,
    generation: u64,
    identity: Option<GaplessIdentityPublicationGuard<'a>>,
    _preload: parking_lot::MutexGuard<'a, ()>,
    _load: parking_lot::MutexGuard<'a, ()>,
}

impl GaplessTrackPublication<'_> {
    /// Make the identity visible after application publication. Keep both locks
    /// until the caller has emitted its event and drops this guard.
    pub(crate) fn complete(&mut self) {
        self.shared.complete_gapless_publication(self.generation);
        self.identity.take();
    }
}

#[must_use]
pub(crate) enum GaplessTrackPublicationAttempt<'a> {
    Published(GaplessTrackPublication<'a>),
    AlreadyPublished,
    NotReady,
}

impl SharedState {
    pub(crate) fn gapless_completion(
        &self,
        load_generation: u64,
        generation: u64,
    ) -> GaplessCompletion {
        if self.loading.load_generation.load(Ordering::Acquire) != load_generation {
            return GaplessCompletion::Stale;
        }
        if self.gapless_generation_published(generation, None) {
            return GaplessCompletion::Activated;
        }
        match self.gapless_owner_receipt() {
            (token, OUTCOME_ACTIVATED) if token == generation => {
                return GaplessCompletion::Activated;
            }
            (token, OUTCOME_ABANDONED) if token == generation => {
                return GaplessCompletion::Abandoned;
            }
            _ => {}
        }
        let (current, phase) = self.preload_claim_snapshot();
        if current != generation {
            return GaplessCompletion::Stale;
        }
        match phase {
            PreloadClaimPhase::Cancelled | PreloadClaimPhase::Withdrawn => {
                GaplessCompletion::Abandoned
            }
            // Installation alone is insufficient: wait for the audio owner's receipt.
            _ => GaplessCompletion::Pending,
        }
    }

    pub(crate) fn release_armed_manual_promote(&self) -> bool {
        self.release_manual_promote_to_staged(self.preload_generation())
    }

    pub(crate) fn gapless_generation_published(
        &self,
        generation: u64,
        expected_entry: Option<(&str, i64)>,
    ) -> bool {
        generation != 0
            && self.gapless_published_generation() == generation
            && expected_entry.is_none_or(|(path, entry_id)| {
                self.current_queue_entry_id() == Some(entry_id)
                    && self.track_identity().current_path.as_deref() == Some(path)
            })
    }

    /// Transfer the installed successor identity off the realtime path. The
    /// returned guard keeps load/preload replacement excluded until completion.
    pub(crate) fn publish_gapless_track_identity(
        &self,
        load_generation: u64,
        preload_generation: u64,
        expected_entry: Option<(&str, i64)>,
    ) -> GaplessTrackPublicationAttempt<'_> {
        use GaplessTrackPublicationAttempt::{AlreadyPublished, NotReady, Published};

        let Some(load) = self.lock_load_publication(load_generation) else {
            return NotReady;
        };
        let publication_status = || {
            if self.gapless_generation_published(preload_generation, expected_entry) {
                AlreadyPublished
            } else {
                NotReady
            }
        };
        if self.gapless_generation_published(preload_generation, expected_entry) {
            return AlreadyPublished;
        }
        let Some(preload) = self.lock_gapless_app_publication(preload_generation) else {
            return publication_status();
        };
        if !self.gapless_swap_pending() {
            return publication_status();
        }
        if self.loading.load_generation.load(Ordering::Acquire) != load_generation
            || self.preload_generation() != preload_generation
        {
            return NotReady;
        }
        let (claim_generation, phase) = self.preload_claim_snapshot();
        if claim_generation != preload_generation
            || !matches!(
                phase,
                PreloadClaimPhase::InstalledNatural | PreloadClaimPhase::InstalledManual
            )
            || self.gapless_owner_receipt() != (preload_generation, OUTCOME_ACTIVATED)
        {
            return NotReady;
        }
        let next_path = self.preload.pending_file_path.read().clone();
        let next_entry_id = self.pending_queue_entry_id();
        if expected_entry.is_some_and(|(path, entry_id)| {
            next_path.as_deref() != Some(path) || next_entry_id != Some(entry_id)
        }) {
            return NotReady;
        }
        let Some(next_path) = next_path else {
            return NotReady;
        };
        let identity = self.begin_gapless_identity_publication();
        if !self.claim_gapless_publication(preload_generation) {
            return publication_status();
        }
        self.preload.pending_file_path.write().take();
        let previous_entry_id = self.current_queue_entry_id();
        let next_entry_id = self.take_pending_queue_entry_id();
        {
            let mut current = self.identity.write();
            if let Some(metadata) = self.pending_metadata.write().take() {
                current.metadata = metadata;
            }
            current.cached_loudness = self.pending_cached_loudness.write().take();
            current.file_path = Some(next_path.clone());
            current.current_path = Some(next_path);
            self.set_current_queue_entry_id(next_entry_id);
        }

        Published(GaplessTrackPublication {
            previous_entry_id,
            next_entry_id,
            manual: phase == PreloadClaimPhase::InstalledManual,
            shared: self,
            generation: preload_generation,
            identity: Some(identity),
            _preload: preload,
            _load: load,
        })
    }

    fn begin_gapless_identity_publication(&self) -> GaplessIdentityPublicationGuard<'_> {
        let pending = &self.preload.app_identity_publication_pending;
        let previous = pending.swap(true, Ordering::AcqRel);
        debug_assert!(!previous, "gapless identity publication must be serialized");
        GaplessIdentityPublicationGuard { pending }
    }

    pub(crate) fn gapless_identity_publication_pending(&self) -> bool {
        self.preload
            .app_identity_publication_pending
            .load(Ordering::Acquire)
    }

    pub(crate) fn preload_generation(&self) -> u64 {
        decode_preload_claim(self.preload.preload_claim.load(Ordering::Acquire)).0
    }

    pub(crate) fn pending_preload_snapshot(
        &self,
    ) -> Option<(
        Arc<crate::player::streaming::rt_view::StreamingRtView>,
        crate::player::streaming::rt_view::PendingPreloadIdentity,
    )> {
        let rt = self.preload.windowed_pending_rt.load_full()?;
        let identity = rt.pending_preload_identity()?;
        Some((rt, identity))
    }

    pub(crate) fn has_pending_preload_rt(&self) -> bool {
        self.preload.windowed_pending_rt.load().is_some()
    }

    pub(crate) fn request_pending_streaming_swap(&self) {
        self.preload
            .streaming_swap_requested
            .store(true, Ordering::Release);
    }

    pub(crate) fn take_pending_streaming_swap_request(&self) -> bool {
        self.preload
            .streaming_swap_requested
            .swap(false, Ordering::AcqRel)
    }

    pub(crate) fn pending_streaming_swap_requested(&self) -> bool {
        self.preload
            .streaming_swap_requested
            .load(Ordering::Acquire)
    }

    pub(crate) fn pending_streaming_format(&self) -> (u64, u64) {
        (
            self.preload
                .streaming_pending_total_frames
                .load(Ordering::Acquire),
            self.preload
                .streaming_pending_channels
                .load(Ordering::Acquire),
        )
    }

    pub(crate) fn set_pending_streaming_format(&self, total_frames: u64, channels: u64) {
        self.preload
            .streaming_pending_total_frames
            .store(total_frames, Ordering::Release);
        self.preload
            .streaming_pending_channels
            .store(channels, Ordering::Release);
    }

    pub(crate) fn request_pending_preload_abandon(&self, generation: u64) {
        self.preload
            .streaming_pending_abandon_generation
            .fetch_max(generation, Ordering::AcqRel);
    }

    pub(crate) fn pending_preload_abandon_generation(&self) -> u64 {
        self.preload
            .streaming_pending_abandon_generation
            .load(Ordering::Acquire)
    }

    pub(crate) fn clear_pending_preload_abandon(&self, generation: u64) {
        let _ = self
            .preload
            .streaming_pending_abandon_generation
            .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
    }

    pub(crate) fn pending_preload_is_installed(&self) -> bool {
        self.pending_preload_snapshot()
            .is_some_and(|(_, identity)| {
                if !self.matches_pending_preload(identity) {
                    return false;
                }
                matches!(
                    self.preload_claim_snapshot().1,
                    PreloadClaimPhase::Published | PreloadClaimPhase::PublishedArmed
                )
            })
    }

    pub(crate) fn take_pending_preload_rt(
        &self,
        expected: &Arc<crate::player::streaming::rt_view::StreamingRtView>,
    ) -> bool {
        let expected_slot = Some(Arc::clone(expected));
        let removed = self
            .preload
            .windowed_pending_rt
            .compare_and_swap(&expected_slot, None);
        removed
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, expected))
    }

    pub(crate) fn gapless_swap_pending(&self) -> bool {
        self.gapless_identity_publication_pending()
            || matches!(
                self.preload_claim_snapshot().1,
                PreloadClaimPhase::SwappedNatural
                    | PreloadClaimPhase::SwappedManual
                    | PreloadClaimPhase::InstalledNatural
                    | PreloadClaimPhase::InstalledManual
            )
    }

    pub(crate) fn preload_blocks_new_request(&self) -> bool {
        self.gapless_identity_publication_pending()
            || self.has_pending_preload_rt()
            || matches!(
                self.preload_claim_snapshot().1,
                PreloadClaimPhase::Staged
                    | PreloadClaimPhase::Armed
                    | PreloadClaimPhase::Published
                    | PreloadClaimPhase::PublishedArmed
                    | PreloadClaimPhase::ClaimedNatural
                    | PreloadClaimPhase::ClaimedManual
                    | PreloadClaimPhase::SwappedNatural
                    | PreloadClaimPhase::SwappedManual
                    | PreloadClaimPhase::InstalledNatural
                    | PreloadClaimPhase::InstalledManual
            )
    }

    pub(crate) fn manual_promotion_pending(&self) -> bool {
        self.preload_claim_snapshot().1 == PreloadClaimPhase::PublishedArmed
    }

    pub(crate) fn gapless_swap_generation(&self) -> Option<u64> {
        let (generation, phase) = self.preload_claim_snapshot();
        (self.gapless_identity_publication_pending()
            || matches!(
                phase,
                PreloadClaimPhase::SwappedNatural
                    | PreloadClaimPhase::SwappedManual
                    | PreloadClaimPhase::InstalledNatural
                    | PreloadClaimPhase::InstalledManual
            ))
        .then_some(generation)
    }

    pub(crate) fn gapless_published_generation(&self) -> u64 {
        self.preload
            .gapless_published_generation
            .load(Ordering::Acquire)
    }

    pub(crate) fn subscribe_gapless_owner_receipt(
        &self,
    ) -> tokio::sync::watch::Receiver<(u64, u64)> {
        self.preload.manual_promote_receipt.subscribe()
    }

    pub(crate) fn gapless_owner_receipt(&self) -> (u64, u64) {
        *self.preload.manual_promote_receipt.borrow()
    }

    pub(crate) fn publish_gapless_owner_receipt(&self) {
        let (generation, phase) = self.preload_claim_snapshot();
        let outcome = match phase {
            PreloadClaimPhase::InstalledNatural | PreloadClaimPhase::InstalledManual => {
                OUTCOME_ACTIVATED
            }
            PreloadClaimPhase::Cancelled => OUTCOME_ABANDONED,
            _ => return,
        };
        self.notify_gapless_owner_receipt(generation, outcome);
    }

    fn notify_gapless_owner_receipt(&self, generation: u64, outcome: u64) {
        if self.gapless_owner_receipt() != (generation, outcome) {
            self.preload
                .manual_promote_receipt
                .send_replace((generation, outcome));
        }
    }

    pub(crate) fn matches_pending_preload(
        &self,
        identity: crate::player::streaming::rt_view::PendingPreloadIdentity,
    ) -> bool {
        identity.load_generation == self.loading.load_generation.load(Ordering::Acquire)
            && identity.preload_generation == self.preload_generation()
            && identity.queue_entry_id == self.pending_queue_entry_id()
            && self.preload_claim_snapshot().0 == identity.preload_generation
    }

    pub(crate) fn pending_preload_readiness(
        &self,
        rt: &crate::player::streaming::rt_view::StreamingRtView,
        identity: crate::player::streaming::rt_view::PendingPreloadIdentity,
    ) -> PendingPreloadReadiness {
        if !self.matches_pending_preload(identity) {
            return PendingPreloadReadiness::Unavailable;
        }
        match self.preload_claim_snapshot() {
            (generation, PreloadClaimPhase::Staged | PreloadClaimPhase::Armed)
                if generation == identity.preload_generation =>
            {
                return PendingPreloadReadiness::Waiting;
            }
            (generation, PreloadClaimPhase::Published | PreloadClaimPhase::PublishedArmed)
                if generation == identity.preload_generation => {}
            _ => return PendingPreloadReadiness::Unavailable,
        }

        let pending_channels = self.pending_streaming_format().1;
        let current_channels = self.channels.load(Ordering::Acquire);
        if pending_channels != 0 && pending_channels != current_channels {
            return PendingPreloadReadiness::Unavailable;
        }

        match rt.producer().decode_state {
            crate::player::streaming::rt_view::StreamingDecodeState::Ready
            | crate::player::streaming::rt_view::StreamingDecodeState::EndOfStream => {
                PendingPreloadReadiness::Renderable
            }
            crate::player::streaming::rt_view::StreamingDecodeState::Loading
            | crate::player::streaming::rt_view::StreamingDecodeState::Inactive => {
                PendingPreloadReadiness::Waiting
            }
            crate::player::streaming::rt_view::StreamingDecodeState::Failed => {
                PendingPreloadReadiness::Unavailable
            }
        }
    }

    pub fn next_load_generation(&self) -> u64 {
        self.loading.load_generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn current_queue_entry_id(&self) -> Option<i64> {
        decode_queue_entry_id(self.current_queue_entry_id.load(Ordering::Acquire))
    }

    pub(crate) fn set_current_queue_entry_id(&self, entry_id: Option<i64>) {
        self.current_queue_entry_id
            .store(encode_queue_entry_id(entry_id), Ordering::Release);
    }

    pub(crate) fn pending_queue_entry_id(&self) -> Option<i64> {
        decode_queue_entry_id(self.preload.pending_queue_entry_id.load(Ordering::Acquire))
    }

    pub(crate) fn set_pending_queue_entry_id(&self, entry_id: Option<i64>) {
        self.preload
            .pending_queue_entry_id
            .store(encode_queue_entry_id(entry_id), Ordering::Release);
    }

    /// Publish the pending path and queue identity under one lock order.
    ///
    /// Cleanup paths use the same order so an older preload cannot clear a
    ///
    /// newer request between publishing the id and path.
    pub(crate) fn publish_pending_preload(&self, path: String, entry_id: Option<i64>) {
        let mut pending_path = self.preload.pending_file_path.write();

        self.set_pending_queue_entry_id(entry_id);

        *pending_path = Some(path);
    }

    pub(crate) fn begin_preload(&self, path: String, entry_id: Option<i64>) -> Result<u64, String> {
        let _publication = self.preload.preload_publication.lock();

        if self.preload_blocks_new_request() {
            return Err("Gapless preload is ready or a transition is in flight".into());
        }

        self.publish_gapless_owner_receipt();
        let previous = self.preload_generation();
        if previous >= MAX_PRELOAD_CLAIM_GENERATION {
            return Err("Gapless preload generation exhausted".into());
        }
        let generation = previous + 1;
        self.preload.preload_claim.store(
            encode_preload_claim(generation, PreloadClaimPhase::Staged),
            Ordering::Release,
        );

        self.clear_preload_failure();
        self.preload.needs_preload.store(false, Ordering::Release);
        *self.pending_metadata.write() = None;
        *self.pending_cached_loudness.write() = None;
        self.publish_pending_preload(path, entry_id);
        Ok(generation)
    }

    /// Commit a load's publication: `None` once a newer load or a cancel
    /// superseded `generation`. The guard keeps both out until it drops.
    pub(crate) fn lock_load_publication(
        &self,
        generation: u64,
    ) -> Option<parking_lot::MutexGuard<'_, ()>> {
        let publication = self.loading.load_publication.lock();
        (self.loading.load_generation.load(Ordering::Acquire) == generation).then_some(publication)
    }

    pub(crate) fn lock_preload_publication(
        &self,
        generation: u64,
    ) -> Option<parking_lot::MutexGuard<'_, ()>> {
        let publication = self.preload.preload_publication.lock();
        let (current_generation, phase) = self.preload_claim_snapshot();
        (current_generation == generation
            && matches!(
                phase,
                PreloadClaimPhase::Staged
                    | PreloadClaimPhase::Armed
                    | PreloadClaimPhase::Published
                    | PreloadClaimPhase::PublishedArmed
            ))
        .then_some(publication)
    }

    fn lock_gapless_app_publication(
        &self,
        generation: u64,
    ) -> Option<parking_lot::MutexGuard<'_, ()>> {
        let publication = self.preload.preload_publication.lock();
        let (current_generation, phase) = self.preload_claim_snapshot();
        (current_generation == generation
            && matches!(
                phase,
                PreloadClaimPhase::InstalledNatural | PreloadClaimPhase::InstalledManual
            ))
        .then_some(publication)
    }

    pub(crate) fn lock_preload_owner_install(
        &self,
        generation: u64,
    ) -> Option<parking_lot::MutexGuard<'_, ()>> {
        let publication = self.preload.preload_publication.lock();
        let (current_generation, phase) = self.preload_claim_snapshot();
        (current_generation == generation
            && matches!(phase, PreloadClaimPhase::Staged | PreloadClaimPhase::Armed))
        .then_some(publication)
    }

    pub(crate) fn preload_cancelled(&self, generation: u64) -> bool {
        let (current_generation, phase) = self.preload_claim_snapshot();
        current_generation != generation
            || matches!(
                phase,
                PreloadClaimPhase::Cancelled | PreloadClaimPhase::Withdrawn
            )
    }

    pub(crate) fn preload_claim_snapshot(&self) -> (u64, PreloadClaimPhase) {
        decode_preload_claim(self.preload.preload_claim.load(Ordering::Acquire))
    }

    pub(crate) fn publish_pending_preload_owner(&self, generation: u64) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation {
                return false;
            }
            let published = match phase {
                PreloadClaimPhase::Staged => PreloadClaimPhase::Published,
                PreloadClaimPhase::Armed => PreloadClaimPhase::PublishedArmed,
                PreloadClaimPhase::Published | PreloadClaimPhase::PublishedArmed => return true,
                _ => return false,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, published),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return true;
            }
        }
    }

    pub(crate) fn arm_manual_promote(&self, generation: u64) -> bool {
        self.diagnostics
            .manual_next_promote_requested_count
            .fetch_add(1, Ordering::Relaxed);
        if generation != self.preload_generation() || self.state.load() != PlayerState::Playing {
            return false;
        }

        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation {
                return false;
            }
            let next = match phase {
                PreloadClaimPhase::Staged => PreloadClaimPhase::Armed,
                PreloadClaimPhase::Published => PreloadClaimPhase::PublishedArmed,
                PreloadClaimPhase::Armed
                | PreloadClaimPhase::PublishedArmed
                | PreloadClaimPhase::ClaimedManual
                | PreloadClaimPhase::SwappedManual
                | PreloadClaimPhase::InstalledManual
                | PreloadClaimPhase::ClaimedNatural
                | PreloadClaimPhase::SwappedNatural
                | PreloadClaimPhase::InstalledNatural => return true,
                PreloadClaimPhase::Idle
                | PreloadClaimPhase::Cancelled
                | PreloadClaimPhase::Withdrawn => return false,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return true;
            }
        }
    }

    pub(crate) fn release_manual_promote_to_staged(&self, generation: u64) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation {
                return false;
            }
            let next = match phase {
                PreloadClaimPhase::Armed => PreloadClaimPhase::Staged,
                PreloadClaimPhase::PublishedArmed => PreloadClaimPhase::Published,
                _ => return false,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return true;
            }
        }
    }

    pub(crate) fn claim_preload_for_activation(&self, generation: u64) -> Option<bool> {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation {
                return None;
            }
            let (next, manual) = match phase {
                PreloadClaimPhase::Published => (PreloadClaimPhase::ClaimedNatural, false),
                PreloadClaimPhase::PublishedArmed => (PreloadClaimPhase::ClaimedManual, true),
                _ => return None,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return Some(manual);
            }
        }
    }

    pub(crate) fn unclaim_preload(&self, generation: u64, manual: bool) {
        let claimed = if manual {
            PreloadClaimPhase::ClaimedManual
        } else {
            PreloadClaimPhase::ClaimedNatural
        };
        let retry = if manual {
            PreloadClaimPhase::PublishedArmed
        } else {
            PreloadClaimPhase::Published
        };
        let _ = self.preload.preload_claim.compare_exchange(
            encode_preload_claim(generation, claimed),
            encode_preload_claim(generation, retry),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub(crate) fn mark_preload_swapped(&self, generation: u64, manual: bool) -> bool {
        let claimed = if manual {
            PreloadClaimPhase::ClaimedManual
        } else {
            PreloadClaimPhase::ClaimedNatural
        };
        let swapped = if manual {
            PreloadClaimPhase::SwappedManual
        } else {
            PreloadClaimPhase::SwappedNatural
        };
        self.preload
            .preload_claim
            .compare_exchange(
                encode_preload_claim(generation, claimed),
                encode_preload_claim(generation, swapped),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    pub(crate) fn mark_preload_installed(&self, generation: u64) -> Option<bool> {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation {
                return None;
            }
            let (installed, manual) = match phase {
                PreloadClaimPhase::SwappedNatural => (PreloadClaimPhase::InstalledNatural, false),
                PreloadClaimPhase::SwappedManual => (PreloadClaimPhase::InstalledManual, true),
                _ => return None,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, installed),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return Some(manual);
            }
        }
    }

    pub(crate) fn request_preload_cancel(&self, expected_generation: u64) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (generation, phase) = decode_preload_claim(current);
            if generation != expected_generation {
                return false;
            }
            let next = match phase {
                PreloadClaimPhase::Idle
                | PreloadClaimPhase::Staged
                | PreloadClaimPhase::Published => PreloadClaimPhase::Withdrawn,
                PreloadClaimPhase::Armed | PreloadClaimPhase::PublishedArmed => {
                    PreloadClaimPhase::Cancelled
                }
                PreloadClaimPhase::Cancelled => return true,
                PreloadClaimPhase::Withdrawn => return !self.gapless_swap_pending(),
                PreloadClaimPhase::ClaimedNatural
                | PreloadClaimPhase::ClaimedManual
                | PreloadClaimPhase::SwappedNatural
                | PreloadClaimPhase::SwappedManual
                | PreloadClaimPhase::InstalledNatural
                | PreloadClaimPhase::InstalledManual => return false,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                self.notify_gapless_owner_receipt(generation, OUTCOME_ABANDONED);
                return true;
            }
        }
    }

    pub(crate) fn cancel_manual_promote(&self, generation: u64) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation
                || !matches!(
                    phase,
                    PreloadClaimPhase::Staged
                        | PreloadClaimPhase::Armed
                        | PreloadClaimPhase::Published
                        | PreloadClaimPhase::PublishedArmed
                )
            {
                return false;
            }
            let next = match phase {
                PreloadClaimPhase::Armed | PreloadClaimPhase::PublishedArmed => {
                    PreloadClaimPhase::Cancelled
                }
                _ => PreloadClaimPhase::Withdrawn,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return true;
            }
        }
    }

    pub(crate) fn abandon_claimed_preload(&self, generation: u64) {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation
                || !matches!(
                    phase,
                    PreloadClaimPhase::ClaimedNatural
                        | PreloadClaimPhase::ClaimedManual
                        | PreloadClaimPhase::SwappedNatural
                        | PreloadClaimPhase::SwappedManual
                )
            {
                return;
            }
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, PreloadClaimPhase::Cancelled),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                self.notify_gapless_owner_receipt(generation, OUTCOME_ABANDONED);
                return;
            }
        }
    }

    pub(crate) fn preload_swap_claimed(&self) -> bool {
        self.gapless_identity_publication_pending()
            || matches!(
                self.preload_claim_snapshot().1,
                PreloadClaimPhase::ClaimedNatural
                    | PreloadClaimPhase::ClaimedManual
                    | PreloadClaimPhase::SwappedNatural
                    | PreloadClaimPhase::SwappedManual
                    | PreloadClaimPhase::InstalledNatural
                    | PreloadClaimPhase::InstalledManual
            )
    }

    pub(crate) fn withdraw_staged_preload(&self) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (generation, phase) = decode_preload_claim(current);
            let next = match phase {
                PreloadClaimPhase::Idle
                | PreloadClaimPhase::Staged
                | PreloadClaimPhase::Published => PreloadClaimPhase::Withdrawn,
                PreloadClaimPhase::Armed | PreloadClaimPhase::PublishedArmed => {
                    PreloadClaimPhase::Cancelled
                }
                PreloadClaimPhase::Cancelled | PreloadClaimPhase::Withdrawn => return true,
                PreloadClaimPhase::ClaimedNatural
                | PreloadClaimPhase::ClaimedManual
                | PreloadClaimPhase::SwappedNatural
                | PreloadClaimPhase::SwappedManual
                | PreloadClaimPhase::InstalledNatural
                | PreloadClaimPhase::InstalledManual => return false,
            };
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                self.notify_gapless_owner_receipt(generation, OUTCOME_ABANDONED);
                return true;
            }
        }
    }

    fn claim_gapless_publication(&self, generation: u64) -> bool {
        if !self.gapless_swap_pending() {
            return false;
        }
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation
                || !matches!(
                    phase,
                    PreloadClaimPhase::InstalledNatural | PreloadClaimPhase::InstalledManual
                )
            {
                return false;
            }
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, PreloadClaimPhase::Withdrawn),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return true;
            }
        }
    }

    fn complete_gapless_publication(&self, generation: u64) {
        self.preload
            .gapless_published_generation
            .store(generation, Ordering::Release);
    }

    pub(crate) fn discard_gapless_swap(&self) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (generation, phase) = decode_preload_claim(current);
            let next = match phase {
                PreloadClaimPhase::Idle
                | PreloadClaimPhase::Staged
                | PreloadClaimPhase::Published
                | PreloadClaimPhase::Withdrawn
                | PreloadClaimPhase::Cancelled => PreloadClaimPhase::Withdrawn,
                PreloadClaimPhase::Armed | PreloadClaimPhase::PublishedArmed => {
                    PreloadClaimPhase::Cancelled
                }
                PreloadClaimPhase::ClaimedNatural
                | PreloadClaimPhase::ClaimedManual
                | PreloadClaimPhase::SwappedNatural
                | PreloadClaimPhase::SwappedManual
                | PreloadClaimPhase::InstalledNatural
                | PreloadClaimPhase::InstalledManual => return false,
            };
            if current == encode_preload_claim(generation, next) {
                return true;
            }
            if self
                .preload
                .preload_claim
                .compare_exchange_weak(
                    current,
                    encode_preload_claim(generation, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                self.notify_gapless_owner_receipt(generation, OUTCOME_ABANDONED);
                return true;
            }
        }
    }

    pub(crate) fn clear_pending_preload_if_matches(
        &self,
        path: &str,
        entry_id: Option<i64>,
    ) -> bool {
        let mut pending_path = self.preload.pending_file_path.write();
        if pending_path.as_deref() != Some(path) || self.pending_queue_entry_id() != entry_id {
            return false;
        }
        if !self.withdraw_staged_preload() {
            return false;
        }
        self.set_pending_queue_entry_id(None);
        *pending_path = None;
        true
    }

    pub(crate) fn preload_failed_for_load(&self, load_generation: u64) -> bool {
        self.preload
            .preload_failed_load_generation
            .load(Ordering::Acquire)
            == load_generation
            && self
                .preload
                .preload_failed_preload_generation
                .load(Ordering::Acquire)
                == self.preload_generation()
    }

    pub(crate) fn clear_preload_failure(&self) {
        self.preload
            .preload_failed_load_generation
            .store(u64::MAX, Ordering::Release);

        self.preload
            .preload_failed_preload_generation
            .store(0, Ordering::Release);

        self.preload
            .preload_failed_entry_id
            .store(NO_QUEUE_ENTRY_ID, Ordering::Release);
    }

    pub(crate) fn clear_preload_failure_if_next_changed(
        &self,

        next_entry_id: Option<i64>,
    ) -> Option<i64> {
        let _publication = self.preload.preload_publication.lock();

        if self
            .preload
            .preload_failed_load_generation
            .load(Ordering::Acquire)
            != u64::MAX
            && decode_queue_entry_id(self.preload.preload_failed_entry_id.load(Ordering::Acquire))
                != next_entry_id
        {
            let failed_entry =
                decode_queue_entry_id(self.preload.preload_failed_entry_id.load(Ordering::Acquire));

            self.preload
                .preload_failed_load_generation
                .store(u64::MAX, Ordering::Release);

            self.preload
                .preload_failed_preload_generation
                .store(0, Ordering::Release);

            self.preload
                .preload_failed_entry_id
                .store(NO_QUEUE_ENTRY_ID, Ordering::Release);

            return failed_entry;
        }

        None
    }

    pub(crate) fn failed_preload_entry_for_load(&self, load_generation: u64) -> Option<i64> {
        if !self.preload_failed_for_load(load_generation) {
            return None;
        }

        decode_queue_entry_id(self.preload.preload_failed_entry_id.load(Ordering::Acquire))
    }

    #[cfg(test)]
    pub(crate) fn report_preload_failure(
        &self,

        load_generation: u64,

        preload_generation: u64,

        entry_id: Option<i64>,
    ) {
        let _publication = self.preload.preload_publication.lock();

        self.report_preload_failure_locked(load_generation, preload_generation, entry_id);
    }

    pub(crate) fn report_preload_failure_locked(
        &self,

        load_generation: u64,

        preload_generation: u64,

        entry_id: Option<i64>,
    ) {
        self.suppress_preload_after_failure_for_generation(
            load_generation,
            preload_generation,
            entry_id,
        );

        if let Some(entry_id) = entry_id {
            *self.preload.preload_failure_entry.lock() = Some((entry_id, preload_generation));

            self.events
                .event_flags
                .fetch_or(EVENT_PRELOAD_FAILED, Ordering::Release);
        }
    }

    pub(crate) fn suppress_preload_after_failure(
        &self,

        load_generation: u64,

        entry_id: Option<i64>,
    ) {
        self.suppress_preload_after_failure_for_generation(
            load_generation,
            self.preload_generation(),
            entry_id,
        );
    }

    pub(crate) fn suppress_preload_after_failure_for_generation(
        &self,

        load_generation: u64,

        preload_generation: u64,

        entry_id: Option<i64>,
    ) {
        self.preload.needs_preload.store(false, Ordering::Release);

        self.preload
            .preload_failed_entry_id
            .store(encode_queue_entry_id(entry_id), Ordering::Relaxed);

        self.preload
            .preload_failed_load_generation
            .store(load_generation, Ordering::Release);

        self.preload
            .preload_failed_preload_generation
            .fetch_max(preload_generation, Ordering::AcqRel);
    }

    pub(crate) fn take_preload_failure_entry(&self) -> Option<(i64, u64)> {
        self.preload.preload_failure_entry.lock().take()
    }

    pub(crate) fn restore_preload_failure_entry(&self, entry: Option<(i64, u64)>) {
        if let Some(entry) = entry {
            let mut pending = self.preload.preload_failure_entry.lock();

            if pending.is_none() {
                *pending = Some(entry);
            }

            self.events
                .event_flags
                .fetch_or(EVENT_PRELOAD_FAILED, Ordering::Release);
        }
    }

    pub(crate) fn take_pending_queue_entry_id(&self) -> Option<i64> {
        decode_queue_entry_id(
            self.preload
                .pending_queue_entry_id
                .swap(NO_QUEUE_ENTRY_ID, Ordering::AcqRel),
        )
    }

    pub(crate) fn disarm_manual_promote(&self) {
        let (generation, phase) = self.preload_claim_snapshot();
        if matches!(
            phase,
            PreloadClaimPhase::Armed | PreloadClaimPhase::PublishedArmed
        ) {
            let _ = self.cancel_manual_promote(generation);
        }
    }

    pub(crate) fn preload_in_progress_generation(&self) -> Option<u64> {
        let (generation, phase) = self.preload_claim_snapshot();
        (generation != 0 && matches!(phase, PreloadClaimPhase::Staged | PreloadClaimPhase::Armed))
            .then_some(generation)
    }
}

#[cfg(test)]
mod claim_tests {
    use super::*;

    #[test]
    fn completion_waits_for_owner_and_preserves_published_receipt() {
        let shared = SharedState::new();
        let load = shared.loading.load_generation.load(Ordering::Acquire);
        let token = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.publish_pending_preload_owner(token));
        assert_eq!(shared.claim_preload_for_activation(token), Some(false));
        assert!(shared.mark_preload_swapped(token, false));
        assert_eq!(shared.mark_preload_installed(token), Some(false));
        assert_eq!(
            shared.gapless_completion(load, token),
            GaplessCompletion::Pending
        );
        shared.publish_gapless_owner_receipt();
        assert_eq!(
            shared.gapless_completion(load, token),
            GaplessCompletion::Activated
        );
        assert_eq!(
            shared.gapless_completion(load.wrapping_add(1), token),
            GaplessCompletion::Stale
        );
    }

    #[test]
    fn timeout_cancel_and_callback_claim_are_mutually_exclusive() {
        let shared = SharedState::new();
        shared.state.store(PlayerState::Playing);
        let token = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.arm_manual_promote(token));
        assert!(shared.cancel_manual_promote(token));
        assert_eq!(shared.claim_preload_for_activation(token), None);
        assert_eq!(
            shared.preload_claim_snapshot(),
            (token, PreloadClaimPhase::Cancelled)
        );

        let next = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.publish_pending_preload_owner(next));
        assert_eq!(shared.claim_preload_for_activation(next), Some(false));
        assert!(!shared.cancel_manual_promote(next));
        assert_eq!(
            shared.preload_claim_snapshot(),
            (next, PreloadClaimPhase::ClaimedNatural)
        );
    }

    #[test]
    fn discard_cannot_erase_claim_after_rt_swap_before_swapped_receipt() {
        let shared = SharedState::new();
        let generation = shared.begin_preload("next.wav".into(), Some(9)).unwrap();
        assert!(shared.publish_pending_preload_owner(generation));
        assert_eq!(shared.claim_preload_for_activation(generation), Some(false));

        let active = Arc::new(crate::player::streaming::rt_view::StreamingRtView::new());
        let pending = Arc::new(crate::player::streaming::rt_view::StreamingRtView::new());
        shared
            .streaming
            .windowed_session_rt
            .store(Some(Arc::clone(&active)));
        let expected = Some(Arc::clone(&active));
        let displaced = shared
            .streaming
            .windowed_session_rt
            .compare_and_swap(&expected, Some(Arc::clone(&pending)));
        assert!(
            displaced
                .as_ref()
                .is_some_and(|rt| Arc::ptr_eq(rt, &active))
        );
        drop(displaced);

        assert!(!shared.discard_gapless_swap());
        assert_eq!(
            shared.preload_claim_snapshot(),
            (generation, PreloadClaimPhase::ClaimedNatural)
        );
        assert!(shared.mark_preload_swapped(generation, false));
        assert_eq!(
            shared.preload_claim_snapshot(),
            (generation, PreloadClaimPhase::SwappedNatural)
        );
        assert!(Arc::ptr_eq(
            shared
                .streaming
                .windowed_session_rt
                .load_full()
                .as_ref()
                .unwrap(),
            &pending
        ));
    }
}

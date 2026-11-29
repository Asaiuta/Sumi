use super::*;

impl SharedState {
    /// A staged RT is current only for the same playback load and queue entry.
    /// Lock-free: consulted by both callers polling readiness and the callback.
    pub(crate) fn matches_pending_preload(
        &self,
        identity: crate::player::streaming::rt_view::PendingPreloadIdentity,
    ) -> bool {
        identity.load_generation == self.loading.load_generation.load(Ordering::Acquire)
            && identity.preload_generation
                == self.preload.preload_generation.load(Ordering::Acquire)
            && identity.queue_entry_id == self.pending_queue_entry_id()
            && identity.load_generation
                == self
                    .preload
                    .streaming_pending_generation
                    .load(Ordering::Acquire)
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

        if self.preload.streaming_pending_ready.load(Ordering::Acquire)
            || self.preload.gapless_swap_pending.load(Ordering::Acquire)
        {
            return Err("Gapless preload is ready or awaiting metadata publication".into());
        }

        let previous = self
            .preload
            .preload_generation
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_PRELOAD_CLAIM_GENERATION).then_some(current + 1)
            })
            .map_err(|_| "Gapless preload generation exhausted".to_string())?;
        let generation = previous + 1;
        self.preload.preload_claim.store(
            encode_preload_claim(generation, PreloadClaimPhase::Staged),
            Ordering::Release,
        );

        self.clear_preload_failure();
        self.preload.needs_preload.store(false, Ordering::Release);
        self.preload
            .cancel_preload_signal
            .store(false, Ordering::Release);
        *self.pending_metadata.write() = None;
        *self.pending_cached_loudness.write() = None;
        self.publish_pending_preload(path, entry_id);
        self.preload
            .preload_inflight_generation
            .store(generation, Ordering::Release);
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
        if self.preload.preload_generation.load(Ordering::Acquire) != generation
            || self.preload.cancel_preload_signal.load(Ordering::Acquire)
        {
            None
        } else {
            Some(publication)
        }
    }

    pub(crate) fn preload_claim_snapshot(&self) -> (u64, PreloadClaimPhase) {
        decode_preload_claim(self.preload.preload_claim.load(Ordering::Acquire))
    }

    pub(crate) fn arm_manual_promote(&self, generation: u64) -> bool {
        self.diagnostics
            .manual_next_promote_requested_count
            .fetch_add(1, Ordering::Relaxed);
        if generation != self.preload.preload_generation.load(Ordering::Acquire)
            || self.state.load() != PlayerState::Playing
        {
            return false;
        }

        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation {
                return false;
            }
            match phase {
                PreloadClaimPhase::Staged => {
                    self.preload
                        .streaming_promote_generation
                        .store(generation, Ordering::Release);
                    self.preload
                        .streaming_promote_outcome
                        .store(OUTCOME_PENDING, Ordering::Release);
                    if self
                        .preload
                        .preload_claim
                        .compare_exchange_weak(
                            current,
                            encode_preload_claim(generation, PreloadClaimPhase::Armed),
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        self.preload
                            .streaming_promote_requested
                            .store(true, Ordering::Release);
                        return true;
                    }
                }
                PreloadClaimPhase::Armed
                | PreloadClaimPhase::ClaimedManual
                | PreloadClaimPhase::SwappedManual
                | PreloadClaimPhase::InstalledManual => return true,
                PreloadClaimPhase::ClaimedNatural
                | PreloadClaimPhase::SwappedNatural
                | PreloadClaimPhase::InstalledNatural => {
                    self.preload
                        .streaming_promote_generation
                        .store(generation, Ordering::Release);
                    self.preload
                        .streaming_promote_outcome
                        .store(OUTCOME_PENDING, Ordering::Release);
                    return true;
                }
                PreloadClaimPhase::Idle
                | PreloadClaimPhase::Cancelled
                | PreloadClaimPhase::Withdrawn => return false,
            }
        }
    }

    pub(crate) fn release_manual_promote_to_staged(&self, generation: u64) -> bool {
        if self
            .preload
            .preload_claim
            .compare_exchange(
                encode_preload_claim(generation, PreloadClaimPhase::Armed),
                encode_preload_claim(generation, PreloadClaimPhase::Staged),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return false;
        }
        self.preload
            .streaming_promote_requested
            .store(false, Ordering::Release);
        self.preload
            .streaming_promote_outcome
            .store(OUTCOME_IDLE, Ordering::Release);
        true
    }

    pub(crate) fn claim_preload_for_activation(&self, generation: u64) -> Option<bool> {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation {
                return None;
            }
            let (next, manual) = match phase {
                PreloadClaimPhase::Staged => (PreloadClaimPhase::ClaimedNatural, false),
                PreloadClaimPhase::Armed => (PreloadClaimPhase::ClaimedManual, true),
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
            PreloadClaimPhase::Armed
        } else {
            PreloadClaimPhase::Staged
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
        if self
            .preload
            .preload_claim
            .compare_exchange(
                encode_preload_claim(generation, claimed),
                encode_preload_claim(generation, swapped),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            self.preload
                .gapless_swap_preload_generation
                .store(generation, Ordering::Release);
            true
        } else {
            false
        }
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
                PreloadClaimPhase::Idle | PreloadClaimPhase::Staged => PreloadClaimPhase::Withdrawn,
                PreloadClaimPhase::Armed => PreloadClaimPhase::Cancelled,
                PreloadClaimPhase::Cancelled => return true,
                PreloadClaimPhase::Withdrawn => {
                    return !self.preload.gapless_swap_pending.load(Ordering::Acquire);
                }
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
                self.preload
                    .streaming_promote_requested
                    .store(false, Ordering::Release);
                self.preload
                    .streaming_promote_outcome
                    .store(OUTCOME_ABANDONED, Ordering::Release);
                self.preload
                    .manual_promote_receipt
                    .send_replace((generation, OUTCOME_ABANDONED));
                return true;
            }
        }
    }

    pub(crate) fn cancel_manual_promote(&self, generation: u64) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (current_generation, phase) = decode_preload_claim(current);
            if current_generation != generation
                || !matches!(phase, PreloadClaimPhase::Staged | PreloadClaimPhase::Armed)
            {
                return false;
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
                self.preload
                    .streaming_promote_requested
                    .store(false, Ordering::Release);
                self.preload
                    .streaming_promote_outcome
                    .store(OUTCOME_ABANDONED, Ordering::Release);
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
                self.preload
                    .gapless_swap_pending
                    .store(false, Ordering::Release);
                self.preload
                    .streaming_promote_requested
                    .store(false, Ordering::Release);
                self.preload
                    .streaming_promote_outcome
                    .store(OUTCOME_ABANDONED, Ordering::Release);
                self.preload
                    .manual_promote_receipt
                    .send_replace((generation, OUTCOME_ABANDONED));
                return;
            }
        }
    }

    pub(crate) fn preload_swap_claimed(&self) -> bool {
        matches!(
            self.preload_claim_snapshot().1,
            PreloadClaimPhase::ClaimedNatural
                | PreloadClaimPhase::ClaimedManual
                | PreloadClaimPhase::SwappedNatural
                | PreloadClaimPhase::SwappedManual
                | PreloadClaimPhase::InstalledNatural
                | PreloadClaimPhase::InstalledManual
        )
    }

    #[cfg(test)]
    pub(crate) fn claim_staged_preload(&self) -> bool {
        let generation = self.preload.preload_generation.load(Ordering::Acquire);
        self.claim_preload_for_activation(generation).is_some()
    }

    /// Control side, under `preload_publication`: cancel only before callback claim.
    pub(crate) fn withdraw_staged_preload(&self) -> bool {
        loop {
            let current = self.preload.preload_claim.load(Ordering::Acquire);
            let (generation, phase) = decode_preload_claim(current);
            let next = match phase {
                PreloadClaimPhase::Idle | PreloadClaimPhase::Staged => PreloadClaimPhase::Withdrawn,
                PreloadClaimPhase::Armed => PreloadClaimPhase::Cancelled,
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
                self.preload
                    .streaming_promote_requested
                    .store(false, Ordering::Release);
                self.preload
                    .streaming_promote_outcome
                    .store(OUTCOME_ABANDONED, Ordering::Release);
                self.preload
                    .manual_promote_receipt
                    .send_replace((generation, OUTCOME_ABANDONED));
                return true;
            }
        }
    }

    pub(crate) fn claim_gapless_publication(&self, generation: u64) -> bool {
        if !self.preload.gapless_swap_pending.load(Ordering::Acquire) {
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

    pub(crate) fn complete_gapless_publication(&self, generation: u64) {
        self.preload
            .gapless_published_generation
            .store(generation, Ordering::Release);
        self.preload
            .gapless_swap_pending
            .store(false, Ordering::Release);
    }

    /// Invalidate the token on track replacement, including an uninstalled swap.
    /// Called under `preload_publication`.
    pub(crate) fn discard_gapless_swap(&self) {
        let (generation, _) = self.preload_claim_snapshot();
        self.preload.preload_claim.store(
            encode_preload_claim(generation, PreloadClaimPhase::Withdrawn),
            Ordering::Release,
        );
        self.preload
            .gapless_swap_pending
            .store(false, Ordering::Release);
        self.preload
            .streaming_promote_requested
            .store(false, Ordering::Release);
        self.preload
            .streaming_promote_outcome
            .store(OUTCOME_ABANDONED, Ordering::Release);
        self.preload
            .manual_promote_receipt
            .send_replace((generation, OUTCOME_ABANDONED));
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

        self.set_pending_queue_entry_id(None);

        *pending_path = None;

        self.preload
            .preload_inflight_generation
            .store(0, Ordering::Release);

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
                == self.preload.preload_generation.load(Ordering::Acquire)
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
            self.preload.preload_generation.load(Ordering::Acquire),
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

    /// Disarm a promote the caller gave up on. Never leaves a request armed: the
    ///
    /// callback would otherwise swap on a load that already moved on.
    pub(crate) fn disarm_manual_promote(&self) {
        let (generation, phase) = self.preload_claim_snapshot();
        if phase == PreloadClaimPhase::Armed {
            let _ = self.cancel_manual_promote(generation);
        }
    }

    pub(crate) fn preload_in_progress(&self) -> bool {
        let generation = self
            .preload
            .preload_inflight_generation
            .load(Ordering::Acquire);

        generation != 0 && generation == self.preload.preload_generation.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod claim_tests {
    use super::*;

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
        assert_eq!(shared.claim_preload_for_activation(next), Some(false));
        assert!(!shared.cancel_manual_promote(next));
        assert_eq!(
            shared.preload_claim_snapshot(),
            (next, PreloadClaimPhase::ClaimedNatural)
        );
    }
}

use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::geometry::PcmWindowGeometry;
use super::protocol::{
    abort_write_slot, append_write_slot, claim_write_slot, decode_identity, decode_stamp,
    encode_identity, encode_stamp, ensure_sequence, publish_write_slot, slot_transition_error,
    IdentityResetGuard,
};
use super::{
    PcmWindow, PcmWindowAccessError, PublishedSlot, SlotState, MAX_EPOCH, READY_STATE, VACANT_STAMP,
};

pub struct PcmWindowWriter {
    pub(super) window: Arc<PcmWindow>,
}

impl fmt::Debug for PcmWindowWriter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PcmWindowWriter")
            .field("window", &self.window)
            .finish()
    }
}

impl PcmWindowWriter {
    pub fn geometry(&self) -> PcmWindowGeometry {
        self.window.geometry
    }

    pub fn try_claim(
        &mut self,
        expected_epoch: u64,
        sequence: u64,
        reclaim_before_sequence: u64,
    ) -> Result<WriteSlot<'_>, PcmWindowAccessError> {
        let slot_index = claim_write_slot(
            &self.window,
            expected_epoch,
            sequence,
            reclaim_before_sequence,
        )?;
        Ok(WriteSlot {
            window: &self.window,
            slot_index,
            sequence,
            initialized_samples: 0,
            published: false,
        })
    }

    /// Claim a slot with an owned guard that may remain live across decoder or
    /// resampler calls. The guard is non-clonable and preserves the same stamp
    /// protocol as [`Self::try_claim`].
    pub fn try_claim_owned(
        &mut self,
        expected_epoch: u64,
        sequence: u64,
        reclaim_before_sequence: u64,
    ) -> Result<OwnedWriteSlot, PcmWindowAccessError> {
        let slot_index = claim_write_slot(
            &self.window,
            expected_epoch,
            sequence,
            reclaim_before_sequence,
        )?;
        Ok(OwnedWriteSlot {
            window: Arc::clone(&self.window),
            slot_index,
            sequence,
            initialized_samples: 0,
            published: false,
        })
    }

    pub fn try_reclaim(
        &mut self,
        expected_epoch: u64,
        sequence: u64,
        reclaim_before_sequence: u64,
    ) -> Result<(), PcmWindowAccessError> {
        ensure_sequence(sequence)?;
        if sequence >= reclaim_before_sequence {
            return Err(PcmWindowAccessError::SlotNotReclaimable {
                slot_index: self.window.geometry.slot_index(sequence),
                existing_sequence: sequence,
                reclaim_before_sequence,
            });
        }
        let expected_identity = self.window.checked_identity(expected_epoch)?;
        let slot_index = self.window.geometry.slot_index(sequence);
        let meta = &self.window.slots[slot_index];
        let ready_stamp = encode_stamp(sequence, READY_STATE)?;
        meta.stamp
            .compare_exchange(
                ready_stamp,
                VACANT_STAMP,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|actual_stamp| slot_transition_error(slot_index, sequence, actual_stamp))?;
        meta.valid_frames.store(0, Ordering::Relaxed);
        self.window
            .ensure_identity_unchanged(expected_identity, expected_epoch)
    }

    pub fn try_reset_epoch(
        &mut self,
        requested_epoch: u64,
        new_origin_frame: u64,
    ) -> Result<(), PcmWindowAccessError> {
        if requested_epoch > MAX_EPOCH {
            return Err(PcmWindowAccessError::EpochOverflow {
                epoch: requested_epoch,
            });
        }

        let current_identity = self.window.identity.load(Ordering::Acquire);
        let (current_epoch, resetting) = decode_identity(current_identity);
        if resetting {
            return Err(PcmWindowAccessError::ResetInProgress {
                epoch: current_epoch,
            });
        }
        if requested_epoch <= current_epoch {
            return Err(PcmWindowAccessError::NonMonotonicEpoch {
                current: current_epoch,
                requested: requested_epoch,
            });
        }

        self.window
            .identity
            .compare_exchange(
                current_identity,
                encode_identity(current_epoch, true),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|actual_identity| {
                let (epoch, is_resetting) = decode_identity(actual_identity);
                if is_resetting {
                    PcmWindowAccessError::ResetInProgress { epoch }
                } else {
                    PcmWindowAccessError::EpochMismatch {
                        expected: current_epoch,
                        actual: epoch,
                    }
                }
            })?;
        let reset_guard = IdentityResetGuard::new(&self.window.identity, current_identity);

        for (slot_index, meta) in self.window.slots.iter().enumerate() {
            let decoded = decode_stamp(meta.stamp.load(Ordering::Acquire))?;
            if matches!(decoded.state, SlotState::Writing | SlotState::Reading) {
                return Err(PcmWindowAccessError::SlotBusy {
                    slot_index,
                    state: decoded.state,
                });
            }
        }

        for meta in self.window.slots.iter() {
            loop {
                let observed = meta.stamp.load(Ordering::Acquire);
                match decode_stamp(observed)?.state {
                    SlotState::Vacant => break,
                    SlotState::Ready => {
                        if meta
                            .stamp
                            .compare_exchange(
                                observed,
                                VACANT_STAMP,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            break;
                        }
                    }
                    // A role that raced the reset gate must observe the changed
                    // identity, release immediately, and cannot reach caller code.
                    SlotState::Writing | SlotState::Reading => std::hint::spin_loop(),
                }
            }
            meta.valid_frames.store(0, Ordering::Relaxed);
        }

        self.window
            .origin_frame
            .store(new_origin_frame, Ordering::Relaxed);
        reset_guard.commit(encode_identity(requested_epoch, false));
        Ok(())
    }
}

pub struct WriteSlot<'a> {
    window: &'a PcmWindow,
    slot_index: usize,
    sequence: u64,
    initialized_samples: usize,
    published: bool,
}

impl WriteSlot<'_> {
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn remaining_samples(&self) -> usize {
        self.window
            .geometry
            .slot_samples
            .saturating_sub(self.initialized_samples)
    }

    pub fn append_interleaved(&mut self, samples: &[f64]) -> Result<(), PcmWindowAccessError> {
        append_write_slot(
            self.window,
            self.slot_index,
            &mut self.initialized_samples,
            samples,
        )
    }

    pub fn publish(mut self) -> Result<PublishedSlot, PcmWindowAccessError> {
        let published = publish_write_slot(
            self.window,
            self.slot_index,
            self.sequence,
            self.initialized_samples,
        )?;
        self.published = true;
        Ok(published)
    }
}

impl Drop for WriteSlot<'_> {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        abort_write_slot(self.window, self.slot_index);
    }
}

/// Owned producer claim for one physical PCM slot.
pub struct OwnedWriteSlot {
    window: Arc<PcmWindow>,
    slot_index: usize,
    sequence: u64,
    initialized_samples: usize,
    published: bool,
}

impl OwnedWriteSlot {
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn remaining_samples(&self) -> usize {
        self.window
            .geometry
            .slot_samples
            .saturating_sub(self.initialized_samples)
    }

    pub fn append_interleaved(&mut self, samples: &[f64]) -> Result<(), PcmWindowAccessError> {
        append_write_slot(
            &self.window,
            self.slot_index,
            &mut self.initialized_samples,
            samples,
        )
    }

    pub fn publish(mut self) -> Result<PublishedSlot, PcmWindowAccessError> {
        let published = publish_write_slot(
            &self.window,
            self.slot_index,
            self.sequence,
            self.initialized_samples,
        )?;
        self.published = true;
        Ok(published)
    }
}

impl Drop for OwnedWriteSlot {
    fn drop(&mut self) {
        if !self.published {
            abort_write_slot(&self.window, self.slot_index);
        }
    }
}

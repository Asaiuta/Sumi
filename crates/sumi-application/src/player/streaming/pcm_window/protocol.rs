use super::{
    DecodedStamp, MAX_SEQUENCE, PcmWindow, PcmWindowAccessError, PublishedSlot, READING_STATE,
    READY_STATE, RESETTING_BIT, STAMP_STATE_MASK, SlotState, VACANT_STAMP, WRITING_STATE,
};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) fn floor_power_of_two(value: usize) -> usize {
    debug_assert!(value > 0);
    1usize << (usize::BITS - value.leading_zeros() - 1)
}

pub(super) fn ensure_sequence(sequence: u64) -> Result<(), PcmWindowAccessError> {
    if sequence > MAX_SEQUENCE {
        Err(PcmWindowAccessError::SequenceOverflow { sequence })
    } else {
        Ok(())
    }
}

pub(super) fn encode_stamp(sequence: u64, state: u64) -> Result<u64, PcmWindowAccessError> {
    ensure_sequence(sequence)?;
    Ok(((sequence + 1) << 2) | state)
}

pub(super) fn decode_stamp(stamp: u64) -> Result<DecodedStamp, PcmWindowAccessError> {
    if stamp == VACANT_STAMP {
        return Ok(DecodedStamp {
            state: SlotState::Vacant,
            sequence: None,
        });
    }
    let state = match stamp & STAMP_STATE_MASK {
        WRITING_STATE => SlotState::Writing,
        READY_STATE => SlotState::Ready,
        READING_STATE => SlotState::Reading,
        _ => return Err(PcmWindowAccessError::InvalidStamp { stamp }),
    };
    let encoded_sequence = stamp >> 2;
    let sequence = encoded_sequence
        .checked_sub(1)
        .ok_or(PcmWindowAccessError::InvalidStamp { stamp })?;
    Ok(DecodedStamp {
        state,
        sequence: Some(sequence),
    })
}

pub(super) fn slot_transition_error(
    slot_index: usize,
    expected_sequence: u64,
    actual_stamp: u64,
) -> PcmWindowAccessError {
    match decode_stamp(actual_stamp) {
        Ok(DecodedStamp {
            state: state @ (SlotState::Writing | SlotState::Reading),
            ..
        }) => PcmWindowAccessError::SlotBusy { slot_index, state },
        _ => PcmWindowAccessError::SequenceUnavailable {
            slot_index,
            expected_sequence,
        },
    }
}

pub(super) fn encode_identity(epoch: u64, resetting: bool) -> u64 {
    (epoch << 1) | u64::from(resetting)
}

pub(super) fn decode_identity(identity: u64) -> (u64, bool) {
    (identity >> 1, identity & RESETTING_BIT != 0)
}

pub(super) struct IdentityResetGuard<'a> {
    identity: &'a AtomicU64,
    previous_identity: u64,
    committed: bool,
}

impl<'a> IdentityResetGuard<'a> {
    pub(super) fn new(identity: &'a AtomicU64, previous_identity: u64) -> Self {
        Self {
            identity,
            previous_identity,
            committed: false,
        }
    }

    pub(super) fn commit(mut self, new_identity: u64) {
        self.identity.store(new_identity, Ordering::Release);
        self.committed = true;
    }
}

impl Drop for IdentityResetGuard<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.identity
                .store(self.previous_identity, Ordering::Release);
        }
    }
}

pub(super) fn claim_write_slot(
    window: &PcmWindow,
    expected_epoch: u64,
    sequence: u64,
    reclaim_before_sequence: u64,
) -> Result<usize, PcmWindowAccessError> {
    ensure_sequence(sequence)?;
    let expected_identity = window.checked_identity(expected_epoch)?;
    let slot_index = window.geometry.slot_index(sequence);
    let meta = &window.slots[slot_index];
    let writing_stamp = encode_stamp(sequence, WRITING_STATE)?;
    let observed_stamp = meta.stamp.load(Ordering::Acquire);
    let decoded = decode_stamp(observed_stamp)?;

    match decoded.state {
        SlotState::Vacant => {}
        SlotState::Ready => {
            let Some(existing_sequence) = decoded.sequence else {
                return Err(PcmWindowAccessError::InvalidStamp {
                    stamp: observed_stamp,
                });
            };
            if existing_sequence >= reclaim_before_sequence {
                return Err(PcmWindowAccessError::SlotNotReclaimable {
                    slot_index,
                    existing_sequence,
                    reclaim_before_sequence,
                });
            }
        }
        state @ (SlotState::Writing | SlotState::Reading) => {
            return Err(PcmWindowAccessError::SlotBusy { slot_index, state });
        }
    }

    meta.stamp
        .compare_exchange(
            observed_stamp,
            writing_stamp,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .map_err(|actual_stamp| slot_transition_error(slot_index, sequence, actual_stamp))?;
    if let Err(error) = window.ensure_identity_unchanged(expected_identity, expected_epoch) {
        meta.stamp.store(observed_stamp, Ordering::Release);
        return Err(error);
    }
    meta.valid_frames.store(0, Ordering::Relaxed);
    Ok(slot_index)
}

pub(super) fn append_write_slot(
    window: &PcmWindow,
    slot_index: usize,
    initialized_samples: &mut usize,
    samples: &[f64],
) -> Result<(), PcmWindowAccessError> {
    let channels = window.geometry.channels;
    if !samples.len().is_multiple_of(channels) {
        return Err(PcmWindowAccessError::IncompleteFrame {
            samples: samples.len(),
            channels,
        });
    }
    let remaining_samples = window
        .geometry
        .slot_samples
        .saturating_sub(*initialized_samples);
    if samples.len() > remaining_samples {
        return Err(PcmWindowAccessError::SlotCapacityExceeded {
            requested_samples: samples.len(),
            remaining_samples,
        });
    }
    if samples.is_empty() {
        return Ok(());
    }

    let slot_offset = window.slot_sample_offset(slot_index);
    let destination = window.storage.slot_ptr(slot_offset + *initialized_samples);
    // SAFETY: the Writing stamp gives the guard exclusive access to this
    // physical slot. Geometry and capacity checks keep the copy in bounds, and
    // safe callers cannot alias the hidden payload.
    unsafe {
        std::ptr::copy_nonoverlapping(samples.as_ptr(), destination.cast::<f64>(), samples.len())
    };
    *initialized_samples += samples.len();
    Ok(())
}

pub(super) fn publish_write_slot(
    window: &PcmWindow,
    slot_index: usize,
    sequence: u64,
    initialized_samples: usize,
) -> Result<PublishedSlot, PcmWindowAccessError> {
    if initialized_samples == 0 {
        return Err(PcmWindowAccessError::EmptyPublication);
    }
    let valid_frames = initialized_samples / window.geometry.channels;
    let valid_frames_u32 = u32::try_from(valid_frames)
        .map_err(|_| PcmWindowAccessError::InvalidPublishedFrameCount { valid_frames })?;
    let meta = &window.slots[slot_index];
    meta.valid_frames.store(valid_frames_u32, Ordering::Relaxed);
    meta.stamp
        .store(encode_stamp(sequence, READY_STATE)?, Ordering::Release);
    Ok(PublishedSlot {
        sequence,
        valid_frames,
    })
}

pub(super) fn abort_write_slot(window: &PcmWindow, slot_index: usize) {
    let meta = &window.slots[slot_index];
    meta.valid_frames.store(0, Ordering::Relaxed);
    // The old payload may already be overwritten. Aborting a claim must vacate
    // the slot instead of restoring an older Ready stamp.
    meta.stamp.store(VACANT_STAMP, Ordering::Release);
}

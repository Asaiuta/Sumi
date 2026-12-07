use super::FrameLocation;
use super::geometry::PcmWindowGeometry;
use super::protocol::{encode_stamp, ensure_sequence, slot_transition_error};
use super::{PcmWindow, PcmWindowAccessError, READING_STATE, READY_STATE};
use std::fmt;
use std::slice;
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub struct PcmWindowReader {
    pub(super) window: Arc<PcmWindow>,
}

impl PcmWindowReader {
    pub(crate) fn from_window(window: Arc<PcmWindow>) -> Self {
        Self { window }
    }

    pub(crate) fn into_window(self) -> Arc<PcmWindow> {
        self.window
    }
}

impl fmt::Debug for PcmWindowReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PcmWindowReader")
            .field("window", &self.window)
            .finish()
    }
}

impl PcmWindowReader {
    pub fn geometry(&self) -> PcmWindowGeometry {
        self.window.geometry
    }

    pub fn try_claim_sequence(
        &mut self,
        expected_epoch: u64,
        sequence: u64,
    ) -> Result<ReadSlot<'_>, PcmWindowAccessError> {
        self.try_claim_location(
            expected_epoch,
            FrameLocation {
                sequence,
                frame_offset: 0,
            },
        )
    }

    pub fn try_claim_frame(
        &mut self,
        expected_epoch: u64,
        absolute_frame: u64,
    ) -> Result<ReadSlot<'_>, PcmWindowAccessError> {
        let expected_identity = self.window.checked_identity(expected_epoch)?;
        let origin_frame = self.window.origin_frame.load(Ordering::Acquire);
        let location = self
            .window
            .geometry
            .frame_location(origin_frame, absolute_frame)?;
        self.claim_location_after_identity(expected_epoch, expected_identity, location)
    }

    fn try_claim_location(
        &mut self,
        expected_epoch: u64,
        location: FrameLocation,
    ) -> Result<ReadSlot<'_>, PcmWindowAccessError> {
        let expected_identity = self.window.checked_identity(expected_epoch)?;
        self.claim_location_after_identity(expected_epoch, expected_identity, location)
    }

    fn claim_location_after_identity(
        &mut self,
        expected_epoch: u64,
        expected_identity: u64,
        location: FrameLocation,
    ) -> Result<ReadSlot<'_>, PcmWindowAccessError> {
        ensure_sequence(location.sequence)?;
        let slot_index = self.window.geometry.slot_index(location.sequence);
        let meta = &self.window.slots[slot_index];
        let ready_stamp = encode_stamp(location.sequence, READY_STATE)?;
        let reading_stamp = encode_stamp(location.sequence, READING_STATE)?;
        meta.stamp
            .compare_exchange(
                ready_stamp,
                reading_stamp,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|actual_stamp| {
                slot_transition_error(slot_index, location.sequence, actual_stamp)
            })?;

        if let Err(error) = self
            .window
            .ensure_identity_unchanged(expected_identity, expected_epoch)
        {
            meta.stamp.store(ready_stamp, Ordering::Release);
            return Err(error);
        }

        let valid_frames = meta.valid_frames.load(Ordering::Relaxed) as usize;
        if valid_frames == 0 || valid_frames > self.window.geometry.slot_frames {
            meta.stamp.store(ready_stamp, Ordering::Release);
            return Err(PcmWindowAccessError::InvalidPublishedFrameCount { valid_frames });
        }
        if location.frame_offset >= valid_frames {
            meta.stamp.store(ready_stamp, Ordering::Release);
            return Err(PcmWindowAccessError::FrameUnavailable {
                frame_offset: location.frame_offset,
                valid_frames,
            });
        }

        Ok(ReadSlot {
            window: &self.window,
            slot_index,
            sequence: location.sequence,
            valid_frames,
            requested_frame_offset: location.frame_offset,
            released: false,
        })
    }
}

pub struct ReadSlot<'a> {
    window: &'a PcmWindow,
    slot_index: usize,
    sequence: u64,
    valid_frames: usize,
    requested_frame_offset: usize,
    released: bool,
}

impl ReadSlot<'_> {
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn valid_frames(&self) -> usize {
        self.valid_frames
    }

    pub fn requested_frame_offset(&self) -> usize {
        self.requested_frame_offset
    }

    pub fn samples(&self) -> &[f64] {
        let sample_count = self.valid_frames * self.window.geometry.channels;
        let slot_offset = self.window.slot_sample_offset(self.slot_index);
        let ptr = self.window.storage.slot_ptr(slot_offset).cast::<f64>();
        // SAFETY: a successful acquire CAS to `Reading(sequence)` happens after
        // the producer's Release publication. The producer initialized exactly
        // `valid_frames * channels` samples and cannot reclaim this slot until
        // this guard releases it.
        unsafe { slice::from_raw_parts(ptr.cast_const(), sample_count) }
    }

    pub fn samples_from_requested_frame(&self) -> &[f64] {
        let sample_offset = self.requested_frame_offset * self.window.geometry.channels;
        &self.samples()[sample_offset..]
    }

    pub fn copy_frames(
        &self,
        frame_offset: usize,
        output: &mut [f64],
    ) -> Result<usize, PcmWindowAccessError> {
        let channels = self.window.geometry.channels;
        if !output.len().is_multiple_of(channels) {
            return Err(PcmWindowAccessError::IncompleteFrame {
                samples: output.len(),
                channels,
            });
        }
        if frame_offset >= self.valid_frames {
            return Err(PcmWindowAccessError::FrameUnavailable {
                frame_offset,
                valid_frames: self.valid_frames,
            });
        }
        let requested_frames = output.len() / channels;
        let copied_frames = requested_frames.min(self.valid_frames - frame_offset);
        let source_start = frame_offset * channels;
        let source_end = source_start + copied_frames * channels;
        output[..copied_frames * channels]
            .copy_from_slice(&self.samples()[source_start..source_end]);
        Ok(copied_frames)
    }

    pub fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        if self.released {
            return;
        }
        let meta = &self.window.slots[self.slot_index];
        let ready_stamp = encode_stamp(self.sequence, READY_STATE)
            .expect("claimed read sequence was already validated");
        meta.stamp.store(ready_stamp, Ordering::Release);
        self.released = true;
    }
}

impl Drop for ReadSlot<'_> {
    fn drop(&mut self) {
        self.release_inner();
    }
}

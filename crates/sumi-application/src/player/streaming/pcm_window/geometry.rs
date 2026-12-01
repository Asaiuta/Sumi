use super::protocol::{ensure_sequence, floor_power_of_two};
use super::{
    FrameLocation, PcmSlotMeta, PcmWindowAccessError, PcmWindowError, MAX_SLOT_FRAMES,
    MIN_SLOT_FRAMES, PCM_ALIGNMENT, TARGET_SLOT_PAYLOAD_BYTES,
};
use std::mem::size_of;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmWindowGeometry {
    pub(super) channels: usize,
    pub(super) slot_frames: usize,
    pub(super) slot_samples: usize,
    pub(super) slot_payload_bytes: usize,
    pub(super) slot_count: usize,
    pub(super) slot_count_mask: Option<usize>,
    pub(super) slot_frame_shift: u32,
    pub(super) payload_samples: usize,
    pub(super) payload_bytes: usize,
    pub(super) metadata_bytes: usize,
    pub(super) reservation_bytes: usize,
}

impl PcmWindowGeometry {
    pub fn for_capacity_bytes(
        channels: usize,
        requested_capacity_bytes: usize,
    ) -> Result<Self, PcmWindowError> {
        let slot_frames = Self::slot_frames_for_channels(channels)?;
        let slot_samples = slot_frames
            .checked_mul(channels)
            .ok_or(PcmWindowError::ArithmeticOverflow("samples per slot"))?;
        let slot_payload_bytes = slot_samples
            .checked_mul(size_of::<f64>())
            .ok_or(PcmWindowError::ArithmeticOverflow("bytes per slot"))?;

        let requested_slot_count = requested_capacity_bytes / slot_payload_bytes;
        if requested_slot_count == 0 {
            return Err(PcmWindowError::CapacityTooSmall {
                requested_bytes: requested_capacity_bytes,
                minimum_bytes: slot_payload_bytes,
            });
        }
        Self::with_slot_count(
            channels,
            slot_frames,
            floor_power_of_two(requested_slot_count),
        )
    }

    pub fn for_slot_count(
        channels: usize,
        requested_slot_count: usize,
    ) -> Result<Self, PcmWindowError> {
        if requested_slot_count == 0 {
            return Err(PcmWindowError::InvalidSlotCount {
                requested: requested_slot_count,
            });
        }

        Self::with_slot_count(
            channels,
            Self::slot_frames_for_channels(channels)?,
            requested_slot_count,
        )
    }

    fn slot_frames_for_channels(channels: usize) -> Result<usize, PcmWindowError> {
        if channels == 0 || channels > usize::from(u16::MAX) {
            return Err(PcmWindowError::InvalidChannelCount { channels });
        }
        let bytes_per_frame = channels
            .checked_mul(size_of::<f64>())
            .ok_or(PcmWindowError::ArithmeticOverflow("bytes per frame"))?;
        let raw_slot_frames = TARGET_SLOT_PAYLOAD_BYTES / bytes_per_frame;
        Ok(floor_power_of_two(
            raw_slot_frames.clamp(MIN_SLOT_FRAMES, MAX_SLOT_FRAMES),
        ))
    }

    fn with_slot_count(
        channels: usize,
        slot_frames: usize,
        slot_count: usize,
    ) -> Result<Self, PcmWindowError> {
        let slot_samples = slot_frames
            .checked_mul(channels)
            .ok_or(PcmWindowError::ArithmeticOverflow("samples per slot"))?;
        let slot_payload_bytes = slot_samples
            .checked_mul(size_of::<f64>())
            .ok_or(PcmWindowError::ArithmeticOverflow("bytes per slot"))?;
        let payload_samples = slot_samples
            .checked_mul(slot_count)
            .ok_or(PcmWindowError::ArithmeticOverflow("payload samples"))?;
        let payload_bytes = payload_samples
            .checked_mul(size_of::<f64>())
            .ok_or(PcmWindowError::ArithmeticOverflow("payload bytes"))?;
        let metadata_bytes = slot_count
            .checked_mul(size_of::<PcmSlotMeta>())
            .ok_or(PcmWindowError::ArithmeticOverflow("slot metadata bytes"))?;
        let reservation_bytes = payload_bytes
            .checked_add(metadata_bytes)
            .and_then(|bytes| bytes.checked_add(PCM_ALIGNMENT - 1))
            .ok_or(PcmWindowError::ArithmeticOverflow(
                "window reservation bytes",
            ))?;

        Ok(Self {
            channels,
            slot_frames,
            slot_samples,
            slot_payload_bytes,
            slot_count,
            slot_count_mask: slot_count.is_power_of_two().then_some(slot_count - 1),
            slot_frame_shift: slot_frames.trailing_zeros(),
            payload_samples,
            payload_bytes,
            metadata_bytes,
            reservation_bytes,
        })
    }

    pub fn channels(self) -> usize {
        self.channels
    }

    pub fn slot_frames(self) -> usize {
        self.slot_frames
    }

    pub fn slot_samples(self) -> usize {
        self.slot_samples
    }

    pub fn slot_payload_bytes(self) -> usize {
        self.slot_payload_bytes
    }

    pub fn slot_count(self) -> usize {
        self.slot_count
    }

    pub(crate) fn sequence_for_frame(
        self,
        origin_frame: u64,
        absolute_frame: u64,
    ) -> Result<u64, PcmWindowAccessError> {
        self.frame_location(origin_frame, absolute_frame)
            .map(|location| location.sequence)
    }

    pub fn capacity_frames(self) -> usize {
        self.slot_frames * self.slot_count
    }

    pub fn payload_bytes(self) -> usize {
        self.payload_bytes
    }

    pub fn metadata_bytes(self) -> usize {
        self.metadata_bytes
    }

    pub fn reservation_bytes(self) -> usize {
        self.reservation_bytes
    }

    pub(super) fn slot_index(self, sequence: u64) -> usize {
        match self.slot_count_mask {
            Some(mask) => sequence as usize & mask,
            None => (sequence % self.slot_count as u64) as usize,
        }
    }

    pub(super) fn frame_location(
        self,
        origin_frame: u64,
        absolute_frame: u64,
    ) -> Result<FrameLocation, PcmWindowAccessError> {
        let relative_frame = absolute_frame.checked_sub(origin_frame).ok_or(
            PcmWindowAccessError::BeforeWindowOrigin {
                frame: absolute_frame,
                origin: origin_frame,
            },
        )?;
        let sequence = relative_frame >> self.slot_frame_shift;
        ensure_sequence(sequence)?;
        let frame_offset = (relative_frame as usize) & (self.slot_frames - 1);
        Ok(FrameLocation {
            sequence,
            frame_offset,
        })
    }
}

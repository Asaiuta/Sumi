//! Preallocated absolute-frame PCM storage for streaming playback.
//!
//! The payload is one aligned allocation. A single producer and a single
//! realtime consumer exchange individual slots through packed atomic stamps;
//! sample memory is never accessed unless the caller owns the corresponding
//! `Writing` or `Reading` state.

use std::alloc::{alloc, dealloc, Layout};
use std::cell::UnsafeCell;
use std::fmt;
use std::marker::PhantomData;
use std::mem::{size_of, MaybeUninit};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use super::memory::{process_decoded_memory_ledger, DecodedMemoryOwner, DecodedMemoryReservation};

const PCM_ALIGNMENT: usize = 64;
const TARGET_SLOT_PAYLOAD_BYTES: usize = 64 * 1024;
const MIN_SLOT_FRAMES: usize = 512;
const MAX_SLOT_FRAMES: usize = 4096;
const STAMP_STATE_MASK: u64 = 0b11;
const VACANT_STAMP: u64 = 0;
const WRITING_STATE: u64 = 0b01;
const READY_STATE: u64 = 0b10;
const READING_STATE: u64 = 0b11;
const MAX_SEQUENCE: u64 = (u64::MAX >> 2) - 1;
const RESETTING_BIT: u64 = 1;
const MAX_EPOCH: u64 = u64::MAX >> 1;

pub(crate) mod geometry;
mod protocol;
pub(crate) mod reader;
#[cfg(test)]
mod tests;
pub(crate) mod writer;

use geometry::PcmWindowGeometry;
use protocol::{decode_identity, encode_identity};
use reader::PcmWindowReader;
use writer::PcmWindowWriter;
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PcmWindowError {
    #[error("PCM window channel count must be between 1 and {max}, got {channels}", max = u16::MAX)]
    InvalidChannelCount { channels: usize },
    #[error("PCM window slot count must be non-zero, got {requested}")]
    InvalidSlotCount { requested: usize },
    #[error(
        "PCM window capacity {requested_bytes} bytes is smaller than one slot ({minimum_bytes} bytes)"
    )]
    CapacityTooSmall {
        requested_bytes: usize,
        minimum_bytes: usize,
    },
    #[error("PCM window arithmetic overflow while calculating {0}")]
    ArithmeticOverflow(&'static str),
    #[error("PCM window epoch {epoch} exceeds the supported maximum {MAX_EPOCH}")]
    EpochOverflow { epoch: u64 },
    #[error("failed to allocate {bytes} aligned PCM payload bytes")]
    AllocationFailed { bytes: usize },
    #[error("failed to reserve decoded memory for PCM window: {0}")]
    MemoryReservation(String),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PcmWindowAccessError {
    #[error("PCM window reset is in progress for epoch {epoch}")]
    ResetInProgress { epoch: u64 },
    #[error("PCM window epoch mismatch: expected {expected}, actual {actual}")]
    EpochMismatch { expected: u64, actual: u64 },
    #[error("PCM window epoch must increase: current {current}, requested {requested}")]
    NonMonotonicEpoch { current: u64, requested: u64 },
    #[error("PCM window epoch {epoch} exceeds the supported maximum {MAX_EPOCH}")]
    EpochOverflow { epoch: u64 },
    #[error("PCM window sequence {sequence} exceeds the packed stamp range")]
    SequenceOverflow { sequence: u64 },
    #[error("PCM slot {slot_index} is currently {state:?}")]
    SlotBusy { slot_index: usize, state: SlotState },
    #[error(
        "PCM slot {slot_index} contains sequence {existing_sequence}, which is not reclaimable before {reclaim_before_sequence}"
    )]
    SlotNotReclaimable {
        slot_index: usize,
        existing_sequence: u64,
        reclaim_before_sequence: u64,
    },
    #[error("PCM slot {slot_index} does not contain ready sequence {expected_sequence}")]
    SequenceUnavailable {
        slot_index: usize,
        expected_sequence: u64,
    },
    #[error("absolute frame {frame} is before PCM window origin {origin}")]
    BeforeWindowOrigin { frame: u64, origin: u64 },
    #[error(
        "frame offset {frame_offset} is outside the initialized span of {valid_frames} frames"
    )]
    FrameUnavailable {
        frame_offset: usize,
        valid_frames: usize,
    },
    #[error("interleaved sample count {samples} is not divisible by {channels} channels")]
    IncompleteFrame { samples: usize, channels: usize },
    #[error(
        "PCM slot has {remaining_samples} samples remaining, cannot append {requested_samples}"
    )]
    SlotCapacityExceeded {
        requested_samples: usize,
        remaining_samples: usize,
    },
    #[error("cannot publish an empty PCM slot")]
    EmptyPublication,
    #[error("PCM slot metadata exposed invalid frame count {valid_frames}")]
    InvalidPublishedFrameCount { valid_frames: usize },
    #[error("PCM slot contained an invalid packed stamp {stamp:#x}")]
    InvalidStamp { stamp: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    Vacant,
    Writing,
    Ready,
    Reading,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublishedSlot {
    pub sequence: u64,
    pub valid_frames: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FrameLocation {
    pub(super) sequence: u64,
    pub(super) frame_offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DecodedStamp {
    pub(super) state: SlotState,
    pub(super) sequence: Option<u64>,
}

#[repr(align(64))]
pub(super) struct PcmSlotMeta {
    pub(super) stamp: AtomicU64,
    pub(super) valid_frames: AtomicU32,
}

impl PcmSlotMeta {
    fn new() -> Self {
        Self {
            stamp: AtomicU64::new(VACANT_STAMP),
            valid_frames: AtomicU32::new(0),
        }
    }
}

impl fmt::Debug for PcmSlotMeta {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PcmSlotMeta")
            .field("stamp", &self.stamp.load(Ordering::Relaxed))
            .field("valid_frames", &self.valid_frames.load(Ordering::Relaxed))
            .finish()
    }
}

pub(super) struct AlignedPcmStorage {
    ptr: NonNull<MaybeUninit<f64>>,
    len: usize,
    layout: Layout,
    _interior_mutability: PhantomData<UnsafeCell<MaybeUninit<f64>>>,
}

impl AlignedPcmStorage {
    fn new(len: usize) -> Result<Self, PcmWindowError> {
        let bytes = len
            .checked_mul(size_of::<f64>())
            .ok_or(PcmWindowError::ArithmeticOverflow("aligned payload bytes"))?;
        let layout = Layout::from_size_align(bytes, PCM_ALIGNMENT)
            .map_err(|_| PcmWindowError::ArithmeticOverflow("aligned payload layout"))?;

        // SAFETY: `layout` is non-zero and valid. The returned allocation is
        // owned by this value and deallocated with the same layout in `Drop`.
        let raw = unsafe { alloc(layout) };
        let ptr = NonNull::new(raw.cast::<MaybeUninit<f64>>())
            .ok_or(PcmWindowError::AllocationFailed { bytes })?;
        Ok(Self {
            ptr,
            len,
            layout,
            _interior_mutability: PhantomData,
        })
    }

    pub(super) fn slot_ptr(&self, sample_offset: usize) -> *mut MaybeUninit<f64> {
        debug_assert!(sample_offset <= self.len);
        // SAFETY: callers derive offsets from checked window geometry. Access
        // to the pointed-to slot is still governed by the atomic stamp guard.
        unsafe { self.ptr.as_ptr().add(sample_offset) }
    }

    #[cfg(test)]
    fn address(&self) -> usize {
        self.ptr.as_ptr() as usize
    }
}

// SAFETY: the allocation is owned and never moved. Sending the owner is safe;
// actual sample access requires a writer or reader slot guard.
unsafe impl Send for AlignedPcmStorage {}

// SAFETY: shared references do not expose sample references directly. The only
// accessors are used after the mutually exclusive atomic slot claim protocol.
unsafe impl Sync for AlignedPcmStorage {}

impl Drop for AlignedPcmStorage {
    fn drop(&mut self) {
        // SAFETY: `ptr` was allocated with this exact layout and is still owned
        // by this value. `MaybeUninit<f64>` requires no element destruction.
        unsafe { dealloc(self.ptr.as_ptr().cast::<u8>(), self.layout) };
    }
}

pub struct PcmWindow {
    pub(super) geometry: PcmWindowGeometry,
    pub(super) storage: AlignedPcmStorage,
    pub(super) slots: Box<[PcmSlotMeta]>,
    pub(super) identity: AtomicU64,
    pub(super) origin_frame: AtomicU64,
    _reservation: RwLock<DecodedMemoryReservation>,
}

impl Drop for PcmWindow {
    fn drop(&mut self) {
        log::debug!(
            "PcmWindow drop: origin={} cap_mib={}",
            self.origin_frame.load(Ordering::Acquire),
            self.geometry.reservation_bytes() / (1024 * 1024)
        );
    }
}

impl fmt::Debug for PcmWindow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PcmWindow")
            .field("geometry", &self.geometry)
            .field("epoch", &self.epoch())
            .field("origin_frame", &self.origin_frame())
            .finish_non_exhaustive()
    }
}

pub struct PcmWindowParts {
    pub window: Arc<PcmWindow>,
    pub writer: PcmWindowWriter,
    pub reader: PcmWindowReader,
}

impl PcmWindow {
    pub(crate) fn create(
        geometry: PcmWindowGeometry,
        epoch: u64,
        origin_frame: u64,
        owner: DecodedMemoryOwner,
    ) -> Result<PcmWindowParts, PcmWindowError> {
        if epoch > MAX_EPOCH {
            return Err(PcmWindowError::EpochOverflow { epoch });
        }

        let reservation = process_decoded_memory_ledger()
            .try_reserve(owner, geometry.reservation_bytes())
            .map_err(|error| PcmWindowError::MemoryReservation(error.to_string()))?;

        let storage = AlignedPcmStorage::new(geometry.payload_samples)?;
        let mut slots = Vec::with_capacity(geometry.slot_count);
        slots.resize_with(geometry.slot_count, PcmSlotMeta::new);
        let window = Arc::new(Self {
            geometry,
            storage,
            slots: slots.into_boxed_slice(),
            identity: AtomicU64::new(encode_identity(epoch, false)),
            origin_frame: AtomicU64::new(origin_frame),
            _reservation: RwLock::new(reservation),
        });
        Ok(PcmWindowParts {
            window: Arc::clone(&window),
            writer: PcmWindowWriter {
                window: Arc::clone(&window),
            },
            reader: PcmWindowReader {
                window: Arc::clone(&window),
            },
        })
    }

    /// Move this window's ledger lease to a different owner. Used when a
    /// gapless-preload window (charged under `PendingPlayback`) is promoted to
    /// the active session: bytes then count as `ActiveWindow`, mirroring what
    /// is actually playing. This does not change the process reservation total.
    pub(crate) fn reown(&self, new_owner: DecodedMemoryOwner) {
        self._reservation
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reown(new_owner);
    }

    pub fn geometry(&self) -> PcmWindowGeometry {
        self.geometry
    }

    pub fn epoch(&self) -> u64 {
        decode_identity(self.identity.load(Ordering::Acquire)).0
    }

    pub fn origin_frame(&self) -> u64 {
        self.origin_frame.load(Ordering::Acquire)
    }

    pub(super) fn checked_identity(
        &self,
        expected_epoch: u64,
    ) -> Result<u64, PcmWindowAccessError> {
        let identity = self.identity.load(Ordering::Acquire);
        let (epoch, resetting) = decode_identity(identity);
        if resetting {
            return Err(PcmWindowAccessError::ResetInProgress { epoch });
        }
        if epoch != expected_epoch {
            return Err(PcmWindowAccessError::EpochMismatch {
                expected: expected_epoch,
                actual: epoch,
            });
        }
        Ok(identity)
    }

    pub(super) fn ensure_identity_unchanged(
        &self,
        expected_identity: u64,
        expected_epoch: u64,
    ) -> Result<(), PcmWindowAccessError> {
        let actual_identity = self.identity.load(Ordering::Acquire);
        if actual_identity == expected_identity {
            return Ok(());
        }
        let (actual_epoch, resetting) = decode_identity(actual_identity);
        if resetting {
            Err(PcmWindowAccessError::ResetInProgress {
                epoch: actual_epoch,
            })
        } else {
            Err(PcmWindowAccessError::EpochMismatch {
                expected: expected_epoch,
                actual: actual_epoch,
            })
        }
    }

    pub(super) fn slot_sample_offset(&self, slot_index: usize) -> usize {
        slot_index * self.geometry.slot_samples
    }
}

#[cfg(all(test, feature = "loom-tests"))]
mod loom_tests;

//! Post-output PCM and demand-driven FFT frames for visualization.

use super::state::SharedState;
use crate::analysis::{SpectrumAnalyzer, SpectrumConfig};
use arc_swap::ArcSwap;
use crossbeam::utils::CachePadded;
use std::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, Thread},
    time::Duration,
};

// Two f32 channels fit in the same payload as the previous mono f64 batch.
pub const SPECTRUM_BATCH_CAPACITY: usize = 512;
const WINDOW_SIZE: usize = 2048;
pub const SPECTRUM_BINS: usize = 256;

const HANDOFF_CAPACITY: usize = 16;
const DEMAND_MS: u64 = 1_000;
const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// The output callbacks can overlap during a device switch. The queue accepts
/// either producer without waking the consumer from the realtime thread.
pub(crate) struct SpectrumHandoff {
    queue: SpectrumQueue,
    pub(crate) frame: ArcSwap<SpectrumFrame>,
    deadline: AtomicU64,
    stopped: AtomicBool,
    worker: OnceLock<Thread>,
}

impl SpectrumHandoff {
    pub(crate) fn new() -> Self {
        Self {
            queue: SpectrumQueue::new(),
            frame: ArcSwap::from_pointee(SpectrumFrame {
                sample_rate: 0,
                left: [0.0; SPECTRUM_BINS],
                right: [0.0; SPECTRUM_BINS],
            }),
            deadline: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            worker: OnceLock::new(),
        }
    }

    pub(crate) fn request(&self, now: u64) {
        if self
            .deadline
            .fetch_max(now.saturating_add(DEMAND_MS), Ordering::AcqRel)
            == 0
            && let Some(worker) = self.worker.get()
        {
            worker.unpark();
        }
    }

    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(worker) = self.worker.get() {
            worker.unpark();
        }
    }

    pub(crate) fn wanted(&self) -> bool {
        self.deadline.load(Ordering::Acquire) != 0
    }

    pub(super) fn push(&self, batch: SpectrumBatch) {
        self.queue.push(batch);
    }

    pub(super) fn pop(&self) -> Option<SpectrumBatch> {
        self.queue.pop()
    }

    fn active(&self, now: u64) -> bool {
        let deadline = self.deadline.load(Ordering::Acquire);
        if deadline == 0 {
            return false;
        }
        now < deadline
            || self
                .deadline
                .compare_exchange(deadline, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
    }
}

// A slot's sequence is its ticket when writable, and ticket + 1 when
// readable. Skipping a contended reservation keeps both sides bounded even
// when a thread is suspended after reserving a slot.
struct Slot {
    sequence: AtomicUsize,
    batch: UnsafeCell<MaybeUninit<SpectrumBatch>>,
}

// SAFETY: Only the CAS winner touches the payload. The release/acquire
// sequence handoffs order the write, read, and reuse of each slot.
unsafe impl Sync for Slot {}

pub struct SpectrumQueue {
    slots: Box<[Slot]>,
    // Never reuse a ticket after wrap, even if a producer is suspended.
    write: CachePadded<AtomicUsize>,
    read: CachePadded<AtomicUsize>,
}

impl SpectrumQueue {
    pub fn new() -> Self {
        Self {
            slots: (0..HANDOFF_CAPACITY)
                .map(|sequence| Slot {
                    sequence: AtomicUsize::new(sequence),
                    batch: UnsafeCell::new(MaybeUninit::uninit()),
                })
                .collect(),
            write: CachePadded::new(AtomicUsize::new(0)),
            read: CachePadded::new(AtomicUsize::new(0)),
        }
    }

    pub fn push(&self, batch: SpectrumBatch) {
        let ticket = self.write.load(Ordering::Relaxed);
        let slot = &self.slots[ticket % HANDOFF_CAPACITY];
        let Some(next) = ticket.checked_add(1) else {
            return;
        };
        if slot.sequence.load(Ordering::Acquire) != ticket
            || self
                .write
                .compare_exchange(ticket, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return;
        }
        // SAFETY: The slot is free, and this producer owns its only reservation.
        unsafe { (*slot.batch.get()).write(batch) };
        slot.sequence.store(next, Ordering::Release);
    }

    pub fn pop(&self) -> Option<SpectrumBatch> {
        let ticket = self.read.load(Ordering::Relaxed);
        let slot = &self.slots[ticket % HANDOFF_CAPACITY];
        let next = ticket.checked_add(1)?;
        if slot.sequence.load(Ordering::Acquire) != next
            || self
                .read
                .compare_exchange(ticket, next, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return None;
        }
        // SAFETY: The producer published the initialized value. This consumer
        // owns the reservation and keeps the slot unavailable until the read.
        let batch = unsafe { (*slot.batch.get()).assume_init_read() };
        slot.sequence
            .store(ticket.saturating_add(HANDOFF_CAPACITY), Ordering::Release);
        Some(batch)
    }
}

impl Default for SpectrumQueue {
    fn default() -> Self {
        Self::new()
    }
}

// The payload contains only sample arrays and geometry. A queue can be
// dropped with occupied slots without invoking payload destructors.
const _: () = assert!(!std::mem::needs_drop::<SpectrumBatch>());

/// Both channels and the post-resample rate describe the same output window.
pub struct SpectrumFrame {
    /// Zero until the first complete analysis window is published.
    pub sample_rate: u32,
    pub left: [f32; SPECTRUM_BINS],
    pub right: [f32; SPECTRUM_BINS],
}

#[derive(Clone)]
pub struct SpectrumBatch {
    left: [f32; SPECTRUM_BATCH_CAPACITY],
    right: [f32; SPECTRUM_BATCH_CAPACITY],
    len: usize,
    channels: usize,
    sample_rate: u32,
    sequence: u64,
    pub(super) stream: u64,
}

impl Default for SpectrumBatch {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectrumBatch {
    pub fn new() -> Self {
        Self {
            left: [0.0; SPECTRUM_BATCH_CAPACITY],
            right: [0.0; SPECTRUM_BATCH_CAPACITY],
            len: 0,
            channels: 0,
            sample_rate: 0,
            sequence: 0,
            stream: 0,
        }
    }

    /// Pack one bounded chunk of output PCM. Multichannel output uses the
    /// first pair in output stream order.
    pub fn pack(&mut self, data: &[f32], channels: usize, sample_rate: u32, sequence: u64) {
        self.channels = channels;
        self.sample_rate = sample_rate;
        self.sequence = sequence;
        self.len = 0;
        if channels == 0 {
            return;
        }
        let frames = data.chunks_exact(channels);
        self.len = frames.len().min(SPECTRUM_BATCH_CAPACITY);
        if channels == 1 {
            self.left[..self.len].copy_from_slice(&data[..self.len]);
        } else {
            for (i, frame) in frames.take(self.len).enumerate() {
                self.left[i] = frame[0];
                self.right[i] = frame[1];
            }
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(super) fn continuity_key(&self) -> (u32, usize, u64, u64) {
        (self.sample_rate, self.channels, self.sequence, self.stream)
    }
}

/// One worker owns both analyzers and submits complete, non-overlapping windows
/// to the Core. Legacy analysis preserves the existing bin geometry and levels.
pub struct SpectrumWindows {
    left: SpectrumAnalyzer,
    right: SpectrumAnalyzer,
    rate: u32,
    left_pcm: Vec<f64>,
    right_pcm: Vec<f64>,
    next_batch: Option<(u32, usize, u64, u64)>,
}

impl SpectrumWindows {
    pub fn new(rate: u32) -> Result<Self, crate::processor::ProcessError> {
        let [left, right] = Self::analyzers(rate)?;
        Ok(Self {
            left,
            right,
            rate,
            left_pcm: Vec::with_capacity(WINDOW_SIZE),
            right_pcm: Vec::with_capacity(WINDOW_SIZE),
            next_batch: None,
        })
    }

    fn analyzers(rate: u32) -> Result<[SpectrumAnalyzer; 2], crate::processor::ProcessError> {
        let create = || {
            SpectrumAnalyzer::with_config(SpectrumConfig::legacy(WINDOW_SIZE, SPECTRUM_BINS), rate)
        };
        Ok([create()?, create()?])
    }

    fn clear_window(&mut self) {
        self.left_pcm.clear();
        self.right_pcm.clear();
    }

    pub fn push(&mut self, batch: &SpectrumBatch, shared: &SharedState) {
        if batch.is_empty() {
            return;
        }
        let rate = batch.sample_rate;
        if self.next_batch != Some(batch.continuity_key()) {
            self.clear_window();
        }
        if rate != self.rate {
            match Self::analyzers(rate) {
                Ok([left, right]) => {
                    self.left = left;
                    self.right = right;
                    self.rate = rate;
                }
                Err(error) => {
                    self.next_batch = None;
                    log::warn!("Spectrum analysis failed at {rate} Hz: {error}");
                    return;
                }
            }
        }
        self.next_batch = Some((
            rate,
            batch.channels,
            batch.sequence.wrapping_add(batch.len as u64),
            batch.stream,
        ));

        let stereo = batch.channels > 1;
        let mut offset = 0;
        while offset < batch.len {
            let take = (WINDOW_SIZE - self.left_pcm.len()).min(batch.len - offset);
            let end = offset + take;
            self.left_pcm
                .extend(batch.left[offset..end].iter().copied().map(f64::from));
            if stereo {
                self.right_pcm
                    .extend(batch.right[offset..end].iter().copied().map(f64::from));
            }
            offset = end;
            if self.left_pcm.len() == WINDOW_SIZE {
                if let Some(frame) = self.analyze(stereo) {
                    shared.streaming.spectrum.frame.store(Arc::new(frame));
                }
                self.clear_window();
            }
        }
    }

    fn analyze(&mut self, stereo: bool) -> Option<SpectrumFrame> {
        self.left.push(&self.left_pcm);
        let left = self
            .left
            .spectrum()?
            .try_into()
            .expect("fixed spectrum bin count");
        let right = if stereo {
            self.right.push(&self.right_pcm);
            self.right
                .spectrum()?
                .try_into()
                .expect("fixed spectrum bin count")
        } else {
            left
        };
        Some(SpectrumFrame {
            sample_rate: self.rate,
            left,
            right,
        })
    }
}

pub(super) fn spectrum_thread_main(shared: Arc<SharedState>, mut windows: SpectrumWindows) {
    let handoff = &shared.streaming.spectrum;
    let _ = handoff.worker.set(thread::current());
    while !handoff.stopped.load(Ordering::Acquire) {
        if !handoff.active(super::state::playback_phase_time_ms()) {
            while !handoff.wanted() && handoff.pop().is_some() {}
            windows.clear_window();
            windows.next_batch = None;
            if !handoff.wanted() && !handoff.stopped.load(Ordering::Acquire) {
                thread::park();
            }
        } else if let Some(batch) = handoff.pop() {
            windows.push(&batch, &shared);
        } else {
            thread::park_timeout(POLL_INTERVAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_drops_if_the_consumer_holds_the_next_slot() {
        let queue = SpectrumQueue::new();
        for _ in 0..HANDOFF_CAPACITY {
            queue.push(SpectrumBatch::new());
        }
        // Simulate preemption between reserving the first read and freeing it.
        queue.read.store(1, Ordering::Relaxed);
        queue.push(SpectrumBatch::new());
        assert_eq!(queue.write.load(Ordering::Relaxed), HANDOFF_CAPACITY);
        queue.slots[0]
            .sequence
            .store(HANDOFF_CAPACITY, Ordering::Release);
        queue.push(SpectrumBatch::new());
        assert_eq!(queue.write.load(Ordering::Relaxed), HANDOFF_CAPACITY + 1);
    }

    #[test]
    fn spectrum_batch_packs_only_the_first_pair_and_stops_at_fixed_capacity() {
        let mut batch = SpectrumBatch::new();
        let data = [0.25, -0.5, 0.75, 1.0].repeat(SPECTRUM_BATCH_CAPACITY + 1);
        batch.pack(&data, 4, 48_000, 0);
        assert_eq!(batch.len(), SPECTRUM_BATCH_CAPACITY);
        assert_eq!(batch.left, [0.25; SPECTRUM_BATCH_CAPACITY]);
        assert_eq!(batch.right, [-0.5; SPECTRUM_BATCH_CAPACITY]);
        batch.pack(&[], 4, 48_000, 0);
        assert!(batch.is_empty());
    }

    #[test]
    fn spectrum_snapshot_starts_silent_on_both_channels() {
        let shared = SharedState::new();
        let spectrum = shared.streaming.spectrum.frame.load_full();
        assert_eq!(spectrum.sample_rate, 0);
        assert_eq!(spectrum.left, [0.0; SPECTRUM_BINS]);
        assert_eq!(spectrum.right, [0.0; SPECTRUM_BINS]);
    }

    fn tone(index: usize, rate: u32) -> f32 {
        (std::f64::consts::TAU * 997.0 * index as f64 / f64::from(rate)).sin() as f32 * 0.2
    }

    #[test]
    #[allow(deprecated)]
    fn spectrum_worker_publishes_aligned_independent_windows_and_mirrors_mono() {
        let shared = Arc::new(SharedState::new());
        let mut reference = SpectrumAnalyzer::new(WINDOW_SIZE, SPECTRUM_BINS).unwrap();
        shared.request_spectrum();
        let worker = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                spectrum_thread_main(shared, SpectrumWindows::new(48_000).unwrap());
            })
        };
        let mut sequence = 0;
        for (rate, gains) in [
            (48_000, &[1.0, 0.0][..]),
            (96_000, &[0.0, 1.0][..]),
            (96_000, &[1.0, -1.0][..]),
            (96_000, &[1.0][..]),
        ] {
            let last = shared.streaming.spectrum.frame.load_full();
            let data: Vec<_> = (0..WINDOW_SIZE)
                .flat_map(|i| gains.iter().map(move |gain| tone(i, rate) * gain))
                .collect();
            let expected: Vec<_> = (0..WINDOW_SIZE).map(|i| f64::from(tone(i, rate))).collect();
            let expected = reference.analyze(&expected, rate).unwrap();
            for chunk in data.chunks(SPECTRUM_BATCH_CAPACITY * gains.len()) {
                let mut batch = SpectrumBatch::new();
                batch.pack(chunk, gains.len(), rate, sequence);
                sequence += batch.len() as u64;
                shared.streaming.spectrum.push(batch);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            let frame = loop {
                let frame = shared.streaming.spectrum.frame.load_full();
                if !Arc::ptr_eq(&last, &frame) {
                    break frame;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "FFT worker did not publish"
                );
                std::thread::yield_now();
            };
            assert_eq!(frame.sample_rate, rate);
            assert_eq!(
                frame.left.as_slice(),
                if gains[0] == 0.0 {
                    &[0.0; SPECTRUM_BINS]
                } else {
                    expected
                }
            );
            assert_eq!(
                frame.right.as_slice(),
                if gains.get(1) == Some(&0.0) {
                    &[0.0; SPECTRUM_BINS]
                } else {
                    expected
                }
            );
        }
        shared.streaming.spectrum.stop();
        worker.join().unwrap();
    }

    #[test]
    fn discontinuity_discards_partial_windows_for_both_channels() {
        for switch_stream in [false, true] {
            check_discontinuity(switch_stream);
        }
    }

    fn check_discontinuity(switch_stream: bool) {
        let shared = SharedState::new();
        let mut windows = SpectrumWindows::new(48_000).unwrap();
        let mut batch = SpectrumBatch::new();
        let tone = [0.2, -0.3].repeat(SPECTRUM_BATCH_CAPACITY);
        batch.pack(&tone, 2, 48_000, 0);
        windows.push(&batch, &shared);
        let silent = [0.0; SPECTRUM_BATCH_CAPACITY * 2];
        let frames = WINDOW_SIZE / SPECTRUM_BATCH_CAPACITY;
        let start = if switch_stream {
            batch.stream += 1;
            1
        } else {
            2
        };
        for i in 0..frames {
            batch.pack(
                &silent,
                2,
                48_000,
                ((i + start) * SPECTRUM_BATCH_CAPACITY) as u64,
            );
            windows.push(&batch, &shared);
            let frame = shared.streaming.spectrum.frame.load_full();
            assert_eq!(frame.sample_rate, if i + 1 == frames { 48_000 } else { 0 });
            assert_eq!(frame.left, [0.0; SPECTRUM_BINS]);
            assert_eq!(frame.right, [0.0; SPECTRUM_BINS]);
        }
    }
}

//! Bounded post-output spectrum publication, including continuity accounting.
use crate::player::spectrum::{SPECTRUM_BATCH_CAPACITY, SpectrumBatch};
use crate::player::state::SharedState;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_STREAM: AtomicU64 = AtomicU64::new(1);
pub(super) struct SpectrumPublisher {
    batch: SpectrumBatch,
    sequence: u64,
}
impl SpectrumPublisher {
    pub(super) fn new() -> Self {
        Self {
            batch: {
                let mut batch = SpectrumBatch::new();
                batch.stream = NEXT_STREAM.fetch_add(1, Ordering::Relaxed);
                batch
            },
            sequence: 0,
        }
    }
    pub(super) fn publish(
        &mut self,
        data: &[f32],
        channels: usize,
        samples_written: usize,
        shared: &SharedState,
        sample_rate: u32,
    ) {
        let sequence = self.sequence;
        self.sequence = sequence.wrapping_add((samples_written / channels.max(1)) as u64);
        let handoff = &shared.streaming.spectrum;
        if !handoff.wanted() || channels == 0 {
            return;
        }
        for (index, chunk) in data[..samples_written]
            .chunks(SPECTRUM_BATCH_CAPACITY * channels)
            .enumerate()
        {
            let first_frame = sequence.wrapping_add((index * SPECTRUM_BATCH_CAPACITY) as u64);
            self.batch.pack(chunk, channels, sample_rate, first_frame);
            handoff.push(self.batch.clone());
        }
    }
}

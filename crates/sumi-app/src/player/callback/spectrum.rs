//! Bounded post-output spectrum publication, including continuity accounting.
use crate::player::spectrum::{SpectrumBatch, SPECTRUM_BATCH_CAPACITY};
use crate::player::state::SharedState;
use crossbeam::channel::Sender;
use std::sync::atomic::Ordering;
pub(super) struct SpectrumPublisher {
    batch: SpectrumBatch,
    sequence: u64,
}
impl SpectrumPublisher {
    pub(super) fn new() -> Self {
        Self {
            batch: SpectrumBatch::new(),
            sequence: 0,
        }
    }
    pub(super) fn publish(
        &mut self,
        data: &[f32],
        spectrum_tx: &Sender<SpectrumBatch>,
        channels: usize,
        samples_written: usize,
        shared: &SharedState,
        sample_rate: u32,
    ) {
        let sequence = self.sequence;
        self.sequence = sequence.wrapping_add((samples_written / channels.max(1)) as u64);
        if !shared.streaming.spectrum_wanted.load(Ordering::Acquire) || channels == 0 {
            return;
        }
        for (index, chunk) in data[..samples_written]
            .chunks(SPECTRUM_BATCH_CAPACITY * channels)
            .enumerate()
        {
            self.batch.clear();
            self.batch.sample_rate = sample_rate;
            self.batch.sequence = sequence + (index * SPECTRUM_BATCH_CAPACITY) as u64;
            for frame in chunk.chunks_exact(channels) {
                self.batch.push(
                    frame.iter().map(|sample| f64::from(*sample)).sum::<f64>() / channels as f64,
                );
            }
            match spectrum_tx.try_send(self.batch.clone()) {
                Ok(()) | Err(crossbeam::channel::TrySendError::Full(_)) => {}
                Err(crossbeam::channel::TrySendError::Disconnected(_)) => {
                    shared
                        .streaming
                        .spectrum_wanted
                        .store(false, Ordering::Release);
                }
            }
        }
    }
}

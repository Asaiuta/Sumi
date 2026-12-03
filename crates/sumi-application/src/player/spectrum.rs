//! Spectrum analysis thread
//!
//! Receives audio samples via channel and performs FFT analysis
//! for visualization purposes.

use crossbeam::channel::Receiver;
use std::sync::atomic::Ordering;

use super::state::SharedState;
use crate::analysis::{SpectrumAnalyzer, SpectrumConfig};
use std::sync::Arc;

// Mono samples carried per callback batch. The audio callback copies an entire
// `SpectrumBatch` by value into the channel each invocation, so this is sized to the
// most one stereo callback produces (output is downmixed to mono) rather than to the
// full output buffer — keeping that per-callback copy small. The spectrum thread
// accumulates batches into its 2048-sample FFT window regardless of batch size.
pub const SPECTRUM_BATCH_CAPACITY: usize = 512;
const WINDOW_SIZE: usize = 2048;
pub(super) const SPECTRUM_BINS: usize = 256;

/// One analyzed window; bins and their post-resample sample rate publish together.
pub struct SpectrumFrame {
    /// Zero until the first complete analysis window is published.
    pub sample_rate: u32,
    pub data: Vec<f32>,
}

/// Complete, non-overlapping windows preserve the original display contract.
/// Rebuild bin geometry on rate changes; streaming defaults would add smoothing
/// and overlap that the previous block analyzer did not use.
pub(super) struct WindowSpectrum {
    analyzer: SpectrumAnalyzer,
    sample_rate: u32,
}

impl WindowSpectrum {
    pub fn new(sample_rate: u32) -> Result<Self, crate::processor::ProcessError> {
        Ok(Self {
            analyzer: SpectrumAnalyzer::with_config(
                SpectrumConfig::legacy(WINDOW_SIZE, SPECTRUM_BINS),
                sample_rate,
            )?,
            sample_rate,
        })
    }

    fn analyze(
        &mut self,
        samples: &[f64],
        sample_rate: u32,
    ) -> Result<Option<&[f32]>, crate::processor::ProcessError> {
        debug_assert_eq!(samples.len(), WINDOW_SIZE);
        if self.sample_rate != sample_rate {
            *self = Self::new(sample_rate)?;
        }
        self.analyzer.push(samples);
        Ok(self.analyzer.spectrum())
    }
}

#[derive(Clone)]
pub struct SpectrumBatch {
    samples: [f64; SPECTRUM_BATCH_CAPACITY],
    len: usize,
    pub(super) sample_rate: u32,
    pub(super) sequence: u64,
}

impl Default for SpectrumBatch {
    fn default() -> Self {
        Self::new()
    }
}

impl SpectrumBatch {
    pub fn new() -> Self {
        Self {
            samples: [0.0; SPECTRUM_BATCH_CAPACITY],
            len: 0,
            sample_rate: 0,
            sequence: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn push(&mut self, sample: f64) -> bool {
        if self.len >= SPECTRUM_BATCH_CAPACITY {
            return false;
        }

        self.samples[self.len] = sample;
        self.len += 1;
        true
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[f64] {
        &self.samples[..self.len]
    }
}

/// Spectrum analysis thread entry point
///
/// Receives mono samples from the audio callback, buffers them,
/// and performs FFT analysis at regular intervals. Results are
/// stored in SharedState for application telemetry readers.
pub(super) fn spectrum_thread_main(
    rx: Receiver<SpectrumBatch>,
    shared: Arc<SharedState>,
    mut analyzer: WindowSpectrum,
) {
    let window_size = WINDOW_SIZE;
    let mut buffer = Vec::with_capacity(window_size);

    let mut next_sequence = None;
    let mut sample_rate = 0;
    while let Ok(batch) = rx.recv() {
        let requested = shared
            .streaming
            .spectrum_requested_at
            .load(Ordering::Acquire);
        if super::state::playback_phase_time_ms().saturating_sub(requested) > 1_000 {
            shared
                .streaming
                .spectrum_wanted
                .store(false, Ordering::Release);
            buffer.clear();
            next_sequence = None;
            continue;
        }
        if sample_rate != batch.sample_rate || next_sequence != Some(batch.sequence) {
            buffer.clear();
        }
        sample_rate = batch.sample_rate;
        next_sequence = Some(batch.sequence + batch.len as u64);
        let mut batch_samples = batch.as_slice();
        while !batch_samples.is_empty() {
            let needed = window_size - buffer.len();
            let take = needed.min(batch_samples.len());
            buffer.extend_from_slice(&batch_samples[..take]);
            batch_samples = &batch_samples[take..];

            if buffer.len() < window_size {
                continue;
            }

            let sr = sample_rate.max(1);
            match analyzer.analyze(&buffer, sr) {
                Ok(Some(spectrum_data)) => {
                    shared
                        .streaming
                        .spectrum_data
                        .store(Arc::new(SpectrumFrame {
                            sample_rate: sr,
                            data: spectrum_data.to_vec(),
                        }));
                }
                Ok(None) => {}
                Err(error) => {
                    log::warn!("Spectrum analysis failed at {sr} Hz: {error}");
                }
            }
            buffer.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_batch_stops_at_fixed_capacity() {
        let mut batch = SpectrumBatch::new();
        for i in 0..SPECTRUM_BATCH_CAPACITY {
            assert!(batch.push(i as f64));
        }

        assert!(!batch.push(99.0));
        assert_eq!(batch.as_slice().len(), SPECTRUM_BATCH_CAPACITY);

        batch.clear();
        assert!(batch.is_empty());
    }

    #[test]
    fn spectrum_snapshot_starts_with_256_silent_bins() {
        let shared = SharedState::new();
        let spectrum = shared.streaming.spectrum_data.load_full();
        assert_eq!(spectrum.sample_rate, 0);
        assert_eq!(spectrum.data.as_slice(), &[0.0; 256]);
    }

    #[test]
    fn spectrum_worker_publishes_256_bins_and_callback_rate_together() {
        let shared = Arc::new(SharedState::new());
        for sample_rate in [48_000, 96_000] {
            shared.request_spectrum();
            let previous = shared.streaming.spectrum_data.load_full();
            let (tx, rx) = crossbeam::channel::bounded(16);
            for offset in (0..WINDOW_SIZE).step_by(SPECTRUM_BATCH_CAPACITY) {
                let mut batch = SpectrumBatch::new();
                batch.sample_rate = sample_rate;
                batch.sequence = offset as u64;
                for i in offset..offset + SPECTRUM_BATCH_CAPACITY {
                    assert!(batch.push(
                        (std::f64::consts::TAU * 997.0 * i as f64 / sample_rate as f64).sin() * 0.2
                    ));
                }
                tx.send(batch).unwrap();
            }
            drop(tx);
            spectrum_thread_main(rx, shared.clone(), WindowSpectrum::new(48_000).unwrap());
            let spectrum = shared.streaming.spectrum_data.load_full();
            assert!(!Arc::ptr_eq(&previous, &spectrum));
            assert_eq!(spectrum.sample_rate, sample_rate);
            assert_ne!(
                u64::from(spectrum.sample_rate),
                shared.sample_rate.load(Ordering::Relaxed)
            );
            assert_eq!(spectrum.data.len(), 256);
            assert!(spectrum
                .data
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value)));
            assert!(spectrum.data.iter().any(|value| *value > 0.0));
        }
    }

    #[test]
    #[allow(deprecated)]
    fn window_spectrum_matches_legacy_across_signal_and_sample_rate_changes() {
        let mut reference = SpectrumAnalyzer::new(WINDOW_SIZE, SPECTRUM_BINS).unwrap();
        let mut current = WindowSpectrum::new(48_000).unwrap();
        for sample_rate in [44_100, 48_000, 96_000, 44_100] {
            for frequency in [440.0, 997.0, 0.0] {
                let samples: Vec<_> = (0..WINDOW_SIZE)
                    .map(|i| {
                        (std::f64::consts::TAU * frequency * i as f64 / sample_rate as f64).sin()
                            * 0.2
                    })
                    .collect();
                let expected = reference.analyze(&samples, sample_rate).unwrap();
                let actual = current.analyze(&samples, sample_rate).unwrap().unwrap();
                assert_eq!(actual.len(), 256);
                assert_eq!(actual, expected, "{sample_rate} Hz, {frequency} Hz tone");
            }
        }
    }
}

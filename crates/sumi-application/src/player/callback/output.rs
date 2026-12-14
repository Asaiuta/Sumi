//! Output-domain buffering, resampling and final noise shaping.
mod clock;
use crate::audio_block::AudioBlockMut;
use crate::player::{resample_stream, state::SharedState};
use crate::processor::{
    AtomicNoiseShaperParams, NoiseShaperProcessor, ProcessBuffers, ProcessProgress,
    StreamingProcessor, StreamingResampler, process_checked,
};
use std::{ops::Range, sync::Arc};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutputPath {
    Direct,
    ShaperOnly,
    ResamplerOnly,
    Full,
}

impl OutputPath {
    pub(super) fn new(has_resampler: bool, has_shaper: bool) -> Self {
        match (has_resampler, has_shaper) {
            (false, false) => Self::Direct,
            (false, true) => Self::ShaperOnly,
            (true, false) => Self::ResamplerOnly,
            (true, true) => Self::Full,
        }
    }

    pub(super) fn uses_resampler(self) -> bool {
        matches!(self, Self::ResamplerOnly | Self::Full)
    }

    pub(super) fn uses_shaper(self) -> bool {
        matches!(self, Self::ShaperOnly | Self::Full)
    }

    pub(super) fn uses_final_buffer(self) -> bool {
        matches!(self, Self::ShaperOnly | Self::Full)
    }
}
/// Output-domain noise shaper plus the lock-free parameter handle used to read
/// its enabled state.
///
/// `audio-engine-core` 1.0 removed `NoiseShaperProcessor::refresh_is_enabled()`:
/// the adapter now syncs its snapshot inside `process`. The callback still has
/// to pick an output path before processing, so it reads the same lock-free
/// parameter source the adapter will observe. Reading an atomic snapshot is
/// allocation-free and lock-free, so it is safe on the audio thread.
pub struct FinalNoiseShaper {
    processor: NoiseShaperProcessor,
    params: Arc<AtomicNoiseShaperParams>,
}

impl FinalNoiseShaper {
    /// Build the output-domain shaper for `channels` at `sample_rate_hz`.
    pub fn new(
        channels: usize,
        sample_rate_hz: u32,
        params: Arc<AtomicNoiseShaperParams>,
    ) -> Result<Self, String> {
        let processor = NoiseShaperProcessor::new(channels, sample_rate_hz, Arc::clone(&params))
            .map_err(|error| format!("Failed to create output noise shaper: {error}"))?;
        Ok(Self { processor, params })
    }

    pub fn reset(&mut self) -> Result<(), crate::processor::ProcessError> {
        self.processor.reset()
    }

    /// Read the control-plane enabled state the adapter will observe.
    pub fn is_enabled(&self) -> bool {
        self.params.is_enabled()
    }

    /// Apply output-domain shaping in place over one complete interleaved block.
    pub fn process_in_place(
        &mut self,
        samples: &mut [f64],
        channels: usize,
    ) -> Result<ProcessProgress, crate::processor::ProcessError> {
        let block = AudioBlockMut::new(samples, channels)?;
        process_checked(&mut self.processor, ProcessBuffers::in_place(block))
    }
}
pub(super) struct OutputState {
    // Initialized on the output owner. Only the range written by Core is audible.
    resample_buffer: Vec<f64>,
    resample_leftover: Range<usize>,
    clock: clock::ResampleClock,
    final_output: Vec<f64>,
}
impl OutputState {
    pub(super) fn new(channels: usize, has_resampler: bool, needs_final_buffer: bool) -> Self {
        let capacity = super::AUDIO_RESAMPLE_BUFFER_FRAMES * channels;
        Self {
            resample_buffer: if has_resampler {
                vec![0.0; capacity]
            } else {
                Vec::new()
            },
            resample_leftover: 0..0,
            clock: clock::ResampleClock::new(),
            final_output: if needs_final_buffer {
                Vec::with_capacity(capacity)
            } else {
                Vec::new()
            },
        }
    }
    pub(super) fn reserve_resample_leftover(&mut self, samples: usize) {
        if self.has_resample_buffer() && samples > self.resample_buffer.len() {
            self.resample_buffer.resize(samples, 0.0);
        }
    }
    pub(super) fn has_resample_buffer(&self) -> bool {
        !self.resample_buffer.is_empty()
    }
    #[cfg(test)]
    pub(super) fn has_final_buffer(&self) -> bool {
        self.final_output.capacity() > 0
    }
    pub(super) fn clear_leftover(&mut self) {
        self.resample_leftover = 0..0;
    }
    pub(super) fn has_leftover(&self) -> bool {
        !self.resample_leftover.is_empty()
    }
    pub(super) fn reset(&mut self) {
        self.clear_leftover();
        self.clock.reset();
    }
    pub(super) fn prepare(&mut self, len: usize, path: OutputPath) {
        if path.uses_final_buffer() && self.final_output.len() < len {
            self.final_output.resize(len, 0.);
        }
    }
    pub(super) fn write(
        &mut self,
        data: &mut [f32],
        path: OutputPath,
        offset: usize,
        samples: &[f64],
    ) -> usize {
        let count = samples.len().min(data.len() - offset);
        if path.uses_final_buffer() {
            self.final_output[offset..offset + count].copy_from_slice(&samples[..count]);
        } else {
            for (dst, src) in data[offset..offset + count].iter_mut().zip(samples) {
                *dst = *src as f32;
            }
        }
        count
    }
    pub(super) fn emit_leftover(
        &mut self,
        data: &mut [f32],
        path: OutputPath,
        offset: usize,
        shared: &SharedState,
        channels: usize,
    ) -> usize {
        let start = self.resample_leftover.start;
        let count = self.resample_leftover.len().min(data.len() - offset);
        let samples = &self.resample_buffer[start..start + count];
        if path.uses_final_buffer() {
            self.final_output[offset..offset + count].copy_from_slice(samples);
        } else {
            for (dst, src) in data[offset..offset + count].iter_mut().zip(samples) {
                *dst = *src as f32;
            }
        }
        self.resample_leftover.start += count;
        self.clock.consume(shared, count / channels);
        count
    }
    pub(super) fn silence(&mut self, data: &mut [f32], path: OutputPath, from: usize) {
        if path.uses_final_buffer() {
            self.final_output[from..data.len()].fill(0.);
        } else {
            data[from..].fill(0.);
        }
    }
    pub(super) fn finish(
        &mut self,
        data: &mut [f32],
        channels: usize,
        output_path: OutputPath,
        final_noise_shaper: Option<&mut FinalNoiseShaper>,
        shared: &SharedState,
        transport: Option<(&mut crate::player::fade::FadeEnvelope, u32)>,
    ) {
        let output_len = data.len();
        if output_path.uses_final_buffer() && output_len > 0 {
            let silence = transport.map_or(0..0, |(fade, rate)| {
                fade.apply_output(
                    &shared.fade,
                    &mut self.final_output[..output_len],
                    channels,
                    rate,
                )
            });
            if output_path.uses_shaper() {
                // `uses_shaper()` implies the shaper was present when `OutputPath` was
                // computed, but the audio thread must never panic (error-handling.md):
                // if it is somehow absent, skip shaping and emit the unshaped buffer.
                if let Some(noise_shaper) = final_noise_shaper
                    && noise_shaper
                        .process_in_place(&mut self.final_output[..output_len], channels)
                        .is_err()
                {
                    shared.mark_dsp_stage_error();
                }
            }
            self.final_output[silence].fill(0.0);
            for (dst, src) in data.iter_mut().zip(self.final_output[..output_len].iter()) {
                *dst = *src as f32;
            }
        } else if let Some((fade, rate)) = transport {
            fade.apply_output(&shared.fade, data, channels, rate);
        }
    }
}

pub(super) struct SourceSpan {
    pub(super) start: f64,
    pub(super) end: f64,
    pub(super) controls: crate::player::PlaybackSpeed,
    pub(super) rate: f64,
    pub(super) seek: u64,
}
pub(super) struct DrainProgress {
    pub(super) samples: usize,
    pub(super) finished: bool,
}
impl OutputState {
    pub(super) fn resample(
        &mut self,
        rs: &mut StreamingResampler,
        input: &[f64],
        channels: usize,
        span: SourceSpan,
    ) -> bool {
        if self.resample_buffer.is_empty() {
            return false;
        }
        if !self.clock.push(rs, input.len() / channels, span) {
            return false;
        }
        match resample_stream::resample_into(rs, input, &mut self.resample_buffer, channels) {
            Ok(produced) => {
                self.resample_leftover = 0..produced;
                true
            }
            Err(_) => {
                self.clear_leftover();
                false
            }
        }
    }

    pub(super) fn drain(
        &mut self,
        rs: &mut StreamingResampler,
        data: &mut [f32],
        path: OutputPath,
        offset: usize,
        shared: &SharedState,
        channels: usize,
    ) -> DrainProgress {
        if self.resample_buffer.is_empty() {
            shared.mark_dsp_stage_error();
            return DrainProgress {
                samples: 0,
                finished: true,
            };
        }
        if self.clock.finished {
            return DrainProgress {
                samples: 0,
                finished: true,
            };
        }
        match resample_stream::drain_into(rs, &mut self.resample_buffer, channels) {
            Ok((produced, finished)) => {
                self.resample_leftover = 0..produced;
                self.clock.finished = finished;
                let samples = self.emit_leftover(data, path, offset, shared, channels);
                DrainProgress {
                    samples,
                    finished: samples == produced && finished,
                }
            }
            Err(_) => {
                shared.mark_dsp_stage_error();
                self.clock.finished = true;
                DrainProgress {
                    samples: 0,
                    finished: true,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

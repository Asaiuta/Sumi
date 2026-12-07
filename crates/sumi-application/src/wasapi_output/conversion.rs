//! Stateful output conversion. Owns resampling history, quantization and scratch;
//! it never opens or queries an audio device.
use super::{DspCallback, DspCallbackEvent, encoding::SampleEncoding};
use crate::config::{PhaseResponse, ResampleQuality};
use crate::processor::{AtomicNoiseShaperParams, StreamingProcessor, StreamingResampler};
use std::sync::Arc;

pub(super) struct OutputFormat {
    pub sample_rate: u32,
    pub channels: usize,
    pub bytes_per_frame: usize,
    pub encoding: SampleEncoding,
}

pub(super) enum OutputBlock<'a> {
    Finished,
    Audio(&'a [u8]),
}

pub(super) struct OutputConverter {
    format: OutputFormat,
    max_frames: usize,
    resampler: Option<StreamingResampler>,
    final_noise_shaper: crate::player::callback::FinalNoiseShaper,
    buffers: Buffers,
}

impl OutputConverter {
    pub fn new(
        source_rate: usize,
        format: OutputFormat,
        max_frames: usize,
        resample_quality: ResampleQuality,
        phase_response: PhaseResponse,
        noise_shaper_params: Arc<AtomicNoiseShaperParams>,
    ) -> Result<Self, String> {
        let resampler = if format.sample_rate as usize != source_rate {
            log::info!(
                "WASAPI: Intrinsic streaming resampling {} -> {} Hz",
                source_rate,
                format.sample_rate
            );
            Some(
                StreamingResampler::with_quality(
                    format.channels,
                    source_rate as u32,
                    format.sample_rate,
                    phase_response,
                    resample_quality,
                )
                .map_err(|error| format!("WASAPI resampler creation failed: {error}"))?,
            )
        } else {
            None
        };
        if format.encoding.is_integer() {
            noise_shaper_params.set_bits(u32::from(format.encoding.bits()));
        }
        let final_noise_shaper = crate::player::callback::FinalNoiseShaper::new(
            format.channels,
            format.sample_rate,
            noise_shaper_params,
        )?;
        let max_resampled_samples = match resampler.as_ref() {
            Some(resampler) => crate::player::resample_stream::max_output_samples_for_input(
                resampler,
                8192,
                format.channels,
            )
            .map_err(|error| format!("Resampler capacity: {error}"))?,
            None => 0,
        };
        let buffers = Buffers::allocate(
            max_frames,
            max_resampled_samples,
            format.channels,
            format.bytes_per_frame as u32,
        );
        Ok(Self {
            format,
            max_frames,
            resampler,
            final_noise_shaper,
            buffers,
        })
    }

    pub fn channels(&self) -> usize {
        self.format.channels
    }

    pub fn reset(&mut self) -> Result<(), String> {
        self.buffers.resample_leftover.clear();
        self.buffers.resample_leftover_pos = 0;
        if let Some(resampler) = self.resampler.as_mut() {
            resampler
                .reset()
                .map_err(|error| format!("WASAPI seek resampler reset: {error}"))?;
        }
        self.final_noise_shaper
            .reset()
            .map_err(|error| format!("WASAPI seek noise shaper reset: {error}"))
    }

    pub fn silence(&mut self) -> &[u8] {
        let length = self.max_frames * self.format.bytes_per_frame;
        self.buffers.byte_buffer[..length].fill(0);
        &self.buffers.byte_buffer[..length]
    }

    pub fn render(&mut self, frames: usize, callback: &mut DspCallback) -> OutputBlock<'_> {
        let samples = frames * self.format.channels;
        if self.buffers.output_f32_buffer.len() < samples {
            self.buffers.output_f32_buffer.resize(samples, 0.0);
        }
        let ended = self.buffers.fill_output(
            self.resampler.as_mut(),
            self.format.channels,
            samples,
            callback,
        );
        let mut silence = 0..0;
        callback(DspCallbackEvent::Finalize(
            &mut self.buffers.output_f32_buffer[..samples],
            self.format.channels,
            self.format.sample_rate,
            &mut silence,
        ));
        if ended
            && self.buffers.output_f32_buffer[..samples]
                .iter()
                .all(|&sample| sample == 0.0)
        {
            return OutputBlock::Finished;
        }
        if self.format.encoding.is_integer() {
            apply_final_noise_shaper_to_f32(
                &mut self.final_noise_shaper,
                &mut self.buffers.output_f32_buffer[..samples],
                self.format.channels,
                &mut self.buffers.resample_scratch,
            );
        }
        self.buffers.output_f32_buffer[silence].fill(0.0);
        let bytes = frames * self.format.bytes_per_frame;
        if self.buffers.byte_buffer.len() < bytes {
            self.buffers.byte_buffer.resize(bytes, 0);
        }
        self.buffers.byte_buffer[..bytes].fill(0);
        self.format.encoding.encode(
            &self.buffers.output_f32_buffer[..samples],
            &mut self.buffers.byte_buffer[..bytes],
        );
        OutputBlock::Audio(&self.buffers.byte_buffer[..bytes])
    }
}

struct Buffers {
    resample_leftover: Vec<f32>,
    resample_leftover_pos: usize,
    resample_output_f64: Vec<f64>,
    resample_scratch_f64: Vec<f64>,
    resample_scratch: Vec<f64>,
    output_f32_buffer: Vec<f32>,
    byte_buffer: Vec<u8>,
    temp_f32_buffer: Vec<f32>,
}

impl Buffers {
    fn allocate(
        max_buffer_frames: usize,
        max_resampled_samples: usize,
        channels: usize,
        blockalign: u32,
    ) -> Self {
        Self {
            resample_leftover: Vec::with_capacity(max_resampled_samples),
            resample_leftover_pos: 0,
            resample_output_f64: Vec::with_capacity(8192 * channels),
            resample_scratch_f64: Vec::with_capacity(max_resampled_samples),
            resample_scratch: Vec::with_capacity(max_buffer_frames * channels),
            output_f32_buffer: vec![0.0; max_buffer_frames * channels],
            byte_buffer: vec![0; max_buffer_frames * blockalign as usize],
            temp_f32_buffer: vec![0.0; 8192 * channels],
        }
    }

    fn fill_output(
        &mut self,
        resampler: Option<&mut crate::processor::StreamingResampler>,
        channels: usize,
        samples_to_write: usize,
        dsp_callback: &mut DspCallback,
    ) -> bool {
        self.output_f32_buffer[..samples_to_write].fill(0.0);
        match resampler {
            Some(resampler) => {
                self.fill_resampled_output(resampler, channels, samples_to_write, dsp_callback)
            }
            None => dsp_callback(DspCallbackEvent::Render(
                &mut self.output_f32_buffer[..samples_to_write],
                channels,
            )),
        }
    }

    fn fill_resampled_output(
        &mut self,
        resampler: &mut crate::processor::StreamingResampler,
        channels: usize,
        samples_to_write: usize,
        dsp_callback: &mut DspCallback,
    ) -> bool {
        let mut samples_written = 0;
        let mut is_eof = false;
        while samples_written < samples_to_write {
            if self.resample_leftover_pos < self.resample_leftover.len() {
                let take = (samples_to_write - samples_written)
                    .min(self.resample_leftover.len() - self.resample_leftover_pos);
                let start = self.resample_leftover_pos;
                let end = start + take;
                self.output_f32_buffer[samples_written..samples_written + take]
                    .copy_from_slice(&self.resample_leftover[start..end]);
                self.resample_leftover_pos += take;
                if self.resample_leftover_pos >= self.resample_leftover.len() {
                    self.resample_leftover.clear();
                    self.resample_leftover_pos = 0;
                }
                samples_written += take;
            }
            if samples_written == samples_to_write {
                break;
            }

            let output_frames_remaining = (samples_to_write - samples_written) / channels;
            let source_frames_to_request =
                crate::player::resample_stream::input_frames_for_output_frames(
                    resampler,
                    output_frames_remaining,
                )
                .clamp(256, 8192);
            let temp_samples = source_frames_to_request * channels;
            if self.temp_f32_buffer.len() < temp_samples {
                self.temp_f32_buffer.resize(temp_samples, 0.0);
            }
            self.temp_f32_buffer[..temp_samples].fill(0.0);
            if dsp_callback(DspCallbackEvent::Render(
                &mut self.temp_f32_buffer[..temp_samples],
                channels,
            )) {
                is_eof = true;
            }

            if self.resample_output_f64.len() < temp_samples {
                self.resample_output_f64.resize(temp_samples, 0.0);
            }
            for (destination, source) in self.resample_output_f64[..temp_samples]
                .iter_mut()
                .zip(self.temp_f32_buffer[..temp_samples].iter())
            {
                *destination = *source as f64;
            }

            let required = match crate::player::resample_stream::max_output_samples_for_input(
                resampler,
                source_frames_to_request,
                channels,
            ) {
                Ok(required) => required,
                Err(error) => {
                    log::error!("WASAPI resampler capacity failed: {error}");
                    is_eof = true;
                    break;
                }
            };
            if self.resample_scratch_f64.len() < required {
                self.resample_scratch_f64.resize(required, 0.0);
            }
            let new_samples = match crate::player::resample_stream::resample_into(
                resampler,
                &self.resample_output_f64[..temp_samples],
                &mut self.resample_scratch_f64[..required],
                channels,
            ) {
                Ok(produced) => produced,
                Err(error) => {
                    log::error!("WASAPI resampling failed: {error}");
                    is_eof = true;
                    break;
                }
            };
            if self.resample_leftover_pos >= self.resample_leftover.len() {
                self.resample_leftover.clear();
                self.resample_leftover_pos = 0;
            }
            let append_start = self.resample_leftover.len();
            self.resample_leftover
                .resize(append_start + new_samples, 0.0);
            for (destination, source) in self.resample_leftover[append_start..]
                .iter_mut()
                .zip(self.resample_scratch_f64[..new_samples].iter())
            {
                *destination = *source as f32;
            }
            if is_eof && new_samples == 0 {
                break;
            }
        }
        is_eof
    }
}

fn apply_final_noise_shaper_to_f32(
    final_noise_shaper: &mut crate::player::callback::FinalNoiseShaper,
    output: &mut [f32],
    channels: usize,
    scratch: &mut Vec<f64>,
) {
    if output.is_empty() || !final_noise_shaper.is_enabled() {
        return;
    }

    let sample_count = output.len();
    if scratch.len() < sample_count {
        scratch.resize(sample_count, 0.0);
    }
    for (dst, src) in scratch[..sample_count].iter_mut().zip(output.iter()) {
        *dst = *src as f64;
    }
    if final_noise_shaper
        .process_in_place(&mut scratch[..sample_count], channels)
        .is_err()
    {
        // The WASAPI loop must keep feeding the device: emit the unshaped
        // buffer rather than aborting playback on one shaping failure.
        return;
    }
    for (dst, src) in output.iter_mut().zip(scratch[..sample_count].iter()) {
        *dst = *src as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_callback_eof_silences_unwritten_output_tail() {
        let mut buffers = Buffers::allocate(4, 0, 2, 8);
        buffers.output_f32_buffer.fill(0.75);
        let mut callback: DspCallback = Box::new(|event| {
            let DspCallbackEvent::Render(output, _) = event else {
                return false;
            };
            output[..2].copy_from_slice(&[0.25, -0.25]);
            true
        });

        assert!(buffers.fill_output(None, 2, 8, &mut callback));
        assert_eq!(
            &buffers.output_f32_buffer[..8],
            &[0.25, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn resampler_error_silences_unwritten_output_tail() {
        let mut buffers = Buffers::allocate(4, 4096, 2, 8);
        buffers.output_f32_buffer.fill(0.75);
        buffers.resample_leftover.extend([0.25, -0.25]);
        let mut resampler = crate::processor::StreamingResampler::with_quality(
            1,
            44_100,
            48_000,
            PhaseResponse::Linear,
            ResampleQuality::High,
        )
        .unwrap();
        let mut callback: DspCallback = Box::new(|event| {
            let DspCallbackEvent::Render(output, _) = event else {
                return false;
            };
            output.fill(1.0);
            false
        });

        assert!(buffers.fill_output(Some(&mut resampler), 2, 8, &mut callback));
        assert_eq!(
            &buffers.output_f32_buffer[..8],
            &[0.25, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn final_noise_shaper_disabled_leaves_output_and_scratch_untouched() {
        let params = Arc::new(AtomicNoiseShaperParams::new());
        params.set_enabled(false);
        let mut processor = crate::player::callback::FinalNoiseShaper::new(2, 48_000, params)
            .expect("final noise shaper");
        let mut output = vec![0.1f32, -0.2, 0.3, -0.4];
        let expected = output.clone();
        let mut scratch = Vec::new();

        apply_final_noise_shaper_to_f32(&mut processor, &mut output, 2, &mut scratch);

        assert_eq!(output, expected);
        assert_eq!(scratch.len(), 0);
    }

    #[test]
    fn final_noise_shaper_enabled_uses_scratch_and_updates_output() {
        let params = Arc::new(AtomicNoiseShaperParams::new());
        params.set_enabled(true);
        params.set_curve(crate::processor::NoiseShaperCurve::TpdfOnly);
        let mut processor = crate::player::callback::FinalNoiseShaper::new(2, 48_000, params)
            .expect("final noise shaper");
        let mut output = vec![0.1f32, -0.2, 0.3, -0.4];
        let original = output.clone();
        let mut scratch = Vec::new();

        apply_final_noise_shaper_to_f32(&mut processor, &mut output, 2, &mut scratch);

        assert_eq!(scratch.len(), original.len());
        assert_ne!(output, original);
    }
    #[test]
    fn prepared_converter_renders_and_primes_without_allocating() {
        let params = Arc::new(AtomicNoiseShaperParams::new());
        params.set_enabled(false);
        let mut converter = OutputConverter::new(
            48_000,
            OutputFormat {
                sample_rate: 48_000,
                channels: 2,
                bytes_per_frame: 8,
                encoding: SampleEncoding::Float32,
            },
            4,
            ResampleQuality::High,
            PhaseResponse::Linear,
            params,
        )
        .unwrap();
        let mut callback: DspCallback = Box::new(|event| {
            let DspCallbackEvent::Render(output, channels) = event else {
                return false;
            };
            assert_eq!(channels, 2);
            output.fill(0.25);
            false
        });
        assert_no_alloc::assert_no_alloc(|| {
            let OutputBlock::Audio(bytes) = converter.render(4, &mut callback) else {
                panic!("audio block");
            };
            assert_eq!(&bytes[..4], &0.25_f32.to_le_bytes());
            assert_eq!(bytes.len(), 32);
            assert!(converter.silence().iter().all(|byte| *byte == 0));
        });
    }
}

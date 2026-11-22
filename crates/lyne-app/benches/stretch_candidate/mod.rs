//! Development-only candidate adapter. No transport, clock or output queue.
use std::time::Instant;
use timestretch_core::{NativeProcessor, RatioAdjustment, StretchError};

pub struct Candidate {
    pub core: NativeProcessor,
    pub achieved_speed: f64,
    channels: usize,
    input: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    interleaved: Vec<f64>,
}

pub struct Cycle {
    pub frames: usize,
    pub max_step_ns: u64,
}

impl Candidate {
    pub fn new(rate: u32, channels: usize) -> Result<Self, StretchError> {
        let core = NativeProcessor::new(rate, channels)?;
        let input_frames = core.input_capacity();
        let output_frames = core.output_capacity();
        Ok(Self {
            core,
            achieved_speed: 1.0,
            channels,
            input: std::array::from_fn(|ch| vec![0.0; input_frames * usize::from(ch < channels)]),
            output: std::array::from_fn(|ch| vec![0.0; output_frames * usize::from(ch < channels)]),
            interleaved: vec![0.0; output_frames * channels],
        })
    }

    pub fn ratio(&mut self, speed: f32, pitch: f32) -> Result<(f32, f32), StretchError> {
        if !speed.is_finite()
            || !(0.5..=2.0).contains(&speed)
            || !pitch.is_finite()
            || !(0.5..=2.0).contains(&pitch)
        {
            return Err(StretchError::InvalidRatio("outside candidate screen range"));
        }
        let (status, stretch, pitch) =
            self.core
                .set_ratio(1.0 / speed, pitch, RatioAdjustment::Stretch, false)?;
        if status != 0 {
            return Err(StretchError::InvalidState("native ratio rejected"));
        }
        self.achieved_speed = 1.0 / f64::from(stretch);
        Ok((self.achieved_speed as f32, pitch))
    }

    pub fn demand(&self) -> Result<usize, StretchError> {
        self.core.frames_needed(0)
    }

    pub fn process(&mut self, input: &[f64]) -> Result<Cycle, StretchError> {
        self.run(input, false)
    }

    #[allow(dead_code)] // Used by the finite-stream worker screen, not the P0 cycle bench.
    pub fn prefill(&mut self, input: &[f64]) -> Result<Cycle, StretchError> {
        self.run(input, true)
    }

    fn run(&mut self, input: &[f64], startup: bool) -> Result<Cycle, StretchError> {
        let frames = if startup {
            self.core.prefill_frames()
        } else {
            self.demand()?
        };
        if input.len() != frames * self.channels {
            return Err(StretchError::InvalidFormat(
                "satisfy exact interleaved demand",
            ));
        }
        for (frame, samples) in input.chunks_exact(self.channels).enumerate() {
            for (ch, &sample) in samples.iter().enumerate() {
                self.input[ch][frame] = sample as f32;
            }
        }
        let mut max_step_ns = 0;
        let planar = [
            &self.input[0][..frames],
            &self.input[1][..frames * usize::from(self.channels == 2)],
        ];
        let [left, right] = &mut self.output;
        let mut output = [left.as_mut_slice(), right.as_mut_slice()];
        let frames = if startup {
            let start = Instant::now();
            let frames = self
                .core
                .prefill(&planar[..self.channels], Some(&mut output[..self.channels]))?;
            max_step_ns = start.elapsed().as_nanos() as u64;
            frames
        } else {
            self.core.queue(&planar[..self.channels])?;
            for _ in 0..self.core.process_calls() {
                let start = Instant::now();
                self.core.step()?;
                max_step_ns = max_step_ns.max(start.elapsed().as_nanos() as u64);
            }
            self.core.read(&mut output[..self.channels])?
        };
        for (frame, samples) in self.interleaved[..frames * self.channels]
            .chunks_exact_mut(self.channels)
            .enumerate()
        {
            for (ch, sample) in samples.iter_mut().enumerate() {
                *sample = self.output[ch][frame] as f64;
            }
        }
        Ok(Cycle {
            frames,
            max_step_ns,
        })
    }

    pub fn output(&self, frames: usize) -> &[f64] {
        &self.interleaved[..frames * self.channels]
    }

    pub fn adapter_bytes(&self) -> usize {
        self.input
            .iter()
            .chain(&self.output)
            .map(|v| v.capacity() * 4)
            .sum::<usize>()
            + self.interleaved.capacity() * 8
    }
}

/// Fixed, one-second stereo source; frequency and transient mix are not tuned.
pub fn fixture(rate: u32) -> Vec<f64> {
    (0..rate)
        .flat_map(|frame| {
            let t = f64::from(frame) / f64::from(rate);
            let transient = (-(t % 0.25) * 150.0).exp();
            [440.0, 660.0].map(|f| {
                let phase = std::f64::consts::TAU * f * t;
                phase.sin() * 0.2
                    + (phase * 3.0).sin() * 0.06
                    + transient * (phase * 7.0).sin() * 0.1
            })
        })
        .collect()
}

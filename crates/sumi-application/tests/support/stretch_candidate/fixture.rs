//! Fixed DSP fixture and repeated source shared by stretch measurements.
use sumi_application::player::bench_support::stretch::{Source, SourceRead};

/// Fixed, one-second stereo source; frequency and transient mix are not tuned.
pub fn fixture(rate: u32) -> Vec<f64> {
    (0..rate)
        .flat_map(|frame| {
            let t = f64::from(frame) / f64::from(rate);
            let transient = (-(t % 0.25) * 150.0).exp();
            [440.0, 660.0].map(|frequency| {
                let phase = std::f64::consts::TAU * frequency * t;
                phase.sin() * 0.2
                    + (phase * 3.0).sin() * 0.06
                    + transient * (phase * 7.0).sin() * 0.1
            })
        })
        .collect()
}

#[allow(dead_code)]
pub struct RepeatingSource {
    samples: Vec<f64>,
    channels: usize,
}
#[allow(dead_code)]
impl RepeatingSource {
    pub fn new(rate: u32, channels: usize) -> Self {
        let stereo = fixture(rate);
        let samples = if channels == 1 {
            stereo.as_chunks::<2>().0.iter().map(|x| x[0]).collect()
        } else {
            stereo
        };
        Self { samples, channels }
    }
}
impl Source for RepeatingSource {
    fn read(&self, frame: u64, output: &mut [f64]) -> SourceRead {
        for (i, sample) in output.iter_mut().enumerate() {
            *sample = self.samples[(frame as usize * self.channels + i) % self.samples.len()];
        }
        SourceRead {
            frames: output.len() / self.channels,
            eof: false,
        }
    }
}

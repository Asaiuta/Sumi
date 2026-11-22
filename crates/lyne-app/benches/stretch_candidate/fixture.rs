//! Repeated, bounded source shared by paced and physical-device delivery probes.
use super::{
    candidate,
    stream::{Source, SourceRead},
};

pub struct RepeatingSource {
    samples: Vec<f64>,
    channels: usize,
}
impl RepeatingSource {
    pub fn new(rate: u32, channels: usize) -> Self {
        let stereo = candidate::fixture(rate);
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

//! Application EQ preamp. The control path publishes linear gain; the callback
//! performs one atomic read per block and a frame-synchronous 1024-frame ramp.
use audio_engine_core::{
    audio_block::AudioBlockMut,
    processor::{
        FixedInPlaceProcessor, ProcessBufferParts, ProcessBuffers, ProcessError, ProcessProgress,
        ProcessState, StreamingProcessor,
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

pub const EQ_PREAMP_TRANSITION_FRAMES: usize = 1024;
const NAME: &str = "EqPreamp";

pub struct AtomicEqPreampParams(AtomicU32);
impl Default for AtomicEqPreampParams {
    fn default() -> Self {
        Self::new()
    }
}
impl AtomicEqPreampParams {
    pub fn new() -> Self {
        Self(AtomicU32::new(1.0_f32.to_bits()))
    }
    /// Accept finite linear gains covering the supported +/-12 dB range.
    /// Invalid writes preserve the last value. No other parameter is coupled
    /// to this word, so relaxed ordering supplies the complete snapshot.
    pub fn set_gain(&self, gain: f32) -> bool {
        if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
            return false;
        }
        let _ = self
            .0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |old| {
                Some((gain.to_bits() & 0x7fff_ffff) | (old & 0x8000_0000))
            });
        true
    }
    /// The sign bit is an inactive flag, leaving the validated nonnegative gain
    /// intact. This keeps callback reads coherent without another atomic load.
    pub fn set_active(&self, active: bool) {
        if active {
            self.0.fetch_and(0x7fff_ffff, Ordering::Relaxed);
        } else {
            self.0.fetch_or(0x8000_0000, Ordering::Relaxed);
        }
    }
    pub fn gain(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed) & 0x7fff_ffff)
    }
    fn target(&self) -> f64 {
        let bits = self.0.load(Ordering::Relaxed);
        if bits & 0x8000_0000 != 0 {
            1.
        } else {
            f64::from(f32::from_bits(bits))
        }
    }
}

pub struct EqPreampProcessor {
    params: Arc<AtomicEqPreampParams>,
    channels: usize,
    current: f64,
    target: f64,
    step: f64,
    remaining: usize,
    finished: bool,
    allowed: bool,
}
impl EqPreampProcessor {
    pub fn new(params: Arc<AtomicEqPreampParams>, channels: usize) -> Self {
        let gain = params.target();
        Self {
            params,
            channels,
            current: gain,
            target: gain,
            step: 0.,
            remaining: 0,
            finished: false,
            allowed: true,
        }
    }
    /// Audio-local arbitration with the downstream convolver. Only the owning
    /// chain changes this at its preamp boundary; shared gain writes cannot
    /// reopen a chain that still owns a FIR kernel.
    pub(crate) fn set_allowed(&mut self, allowed: bool) {
        self.allowed = allowed;
    }
    fn validate_channels(&self, channels: usize) -> Result<(), ProcessError> {
        if channels != self.channels {
            return Err(ProcessError::ChannelCountMismatch {
                processor: NAME,
                expected_channels: self.channels,
                actual_channels: channels,
            });
        }
        Ok(())
    }
    fn sync(&mut self) {
        let bits = self.params.0.load(Ordering::Relaxed);
        if !self.allowed || bits & 0x8000_0000 != 0 {
            self.current = 1.;
            self.target = 1.;
            self.remaining = 0;
            return;
        }
        let target = f64::from(f32::from_bits(bits));
        if self.target != target {
            self.target = target;
            self.remaining = EQ_PREAMP_TRANSITION_FRAMES;
            self.step = (target - self.current) / EQ_PREAMP_TRANSITION_FRAMES as f64;
        }
    }
    fn apply(&mut self, samples: &mut [f64]) {
        for frame in samples.chunks_exact_mut(self.channels) {
            if self.remaining > 0 {
                self.current += self.step;
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.current = self.target;
                }
            }
            for sample in frame {
                *sample *= self.current;
            }
        }
    }
}
impl StreamingProcessor for EqPreampProcessor {
    fn name(&self) -> &'static str {
        NAME
    }
    fn process(&mut self, buffers: ProcessBuffers<'_>) -> Result<ProcessProgress, ProcessError> {
        if self.finished {
            return Err(ProcessError::AlreadyFinished { processor: NAME });
        }
        self.validate_channels(buffers.channels())?;
        self.sync();
        let bypass = self.remaining == 0 && self.current == 1.;
        let (frames, state) = match buffers.into_parts() {
            ProcessBufferParts::InPlace(mut block) => {
                let frames = block.frames();
                if !bypass {
                    self.apply(block.samples_mut());
                }
                (frames, ProcessState::NeedInput)
            }
            ProcessBufferParts::OutOfPlace { input, mut output } => {
                let frames = input.frames().min(output.frames());
                let samples = frames * self.channels;
                let target = &mut output.samples_mut()[..samples];
                target.copy_from_slice(&input.samples()[..samples]);
                if !bypass {
                    self.apply(target);
                }
                (
                    frames,
                    if frames < input.frames() {
                        ProcessState::NeedOutput
                    } else {
                        ProcessState::NeedInput
                    },
                )
            }
        };
        Ok(ProcessProgress::new(frames, frames, state).with_bypassed(bypass))
    }
    fn finish(&mut self, output: AudioBlockMut<'_>) -> Result<ProcessProgress, ProcessError> {
        self.validate_channels(output.channels())?;
        self.finished = true;
        Ok(ProcessProgress::finished(0))
    }
    fn reset(&mut self) -> Result<(), ProcessError> {
        self.current = if self.allowed {
            self.params.target()
        } else {
            1.
        };
        self.target = self.current;
        self.remaining = 0;
        self.step = 0.;
        self.finished = false;
        Ok(())
    }
    fn set_sample_rate(&mut self, sample_rate_hz: u32) -> Result<(), ProcessError> {
        if sample_rate_hz == 0 {
            return Err(ProcessError::InvalidSampleRate {
                processor: NAME,
                sample_rate_hz,
            });
        }
        Ok(())
    }
}
impl FixedInPlaceProcessor for EqPreampProcessor {}

#[cfg(test)]
mod tests {
    use super::*;
    use audio_engine_core::{audio_block::AudioBlockRef, processor::process_checked};
    fn run(processor: &mut EqPreampProcessor, samples: &mut [f64], channels: usize) {
        let buffers = ProcessBuffers::in_place(AudioBlockMut::new(samples, channels).unwrap());
        let result = assert_no_alloc::assert_no_alloc(|| process_checked(processor, buffers));
        let _ = result.unwrap();
    }
    #[test]
    fn independent_db_reference_and_invalid_publication() {
        let params = Arc::new(AtomicEqPreampParams::new());
        for (db, expected) in [
            (-12.0_f64, 0.251188643150958),
            (0., 1.),
            (12., 3.981071705534972),
        ] {
            assert!(params.set_gain(10.0_f64.powf(db / 20.) as f32));
            let mut processor = EqPreampProcessor::new(params.clone(), 2);
            let mut input = [0.5, -0.25, 0.125, -0.75];
            run(&mut processor, &mut input, 2);
            for (actual, original) in input.into_iter().zip([0.5, -0.25, 0.125, -0.75]) {
                assert!((actual - original * expected).abs() < 2e-7);
            }
        }
        let prior = params.gain();
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1., 4.1] {
            assert!(!params.set_gain(invalid));
            assert_eq!(params.gain(), prior);
        }
    }
    #[test]
    fn ramp_counts_frames_across_blocks_and_all_channels_share_gain() {
        for channels in [1, 2, 6] {
            let params = Arc::new(AtomicEqPreampParams::new());
            let mut processor = EqPreampProcessor::new(params.clone(), channels);
            params.set_gain(2.);
            let mut total = 0;
            for frames in [17, 0, 400, 607, 13] {
                let mut samples = vec![1.; frames * channels];
                run(&mut processor, &mut samples, channels);
                for (index, frame) in samples.chunks_exact(channels).enumerate() {
                    let expected = 1. + ((total + index + 1).min(1024) as f64 / 1024.);
                    for sample in frame {
                        assert!((sample - expected).abs() < 1e-12);
                    }
                }
                total += frames;
            }
        }
    }
    #[test]
    fn mid_ramp_retarget_starts_at_current_gain_and_reset_reads_latest() {
        let params = Arc::new(AtomicEqPreampParams::new());
        let mut processor = EqPreampProcessor::new(params.clone(), 2);
        params.set_gain(3.);
        run(&mut processor, &mut [1.; 512], 2);
        params.set_gain(0.5);
        let mut next = [1.; 2048];
        run(&mut processor, &mut next, 2);
        assert_eq!(next[0], 1.5 - 1. / 1024.);
        assert_eq!(next[2047], 0.5);
        params.set_gain(2.);
        processor.reset().unwrap();
        run(&mut processor, &mut next[..4], 2);
        assert_eq!(
            &next[..4],
            &[
                2. * (1.5 - 1. / 1024.),
                2. * (1.5 - 1. / 1024.),
                2. * (1.5 - 2. / 1024.),
                2. * (1.5 - 2. / 1024.)
            ]
        );
    }
    #[test]
    fn inactive_bypasses_immediately_and_retains_selected_gain() {
        let params = Arc::new(AtomicEqPreampParams::new());
        params.set_gain(2.);
        let mut processor = EqPreampProcessor::new(params.clone(), 2);
        params.set_active(false);
        params.set_gain(3.);
        let mut samples = [1.; 4];
        run(&mut processor, &mut samples, 2);
        assert_eq!(samples, [1.; 4]);
        assert_eq!(params.gain(), 3.);
        params.set_active(true);
        run(&mut processor, &mut samples, 2);
        assert_eq!(
            samples,
            [
                1. + 2. / 1024.,
                1. + 2. / 1024.,
                1. + 4. / 1024.,
                1. + 4. / 1024.
            ]
        );
    }
    #[test]
    fn out_of_place_capacity_finish_and_geometry_are_checked() {
        let params = Arc::new(AtomicEqPreampParams::new());
        params.set_gain(2.);
        let mut processor = EqPreampProcessor::new(params, 2);
        let input = [0.25; 8];
        let mut output = [7.; 4];
        let buffers = ProcessBuffers::out_of_place(
            AudioBlockRef::new(&input, 2).unwrap(),
            AudioBlockMut::new(&mut output, 2).unwrap(),
        )
        .unwrap();
        let progress = process_checked(&mut processor, buffers).unwrap();
        assert_eq!(progress.consumed_frames(), 2);
        assert_eq!(progress.state(), ProcessState::NeedOutput);
        assert_eq!(output, [0.5; 4]);
        for _ in 0..2 {
            assert_eq!(
                processor
                    .finish(AudioBlockMut::new(&mut output, 2).unwrap())
                    .unwrap()
                    .produced_frames(),
                0
            );
        }
        assert!(matches!(
            processor.process(ProcessBuffers::in_place(
                AudioBlockMut::new(&mut output, 2).unwrap()
            )),
            Err(ProcessError::AlreadyFinished { .. })
        ));
        processor.reset().unwrap();
        assert!(matches!(
            processor.process(ProcessBuffers::in_place(
                AudioBlockMut::new(&mut output, 1).unwrap()
            )),
            Err(ProcessError::ChannelCountMismatch { .. })
        ));
        assert!(processor.set_sample_rate(0).is_err());
    }
}

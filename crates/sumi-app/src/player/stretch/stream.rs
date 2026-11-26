//! Finite/streaming host adapter for the pinned kernel, evaluated off realtime.
use audio_engine_core::processor::stretch::{StretchError, StretchProcessor};
use thiserror::Error;

/// Errors from the application-owned stream adapter around the core processor.
#[derive(Debug, Error)]
pub enum StreamError {
    /// The reusable processor rejected a format, ratio, or processing call.
    #[error(transparent)]
    Processor(#[from] StretchError),
    /// Speed or pitch controls were outside the stream's supported range.
    #[error("stretch speed must be finite and in 0.5..=2.0, with semitones in -12..=12")]
    InvalidControls,
    /// The stream requires a nonzero rate and mono or stereo geometry.
    #[error("stretch stream geometry must have a nonzero sample rate and one or two channels")]
    InvalidGeometry,
    /// An interleaved output buffer ended in a partial frame.
    #[error("stretch output must contain complete interleaved frames")]
    IncompleteOutputFrame,
    /// A source returned more frames than the worker requested.
    #[error("stretch source returned more frames than requested")]
    SourceExceededRequest,
    /// Kernel demand exceeded the preallocated stream input buffer.
    #[error("stretch processor input demand exceeds the stream buffer capacity")]
    InputDemandExceedsCapacity,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub speed: f32,
    pub semitones: i8,
    pub preserve_pitch: bool,
}
impl Default for Controls {
    fn default() -> Self {
        Self {
            speed: 1.0,
            semitones: 0,
            preserve_pitch: true,
        }
    }
}
impl Controls {
    pub fn pitch(self) -> f32 {
        if self.preserve_pitch {
            2.0f32.powf(f32::from(self.semitones) / 12.0)
        } else {
            self.speed
        }
    }
    pub fn bypass(self) -> bool {
        self.speed == 1.0 && (!self.preserve_pitch || self.semitones == 0)
    }
    pub fn validate(self) -> Result<(), StreamError> {
        if !self.speed.is_finite()
            || !(0.5..=2.0).contains(&self.speed)
            || !(-12..=12).contains(&self.semitones)
        {
            return Err(StreamError::InvalidControls);
        }
        Ok(())
    }
}

/// A source may return fewer frames temporarily. Only `eof` terminates input.
#[derive(Clone, Copy, Default)]
pub struct SourceRead {
    pub frames: usize,
    pub eof: bool,
}
/// Already-resident PCM only: each read must return promptly. Decoder/network
/// work belongs to the existing source producer; a stalled window returns zero
/// frames without EOF. The worker never publishes a playback cursor here.
pub trait Source: Send + Sync + 'static {
    fn read(&self, source_frame: u64, interleaved: &mut [f64]) -> SourceRead;
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Rendered {
    pub frames: usize,
    pub source_start: f64,
    pub source_end: f64,
    pub eof: bool,
    pub stalled: bool,
}

pub struct Stream {
    processor: Option<StretchProcessor>,
    input: Vec<f64>,
    channels: usize,
    origin: u64,
    source_cursor: u64,
    source_end: Option<u64>,
    speed: f64,
    filled: usize,
    started: bool,
    discard: usize,
    pending_start: usize,
    pending_end: usize,
    rendered: u64,
    pub max_step_ns: u64,
}
impl Stream {
    pub fn new(
        rate: u32,
        channels: usize,
        controls: Controls,
        origin: u64,
    ) -> Result<Self, StreamError> {
        controls.validate()?;
        if channels == 0 || channels > 2 || rate == 0 {
            return Err(StreamError::InvalidGeometry);
        }
        let mut processor = if controls.bypass() {
            None
        } else {
            Some(StretchProcessor::new(rate, channels)?)
        };
        let speed = match &mut processor {
            Some(p) => {
                p.set_ratio(controls.speed, controls.pitch())?;
                p.achieved_speed()
            }
            None => 1.0,
        };
        let input_capacity = processor
            .as_ref()
            .map_or(0, StretchProcessor::input_capacity_frames);
        let discard = processor
            .as_ref()
            .map_or(0, StretchProcessor::initial_unused_frames);
        Ok(Self {
            processor,
            input: vec![0.0; input_capacity * channels],
            channels,
            origin,
            source_cursor: origin,
            source_end: None,
            speed,
            filled: 0,
            started: false,
            discard,
            pending_start: 0,
            pending_end: 0,
            rendered: 0,
            max_step_ns: 0,
        })
    }
    pub fn speed(&self) -> f64 {
        self.speed
    }
    pub fn adapter_bytes(&self) -> usize {
        self.input.capacity() * 8
            + self
                .processor
                .as_ref()
                .map_or(0, StretchProcessor::adapter_bytes)
    }
    pub fn kernel_buffer_bytes(&self) -> usize {
        self.processor
            .as_ref()
            .map_or(0, StretchProcessor::kernel_buffer_bytes)
    }
    pub fn source_cursor(&self) -> u64 {
        self.source_cursor
    }
    fn target(&self) -> Option<u64> {
        self.source_end
            .map(|end| ((end - self.origin) as f64 / self.speed).round() as u64)
    }
    fn position(&self) -> f64 {
        if self.target().is_some_and(|n| self.rendered >= n) {
            return self.source_end.expect("finite target") as f64;
        }
        let frame = self.origin as f64 + self.rendered as f64 * self.speed;
        self.source_end.map_or(frame, |end| frame.min(end as f64))
    }
    /// Each call executes at most one kernel cycle, so cancellation has a bound.
    pub fn render(
        &mut self,
        source: &dyn Source,
        output: &mut [f64],
    ) -> Result<Rendered, StreamError> {
        if !output.len().is_multiple_of(self.channels) {
            return Err(StreamError::IncompleteOutputFrame);
        }
        let source_start = self.position();
        if self.processor.is_none() {
            let read = source.read(self.source_cursor, output);
            if read.frames > output.len() / self.channels {
                return Err(StreamError::SourceExceededRequest);
            }
            self.source_cursor += read.frames as u64;
            self.rendered += read.frames as u64;
            return Ok(Rendered {
                frames: read.frames,
                source_start,
                source_end: self.source_cursor as f64,
                eof: read.eof,
                stalled: read.frames == 0 && !read.eof,
            });
        }
        if self.pending_start == self.pending_end
            && !self.target().is_some_and(|n| self.rendered >= n)
        {
            let processor = self.processor.as_mut().expect("transformed stream");
            let need = if self.started {
                processor.demand()?
            } else {
                processor.prefill_frames()
            };
            if need > self.input.len() / self.channels {
                return Err(StreamError::InputDemandExceedsCapacity);
            }
            if self.filled < need && self.source_end.is_none() {
                let read = source.read(
                    self.source_cursor,
                    &mut self.input[self.filled * self.channels..need * self.channels],
                );
                if read.frames > need - self.filled {
                    return Err(StreamError::SourceExceededRequest);
                }
                self.filled += read.frames;
                self.source_cursor += read.frames as u64;
                if read.eof {
                    self.source_end = Some(self.source_cursor);
                }
                if self.filled < need && !read.eof {
                    return Ok(Rendered {
                        source_start,
                        source_end: source_start,
                        stalled: true,
                        ..Rendered::default()
                    });
                }
            }
            self.input[self.filled * self.channels..need * self.channels].fill(0.0);
            let cycle = if self.started {
                processor.process(&self.input[..need * self.channels])?
            } else {
                self.started = true;
                processor.prefill(&self.input[..need * self.channels])?
            };
            self.filled = 0;
            self.max_step_ns = self.max_step_ns.max(cycle.max_step_ns);
            self.pending_start = self.discard.min(cycle.frames);
            self.discard -= self.pending_start;
            self.pending_end = cycle.frames;
        }
        let frames = (output.len() / self.channels)
            .min(self.pending_end - self.pending_start)
            .min(
                self.target()
                    .map_or(usize::MAX, |n| n.saturating_sub(self.rendered) as usize),
            );
        let processor = self.processor.as_ref().expect("transformed stream");
        processor.copy_output_frames(
            self.pending_start,
            frames,
            &mut output[..frames * self.channels],
        )?;
        self.pending_start += frames;
        self.rendered += frames as u64;
        Ok(Rendered {
            frames,
            source_start,
            source_end: self.position(),
            eof: self.target().is_some_and(|n| self.rendered >= n),
            stalled: false,
        })
    }
}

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
    #[error("time-stretch memory admission failed: {0}")]
    Memory(String),
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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

fn read_at(
    source: &dyn Source,
    frame: u64,
    fraction: f64,
    channels: usize,
    output: &mut [f64],
) -> Result<SourceRead, StreamError> {
    if fraction == 0.0 {
        let read = source.read(frame, output);
        return if read.frames <= output.len() / channels {
            Ok(read)
        } else {
            Err(StreamError::SourceExceededRequest)
        };
    }
    // Worker stack storage: a fractional restart needs one lookahead frame.
    // A temporary short read must retain that frame for the next request.
    let mut scratch = [0.0; 1026];
    let mut result = SourceRead::default();
    while result.frames < output.len() / channels {
        let wanted = (output.len() / channels - result.frames).min(512);
        let read = source.read(
            frame + result.frames as u64,
            &mut scratch[..(wanted + 1) * channels],
        );
        if read.frames > wanted + 1 {
            return Err(StreamError::SourceExceededRequest);
        }
        let available = if read.eof {
            read.frames
        } else {
            read.frames.saturating_sub(1)
        };
        let count = wanted.min(available);
        for index in 0..count {
            for channel in 0..channels {
                let a = scratch[index * channels + channel];
                let b = scratch[(index + 1).min(read.frames - 1) * channels + channel];
                output[(result.frames + index) * channels + channel] = a + (b - a) * fraction;
            }
        }
        result.frames += count;
        result.eof = read.eof && count == read.frames;
        if count < wanted || result.eof {
            break;
        }
    }
    Ok(result)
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
    _reservation: Option<crate::player::streaming::memory::DecodedMemoryReservation>,
    processor: Option<StretchProcessor>,
    input: Vec<f64>,
    rate: u32,
    channels: usize,
    origin: f64,
    source_fraction: f64,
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
        Self::new_at(rate, channels, controls, origin as f64)
    }

    /// Keep the fractional source coordinate across parameter boundaries. Input
    /// is interpolated only for a fractional restart; integer unity is untouched.
    pub(super) fn new_at(
        rate: u32,
        channels: usize,
        controls: Controls,
        origin: f64,
    ) -> Result<Self, StreamError> {
        controls.validate()?;
        if channels == 0 || channels > 2 || rate == 0 {
            return Err(StreamError::InvalidGeometry);
        }
        let mut stream = Self {
            _reservation: None,
            processor: None,
            input: Vec::new(),
            rate,
            channels,
            origin: 0.0,
            source_fraction: 0.0,
            source_cursor: 0,
            source_end: None,
            speed: 1.0,
            filled: 0,
            started: false,
            discard: 0,
            pending_start: 0,
            pending_end: 0,
            rendered: 0,
            max_step_ns: 0,
        };
        stream.restart_at(controls, origin)?;
        Ok(stream)
    }

    /// Drop the old kernel before building a replacement at the exact source boundary.
    /// A non-bypass reservation is retained across the rebuild to avoid double admission.
    pub(super) fn restart_at(
        &mut self,
        controls: Controls,
        origin: f64,
    ) -> Result<(), StreamError> {
        controls.validate()?;
        self.processor = None;
        self.input = Vec::new();
        let reservation = if controls.bypass() {
            None
        } else {
            Some(match self._reservation.take() {
                Some(reservation) => reservation,
                None => {
                    let ceiling = if self.rate == 96_000 { 32 } else { 16 } * 1024 * 1024;
                    crate::player::streaming::memory::process_decoded_memory_ledger()
                        .try_reserve(
                            crate::player::streaming::memory::DecodedMemoryOwner::TimeStretch,
                            ceiling,
                        )
                        .map_err(|error| StreamError::Memory(error.to_string()))?
                }
            })
        };
        let mut processor = if controls.bypass() {
            None
        } else {
            Some(StretchProcessor::new(self.rate, self.channels)?)
        };
        let speed = match &mut processor {
            Some(processor) => {
                processor.set_ratio(controls.speed, controls.pitch())?;
                processor.achieved_speed()
            }
            None => 1.0,
        };
        let input_capacity = processor
            .as_ref()
            .map_or(0, StretchProcessor::input_capacity_frames);
        self.input = vec![0.0; input_capacity * self.channels];
        self._reservation = reservation;
        self.processor = processor;
        self.origin = origin;
        self.source_fraction = origin.fract();
        self.source_cursor = origin as u64;
        self.source_end = None;
        self.speed = speed;
        self.filled = 0;
        self.started = false;
        self.discard = self
            .processor
            .as_ref()
            .map_or(0, StretchProcessor::initial_unused_frames);
        self.pending_start = 0;
        self.pending_end = 0;
        self.rendered = 0;
        self.max_step_ns = 0;
        Ok(())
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
            .map(|end| ((end as f64 - self.origin).max(0.0) / self.speed).round() as u64)
    }
    pub(super) fn position(&self) -> f64 {
        if self.target().is_some_and(|n| self.rendered >= n) {
            return self.source_end.expect("finite target") as f64;
        }
        let frame = self.origin + self.rendered as f64 * self.speed;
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
            let read = read_at(
                source,
                self.source_cursor,
                self.source_fraction,
                self.channels,
                output,
            )?;
            self.source_cursor += read.frames as u64;
            self.rendered += read.frames as u64;
            if read.eof {
                self.source_end = Some(self.source_cursor);
            }
            return Ok(Rendered {
                frames: read.frames,
                source_start,
                source_end: self.position(),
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
                let read = read_at(
                    source,
                    self.source_cursor,
                    self.source_fraction,
                    self.channels,
                    &mut self.input[self.filled * self.channels..need * self.channels],
                )?;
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

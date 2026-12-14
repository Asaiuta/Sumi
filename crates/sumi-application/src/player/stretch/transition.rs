//! Source-aligned parameter changes, entirely on the stretch worker.
use super::delivery::BLOCK_FRAMES;
use super::stream::{Controls, Rendered, Source, Stream, StreamError};

struct Lane {
    stream: Stream,
    samples: [f64; BLOCK_FRAMES * 2],
    span: Rendered,
    offset: usize,
}

impl Lane {
    fn new(stream: Stream) -> Self {
        Self {
            stream,
            samples: [0.0; BLOCK_FRAMES * 2],
            span: Rendered::default(),
            offset: 0,
        }
    }

    fn position(&self) -> f64 {
        if self.span.frames > self.offset {
            self.span.source_start
                + (self.span.source_end - self.span.source_start) * self.offset as f64
                    / self.span.frames as f64
        } else {
            self.stream.position()
        }
    }

    fn fill(&mut self, source: &dyn Source, channels: usize) -> Result<(), StreamError> {
        if self.offset == self.span.frames && !self.span.eof {
            self.span = self
                .stream
                .render(source, &mut self.samples[..BLOCK_FRAMES * channels])?;
            self.offset = 0;
        }
        Ok(())
    }
}

struct PendingTransition {
    controls: Controls,
    boundary: f64,
    origin: f64,
    source_offset: f64,
    frames: usize,
    tail: Vec<f64>,
    reservation: crate::player::streaming::memory::DecodedMemoryReservation,
}

struct Fade {
    tail: Vec<f64>,
    old_frames: usize,
    old_source_cursor: u64,
    old_max_step_ns: u64,
    done: usize,
    frames: usize,
    source_offset: f64,
    _reservation: crate::player::streaming::memory::DecodedMemoryReservation,
}

pub(super) struct TransitionStream {
    active: Lane,
    pending: Option<Box<PendingTransition>>,
    fade: Option<Box<Fade>>,
    rate: u32,
    channels: usize,
}

impl TransitionStream {
    pub(super) fn new(
        rate: u32,
        channels: usize,
        controls: Controls,
        origin: u64,
    ) -> Result<Self, StreamError> {
        Ok(Self {
            active: Lane::new(Stream::new(rate, channels, controls, origin)?),
            pending: None,
            fade: None,
            rate,
            channels,
        })
    }

    pub(super) fn transitioning(&self) -> bool {
        self.pending.is_some() || self.fade.is_some()
    }

    pub(super) fn transition(&mut self, controls: Controls) -> Result<(), StreamError> {
        debug_assert!(self.pending.is_none() && self.fade.is_none());
        controls.validate()?;
        let boundary = self.active.position();
        let origin = if controls.bypass() {
            boundary.round()
        } else {
            boundary
        };
        let frames = (self.rate as usize / 100).max(2);
        let samples = frames * self.channels;
        let bytes = samples * std::mem::size_of::<f64>()
            + std::mem::size_of::<PendingTransition>()
            + std::mem::size_of::<Fade>();
        let reservation = crate::player::streaming::memory::process_decoded_memory_ledger()
            .try_reserve(
                crate::player::streaming::memory::DecodedMemoryOwner::TimeStretch,
                bytes,
            )
            .map_err(|error| StreamError::Memory(error.to_string()))?;
        let mut tail = Vec::new();
        tail.try_reserve_exact(samples)
            .map_err(|error| StreamError::Memory(error.to_string()))?;
        self.pending = Some(Box::new(PendingTransition {
            controls,
            boundary,
            origin,
            source_offset: boundary - origin,
            frames,
            tail,
            reservation,
        }));
        Ok(())
    }

    fn capture_transition_tail(&mut self, source: &dyn Source) -> Result<bool, StreamError> {
        self.active.fill(source, self.channels)?;
        let active = &mut self.active;
        let pending = self.pending.as_mut().expect("pending transition");
        let filled = pending.tail.len() / self.channels;
        let remaining = pending.frames - filled;
        let available = active.span.frames - active.offset;
        let copied = remaining.min(available);
        let start = active.offset * self.channels;
        let end = start + copied * self.channels;
        pending.tail.extend_from_slice(&active.samples[start..end]);
        active.offset += copied;
        let old_eof = active.span.eof && active.offset == active.span.frames;
        Ok(pending.tail.len() == pending.frames * self.channels || old_eof)
    }

    pub(super) fn speed(&self) -> f64 {
        self.active.stream.speed()
    }
    pub(super) fn source_cursor(&self) -> u64 {
        self.active
            .stream
            .source_cursor()
            .max(self.fade.as_ref().map_or(0, |fade| fade.old_source_cursor))
    }
    pub(super) fn adapter_bytes(&self) -> usize {
        self.active.stream.adapter_bytes()
            + std::mem::size_of::<Self>()
            + self.pending.as_ref().map_or(0, |pending| {
                pending.tail.capacity() * std::mem::size_of::<f64>()
                    + std::mem::size_of::<PendingTransition>()
            })
            + self.fade.as_ref().map_or(0, |fade| {
                fade.tail.capacity() * std::mem::size_of::<f64>() + std::mem::size_of::<Fade>()
            })
    }
    pub(super) fn kernel_buffer_bytes(&self) -> usize {
        self.active.stream.kernel_buffer_bytes()
    }
    pub(super) fn max_step_ns(&self) -> u64 {
        self.active
            .stream
            .max_step_ns
            .max(self.fade.as_ref().map_or(0, |fade| fade.old_max_step_ns))
    }
    fn position(&self) -> f64 {
        if let Some(pending) = &self.pending {
            return pending.boundary;
        }
        self.active.position()
            + self.fade.as_ref().map_or(0.0, |fade| {
                fade.source_offset * (1.0 - fade.done as f64 / fade.frames as f64)
            })
    }

    /// At most one kernel cycle per lane. Starvation retains both prefixes; it
    /// never advances one side of a fade without the other side's samples.
    pub(super) fn render(
        &mut self,
        source: &dyn Source,
        output: &mut [f64],
    ) -> Result<Rendered, StreamError> {
        if !output.len().is_multiple_of(self.channels) {
            return Err(StreamError::IncompleteOutputFrame);
        }
        if output.is_empty() {
            return Ok(Rendered::default());
        }
        if self.pending.is_some() {
            if !self.capture_transition_tail(source)? {
                let boundary = self.pending.as_ref().expect("pending transition").boundary;
                return Ok(Rendered {
                    source_start: boundary,
                    source_end: boundary,
                    stalled: true,
                    ..Rendered::default()
                });
            }
            let pending = self.pending.take().expect("completed transition");
            let old_frames = pending.tail.len() / self.channels;
            let old_source_cursor = self.active.stream.source_cursor();
            let old_max_step_ns = self.active.stream.max_step_ns;
            self.active
                .stream
                .restart_at(pending.controls, pending.origin)?;
            self.active.span = Rendered::default();
            self.active.offset = 0;
            self.fade = Some(Box::new(Fade {
                tail: pending.tail,
                old_frames,
                old_source_cursor,
                old_max_step_ns,
                done: 0,
                frames: pending.frames,
                source_offset: pending.source_offset,
                _reservation: pending.reservation,
            }));
        }
        self.active.fill(source, self.channels)?;
        let source_start = self.position();
        let mut frames =
            (output.len() / self.channels).min(self.active.span.frames - self.active.offset);
        if let Some(fade) = &self.fade {
            frames = frames.min(fade.frames - fade.done);
        }
        for index in 0..frames {
            let mix = self.fade.as_ref().map_or(1.0, |fade| {
                (fade.done + index) as f64 / (fade.frames - 1) as f64
            });
            for channel in 0..self.channels {
                let next =
                    self.active.samples[(self.active.offset + index) * self.channels + channel];
                let old = self.fade.as_ref().map_or(next, |fade| {
                    let old_frame = fade.done + index;
                    if old_frame < fade.old_frames {
                        fade.tail[old_frame * self.channels + channel]
                    } else {
                        0.0
                    }
                });
                output[index * self.channels + channel] = if self.fade.is_some() {
                    old * (1.0 - mix) + next * mix
                } else {
                    next
                };
            }
        }
        self.active.offset += frames;
        if let Some(fade) = &mut self.fade {
            fade.done += frames;
            if fade.done == fade.frames {
                self.fade = None;
            }
        }
        let eof = self.active.span.eof && self.active.offset == self.active.span.frames;
        if eof {
            self.fade = None;
        }
        Ok(Rendered {
            frames,
            source_start,
            source_end: self.position(),
            eof,
            stalled: frames == 0 && !eof,
        })
    }
}

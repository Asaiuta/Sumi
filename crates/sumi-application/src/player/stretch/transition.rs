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

struct Fade {
    old: Lane,
    done: usize,
    frames: usize,
    source_offset: f64,
}

pub(super) struct TransitionStream {
    active: Lane,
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
            fade: None,
            rate,
            channels,
        })
    }

    pub(super) fn transitioning(&self) -> bool {
        self.fade.is_some()
    }

    pub(super) fn transition(&mut self, controls: Controls) -> Result<(), StreamError> {
        debug_assert!(self.fade.is_none());
        let source_position = self.active.position();
        let origin = if controls.bypass() {
            source_position.round()
        } else {
            source_position
        };
        let next = Lane::new(Stream::new_at(self.rate, self.channels, controls, origin)?);
        let old = std::mem::replace(&mut self.active, next);
        self.fade = Some(Box::new(Fade {
            old,
            done: 0,
            frames: (self.rate as usize / 100).max(2),
            source_offset: source_position - origin,
        }));
        Ok(())
    }

    pub(super) fn speed(&self) -> f64 {
        self.active.stream.speed()
    }
    pub(super) fn source_cursor(&self) -> u64 {
        self.active.stream.source_cursor().max(
            self.fade
                .as_ref()
                .map_or(0, |fade| fade.old.stream.source_cursor()),
        )
    }
    pub(super) fn adapter_bytes(&self) -> usize {
        self.active.stream.adapter_bytes()
            + std::mem::size_of::<Self>()
            + self.fade.as_ref().map_or(0, |fade| {
                fade.old.stream.adapter_bytes() + std::mem::size_of::<Fade>()
            })
    }
    pub(super) fn kernel_buffer_bytes(&self) -> usize {
        self.active.stream.kernel_buffer_bytes()
            + self
                .fade
                .as_ref()
                .map_or(0, |fade| fade.old.stream.kernel_buffer_bytes())
    }
    pub(super) fn max_step_ns(&self) -> u64 {
        self.active.stream.max_step_ns.max(
            self.fade
                .as_ref()
                .map_or(0, |fade| fade.old.stream.max_step_ns),
        )
    }
    fn position(&self) -> f64 {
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
        self.active.fill(source, self.channels)?;
        let source_start = self.position();
        let mut frames =
            (output.len() / self.channels).min(self.active.span.frames - self.active.offset);
        if let Some(fade) = &mut self.fade {
            fade.old.fill(source, self.channels)?;
            if !fade.old.span.eof {
                frames = frames.min(fade.old.span.frames - fade.old.offset);
            }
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
                    if fade.old.offset + index < fade.old.span.frames {
                        fade.old.samples[(fade.old.offset + index) * self.channels + channel]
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
            fade.old.offset = (fade.old.offset + frames).min(fade.old.span.frames);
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

//! Bounded input-to-output time mapping, including resampler lookahead/latency.
use super::SourceSpan;
use crate::player::state::SharedState;
use crate::player::PlaybackSpeed;
use crate::processor::{StreamingProcessor, StreamingResampler};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;

const MAX_INTERVALS: usize = 128;

#[derive(Clone, Copy)]
struct Interval {
    output_start: f64,
    output_end: f64,
    source_start: f64,
    source_end: f64,
    controls: PlaybackSpeed,
    rate: f64,
    seek: u64,
}
impl Interval {
    fn position(self, output: f64) -> f64 {
        let fraction =
            ((output - self.output_start) / (self.output_end - self.output_start)).clamp(0., 1.);
        self.source_start + (self.source_end - self.source_start) * fraction
    }
}

pub(super) struct ResampleClock {
    intervals: VecDeque<Interval>,
    input: u64,
    consumed: u64,
    pub(super) finished: bool,
}
impl ResampleClock {
    pub(super) fn new() -> Self {
        Self {
            intervals: VecDeque::with_capacity(MAX_INTERVALS),
            input: 0,
            consumed: 0,
            finished: false,
        }
    }
    pub(super) fn reset(&mut self) {
        self.intervals.clear();
        self.input = 0;
        self.consumed = 0;
        self.finished = false;
    }
    pub(super) fn push(
        &mut self,
        rs: &StreamingResampler,
        frames: usize,
        span: SourceSpan,
    ) -> bool {
        let SourceSpan {
            start,
            end,
            controls,
            rate,
            seek,
        } = span;
        let ratio = f64::from(rs.to_rate()) / f64::from(rs.from_rate());
        let delay = rs.latency().frames_at_rate_f64(rs.to_rate()).unwrap_or(0.);
        let interval = Interval {
            output_start: self.input as f64 * ratio + delay,
            output_end: (self.input + frames as u64) as f64 * ratio + delay,
            source_start: start,
            source_end: end,
            controls,
            rate,
            seek,
        };
        self.input += frames as u64;
        // Adjacent equal affine intervals share one entry, including the common
        // unity path. Never grow this queue from a callback.
        if let Some(last) = self.intervals.back_mut() {
            let old_slope =
                (last.source_end - last.source_start) / (last.output_end - last.output_start);
            let new_slope = (end - start) / (interval.output_end - interval.output_start);
            if last.seek == seek
                && last.controls == controls
                && last.rate == rate
                && (last.source_end - start).abs() < 1e-6
                && (old_slope - new_slope).abs() < 1e-9
            {
                last.source_end = end;
                last.output_end = interval.output_end;
                return true;
            }
        }
        if self.intervals.len() == MAX_INTERVALS {
            return false;
        }
        self.intervals.push_back(interval);
        true
    }
    pub(super) fn consume(&mut self, shared: &SharedState, frames: usize) {
        let start = self.consumed as f64;
        self.consumed += frames as u64;
        let end = self.consumed as f64;
        while self.intervals.len() > 1
            && self
                .intervals
                .front()
                .is_some_and(|span| span.output_end <= end)
        {
            self.intervals.pop_front();
        }
        if let Some(span) = self.intervals.front() {
            if end > span.output_start
                && span.seek
                    == shared
                        .playback_clock
                        .requested
                        .seek_slot_serial
                        .load(Ordering::Acquire)
            {
                shared.stretch.publish(span.controls, span.rate);
                shared.mark_render_clock_span(
                    span.position(start).round() as u64,
                    span.position(end).round() as u64,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_output_crosses_speed_and_track_boundaries_only_when_consumed() {
        let rs = StreamingResampler::new(2, 48_000, 96_000).unwrap();
        let delay = rs.latency().frames_at_rate_f64(96_000).unwrap().round() as usize;
        let shared = SharedState::new();
        let mut clock = ResampleClock::new();
        let slow = PlaybackSpeed {
            speed: 0.5,
            ..PlaybackSpeed::default()
        };
        let fast = PlaybackSpeed {
            speed: 2.,
            ..PlaybackSpeed::default()
        };
        assert!(clock.push(
            &rs,
            256,
            SourceSpan {
                start: 10.,
                end: 138.,
                controls: slow,
                rate: 0.5,
                seek: 0,
            },
        ));
        assert!(clock.push(
            &rs,
            256,
            SourceSpan {
                start: 138.,
                end: 650.,
                controls: fast,
                rate: 2.,
                seek: 0,
            },
        ));
        clock.consume(&shared, delay + 128);
        assert_eq!(shared.stretch.effective(), slow);
        assert_eq!(
            shared
                .playback_clock
                .render
                .render_clock_end_frame
                .load(Ordering::Acquire),
            42
        );
        clock.consume(&shared, 512);
        assert_eq!(shared.stretch.effective(), fast);
        assert_eq!(
            shared
                .playback_clock
                .render
                .render_clock_end_frame
                .load(Ordering::Acquire),
            266
        );
        clock.reset();
        assert!(clock.push(
            &rs,
            128,
            SourceSpan {
                start: 1000.,
                end: 1128.,
                controls: crate::player::PlaybackSpeed::default(),
                rate: 1.,
                seek: 1,
            },
        ));
        clock.consume(&shared, delay + 256);
        assert_eq!(
            shared.stretch.effective(),
            fast,
            "obsolete seek must not publish"
        );
    }
}

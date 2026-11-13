//! Merge visual deadlines; quiet intervals own one wake instead of frame polling.
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Wake {
    #[default]
    Idle,
    At(f64),
    Frame,
}
impl Wake {
    pub fn during(range: Range<f64>, position: f64) -> Self {
        if position < range.start {
            Self::At(range.start)
        } else if position < range.end {
            Self::Frame
        } else {
            Self::Idle
        }
    }
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Frame, _) | (_, Self::Frame) => Self::Frame,
            (Self::At(a), Self::At(b)) => Self::At(a.min(b)),
            (Self::Idle, other) | (other, Self::Idle) => other,
        }
    }
}

/// Word intervals can overlap or arrive out of order. Merge once at shaping;
/// sampling seeks/frames then uses a binary search without scanning all words.
pub(crate) struct Timeline(Vec<Range<f64>>);
impl Timeline {
    pub fn new(ranges: impl Iterator<Item = Range<f64>>) -> Self {
        let mut ranges: Vec<_> = ranges
            // An instantaneous word still needs one boundary wake to paint its
            // completed highlight; it never needs a continuous frame interval.
            .filter(|r| r.start.is_finite() && r.end.is_finite() && r.end >= r.start)
            .collect();
        ranges.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
        let mut merged: Vec<Range<f64>> = Vec::with_capacity(ranges.len());
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        Self(merged)
    }
    pub fn wake(&self, position: f64) -> Wake {
        self.0
            .get(self.0.partition_point(|r| r.end <= position))
            .map_or(Wake::Idle, |range| Wake::during(range.clone(), position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_sleeps_between_words_and_resumes_after_backward_seek() {
        let timeline = Timeline::new([5.0..6.0, 1.0..2.0, 1.5..3.0, f64::NAN..7.0].into_iter());
        assert_eq!(timeline.wake(0.), Wake::At(1.));
        assert_eq!(timeline.wake(1.), Wake::Frame);
        assert_eq!(timeline.wake(2.5), Wake::Frame);
        assert_eq!(timeline.wake(3.), Wake::At(5.));
        assert_eq!(timeline.wake(5.), Wake::Frame);
        assert_eq!(timeline.wake(6.), Wake::Idle);
        assert_eq!(timeline.wake(1.5), Wake::Frame);
        assert_eq!(Wake::At(5.).merge(Wake::At(4.)), Wake::At(4.));
        assert_eq!(Wake::At(5.).merge(Wake::Frame), Wake::Frame);
        assert_eq!(Timeline::new(std::iter::empty()).wake(0.), Wake::Idle);
    }
    #[test]
    fn instantaneous_words_wake_once_without_starting_a_frame_loop() {
        let timeline = Timeline::new([1.0..2.0, 3.0..3.0, 5.0..6.0].into_iter());
        assert_eq!(timeline.wake(2.5), Wake::At(3.));
        assert_eq!(timeline.wake(3.), Wake::At(5.));
        assert_eq!(timeline.wake(6.), Wake::Idle);
    }
    #[test]
    fn long_line_hold_has_one_deadline_and_a_bounded_animation() {
        let range = super::super::content::scroll_range(0., 0., 10.);
        assert_eq!(Wake::during(range.clone(), 0.), Wake::At(2.4));
        assert_eq!(Wake::during(range.clone(), 2.4), Wake::Frame);
        assert_eq!(Wake::during(range, 8.), Wake::Idle);
        let range = super::super::content::scroll_range(7., 0., 10.);
        assert_eq!(Wake::during(range.clone(), 7.), Wake::At(range.start));
        assert_eq!(Wake::during(range.clone(), range.start), Wake::Frame);
        assert_eq!(Wake::during(range.clone(), range.end), Wake::Idle);
    }
}

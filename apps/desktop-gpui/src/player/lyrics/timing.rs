use crate::{lyric_content::LyricLine, lyric_timing::Wake};

#[derive(Default)]
pub(super) struct LineTimeline {
    ends: Vec<LineEnd>,
}

struct LineEnd {
    time: f64,
    latest_through_row: f64,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ActiveRows {
    pub anchor: Option<usize>,
    first: usize,
    count: usize,
    position: f64,
    next_end: f64,
}

impl LineTimeline {
    pub fn new(lines: &[LyricLine]) -> Self {
        let mut latest = f64::NEG_INFINITY;
        let ends = lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let fallback_end = lines
                    .get(index + 1)
                    .map_or(line.time + 2.0, |next| next.time);
                let main_end = line
                    .end_time
                    .filter(|end| end.is_finite() && *end > line.time)
                    .unwrap_or(fallback_end);
                let time = line
                    .background
                    .iter()
                    .filter(|part| !part.text.is_empty())
                    .map(|part| {
                        part.end_time
                            .filter(|end| end.is_finite() && *end > part.time)
                            .or_else(|| {
                                part.words
                                    .as_deref()
                                    .and_then(|words| words.last())
                                    .map(|word| word.end_time)
                                    .filter(|end| end.is_finite() && *end > part.time)
                            })
                            .unwrap_or(fallback_end)
                    })
                    .fold(main_end, f64::max);
                latest = latest.max(time);
                LineEnd {
                    time,
                    latest_through_row: latest,
                }
            })
            .collect();
        Self { ends }
    }

    pub fn end(&self, index: usize) -> f64 {
        self.ends[index].time
    }

    /// A layout group must share a common active interval. Chained overlaps
    /// alone can otherwise merge an entire song into one parallel block.
    pub fn overlap_group_end(&self, lines: &[LyricLine], first: usize) -> usize {
        let mut end = first + 1;
        let mut common_end = self.end(first);
        while end < lines.len() && lines[end].time < common_end {
            common_end = common_end.min(self.end(end));
            end += 1;
        }
        end
    }

    pub fn at(&self, lines: &[LyricLine], position: f64) -> ActiveRows {
        let started = lines.partition_point(|line| line.time <= position);
        // Rows before this boundary have all finished, including overlapping rows.
        let first = self.ends[..started].partition_point(|end| end.latest_through_row <= position);
        let (count, next_end) = self.ends[first..started]
            .iter()
            .filter(|end| end.time > position)
            .fold((0, f64::INFINITY), |(count, next), end| {
                (count + 1, next.min(end.time))
            });
        ActiveRows {
            anchor: started.checked_sub(1),
            first,
            count,
            position,
            next_end,
        }
    }
}

impl ActiveRows {
    pub fn layout_anchor(self) -> Option<usize> {
        if self.count > 0 {
            Some(self.first)
        } else {
            self.anchor
        }
    }

    pub fn contains(self, index: usize, timeline: &LineTimeline) -> bool {
        self.anchor.is_some_and(|anchor| index <= anchor)
            && index >= self.first
            && timeline.end(index) > self.position
    }

    pub fn played(self, index: usize, timeline: &LineTimeline) -> bool {
        self.anchor.is_some_and(|anchor| index < anchor) && !self.contains(index, timeline)
    }

    pub fn changed_from(self, previous: Self) -> bool {
        // With the same last-started row, only end boundaries can change membership.
        self.anchor != previous.anchor || self.count != previous.count
    }

    pub fn wake(self, lines: &[LyricLine], end: f64, playing: bool) -> Wake {
        if !playing || self.position >= end {
            return Wake::Idle;
        }
        let started = self.anchor.map_or(0, |anchor| anchor + 1);
        let next_start = lines.get(started).map_or(f64::INFINITY, |line| line.time);
        let next = next_start.min(self.next_end);
        if next < end {
            Wake::At(next)
        } else {
            Wake::Idle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_groups_require_a_common_interval_instead_of_transitive_overlap() {
        let lines: Vec<_> = (0..60)
            .map(|i| LyricLine {
                time: i as f64 * 2.,
                end_time: Some(i as f64 * 2. + 3.),
                text: String::new(),
                translated: None,
                roman: None,
                words: vec![],
                speaker: Some((i % 3) as u8),
                background: vec![],
            })
            .collect();
        let timeline = LineTimeline::new(&lines);
        for first in (0..60).step_by(2) {
            assert_eq!(timeline.overlap_group_end(&lines, first), first + 2);
        }
        let mut simultaneous = lines[..3].to_vec();
        for line in &mut simultaneous {
            line.time = 0.;
        }
        assert_eq!(
            LineTimeline::new(&simultaneous).overlap_group_end(&simultaneous, 0),
            3
        );
        let mut touching = lines[..2].to_vec();
        touching[0].end_time = Some(2.);
        assert_eq!(
            LineTimeline::new(&touching).overlap_group_end(&touching, 0),
            1
        );
    }

    #[test]
    fn background_vocal_end_extends_its_parent_row_lifetime() {
        let lines = [
            LyricLine {
                time: 1.,
                end_time: Some(2.),
                text: "lead".into(),
                translated: None,
                roman: None,
                words: Vec::new(),
                speaker: Some(0),
                background: vec![sumi_application::application::lyrics::LyricSubline {
                    time: 2.,
                    end_time: Some(5.),
                    text: "harmony".into(),
                    speaker: Some(1),
                    words: None,
                }],
            },
            LyricLine {
                time: 3.,
                end_time: Some(4.),
                text: "next voice".into(),
                translated: None,
                roman: None,
                words: Vec::new(),
                speaker: Some(1),
                background: Vec::new(),
            },
        ];
        let timeline = LineTimeline::new(&lines);
        assert_eq!(timeline.end(0), 5.);
        assert!(timeline.at(&lines, 3.5).contains(0, &timeline));
    }

    #[test]
    fn overlapping_singers_remain_active_until_their_own_end() {
        let lines = [(1., 4.), (2., 6.)].map(|(time, end)| LyricLine {
            time,
            end_time: Some(end),
            text: String::new(),
            translated: None,
            roman: None,
            words: Vec::new(),
            speaker: None,
            background: Vec::new(),
        });
        let timeline = LineTimeline::new(&lines);
        let duet = timeline.at(&lines, 2.);
        assert_eq!(duet.anchor, Some(1));
        assert_eq!(duet.layout_anchor(), Some(0));
        assert!(duet.contains(0, &timeline) && duet.contains(1, &timeline));
        assert!(!duet.played(0, &timeline));
        assert_eq!(duet.wake(&lines, 8., true), Wake::At(4.));

        let solo = timeline.at(&lines, 4.);
        assert!(solo.changed_from(duet));
        assert_eq!(solo.layout_anchor(), Some(1));
        assert!(solo.played(0, &timeline));
        assert!(solo.contains(1, &timeline));
        assert_eq!(solo.wake(&lines, 8., true), Wake::At(6.));
        assert!(timeline.at(&lines, 3.).changed_from(solo));
        assert!(!timeline.at(&lines, 6.).contains(1, &timeline));
    }
}

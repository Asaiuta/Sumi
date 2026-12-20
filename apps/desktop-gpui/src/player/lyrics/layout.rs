use super::super::{
    lyric_motion::Row,
    lyric_text::{self, MAIN_LINE_HEIGHT, MAX_DISPLAY_BYTES, SECONDARY_LINE_HEIGHT, WrapPlan},
};
use super::timing::LineTimeline;
use crate::{
    lyric_content::{self, LyricLine, Word},
    preferences::LyricStyle,
};
use gpui_kit::Window;
use std::collections::HashMap;
use sumi_application::application::lyrics::{LyricSubline, MAX_LYRIC_AGENTS};

pub(super) type WrapPlans = HashMap<(usize, usize), WrapPlan>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SpeakerLayout {
    pub count: usize,
    lanes: [u8; MAX_LYRIC_AGENTS as usize],
}

impl Default for SpeakerLayout {
    fn default() -> Self {
        Self {
            count: 1,
            lanes: [0; MAX_LYRIC_AGENTS as usize],
        }
    }
}

impl SpeakerLayout {
    pub fn lane(self, speaker: Option<u8>) -> usize {
        speaker
            .map(|speaker| self.lanes[usize::from(speaker).min(self.lanes.len() - 1)] as usize)
            .unwrap_or(0)
    }

    pub fn vertical_lane(self, speaker: Option<u8>) -> usize {
        if self.count > 2 {
            self.lane(speaker)
        } else {
            0
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum RowText<'a> {
    Main(&'a LyricLine),
    Background(&'a LyricSubline, Option<u8>),
    Auxiliary(&'a str, Option<u8>),
}

impl RowText<'_> {
    pub(super) fn opacity(self, row: f32, inactive: f32, active_karaoke: bool) -> f32 {
        match self {
            Self::Main(_) if active_karaoke => 1.,
            Self::Main(_) => row,
            Self::Background(..) => row * inactive,
            // Translation and line romanization have their own opacity.
            Self::Auxiliary(..) => inactive,
        }
    }

    fn section(self, background_always_below: bool, parallel_speakers: bool) -> u8 {
        if !background_always_below || !parallel_speakers {
            return 0;
        }
        match self {
            Self::Background(_, _) => 1,
            Self::Main(_) | Self::Auxiliary(_, _) => 0,
        }
    }
}

impl<'a> RowText<'a> {
    pub fn text(self) -> &'a str {
        match self {
            Self::Main(line) => &line.text,
            Self::Background(line, _) => &line.text,
            Self::Auxiliary(text, _) => text,
        }
    }

    pub fn speaker(self) -> Option<u8> {
        match self {
            Self::Main(line) => line.speaker,
            Self::Background(_, speaker) | Self::Auxiliary(_, speaker) => speaker,
        }
    }

    pub fn start(self) -> f64 {
        match self {
            Self::Main(line) => line.words.first().map_or(line.time, |word| word.start_time),
            Self::Background(line, _) => line
                .words
                .as_deref()
                .and_then(|words| words.first())
                .map_or(line.time, |word| word.start_time),
            Self::Auxiliary(_, _) => f64::NEG_INFINITY,
        }
    }

    fn words(self) -> &'a [Word] {
        match self {
            Self::Main(line) => &line.words,
            Self::Background(line, _) => line.words.as_deref().unwrap_or(&[]),
            Self::Auxiliary(_, _) => &[],
        }
    }

    pub fn metrics(self, main_size: f32, secondary_size: f32) -> (f32, f32) {
        match self {
            Self::Main(_) => (main_size, MAIN_LINE_HEIGHT),
            _ => (secondary_size, SECONDARY_LINE_HEIGHT),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PartLayout {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

struct PendingPart {
    line: usize,
    part: usize,
    section: u8,
    lane: usize,
    background_below: bool,
    start: f64,
    height: f32,
    layout: PartLayout,
}

fn assign_part_positions(
    pending: &mut [PendingPart],
    group_top: f32,
    lane_count: usize,
    parallel_speakers: bool,
    gap: f32,
) -> f32 {
    pending.sort_by(|left, right| {
        if parallel_speakers {
            left.section
                .cmp(&right.section)
                .then_with(|| left.lane.cmp(&right.lane))
                .then_with(|| left.start.total_cmp(&right.start))
                .then_with(|| left.line.cmp(&right.line))
                .then_with(|| left.part.cmp(&right.part))
        } else {
            left.line
                .cmp(&right.line)
                .then_with(|| left.part.cmp(&right.part))
        }
    });
    let mut lane_tops = [group_top; MAX_LYRIC_AGENTS as usize];
    let mut section = None;
    for position in 0..pending.len() {
        if section != Some(pending[position].section) {
            if section.is_some() {
                let section_bottom = lane_tops[..lane_count]
                    .iter()
                    .copied()
                    .max_by(f32::total_cmp)
                    .unwrap_or(group_top);
                lane_tops.fill(section_bottom);
            }
            section = Some(pending[position].section);
        }
        let lane = pending[position].lane;
        let line = pending[position].line;
        let background_offset = if pending[position].background_below {
            gap * 0.375
        } else {
            0.
        };
        pending[position].layout.top = lane_tops[lane] + background_offset;
        lane_tops[lane] += pending[position].height;
        let same_line_next = pending
            .get(position + 1)
            .is_some_and(|next| next.lane == lane && next.line == line);
        if !same_line_next {
            lane_tops[lane] += gap;
        }
        pending[position].layout.height = pending[position].height;
    }
    lane_tops[..lane_count]
        .iter()
        .copied()
        .max_by(f32::total_cmp)
        .unwrap_or(group_top)
}

pub(super) struct RowTextIter<'a> {
    line: &'a LyricLine,
    style: LyricStyle,
    main_start: f64,
    background_index: usize,
    auxiliary_index: usize,
    phase: u8,
}

impl<'a> RowTextIter<'a> {
    fn next_background(&mut self, before_main: Option<bool>) -> Option<RowText<'a>> {
        while let Some(part) = self.line.background.get(self.background_index) {
            self.background_index += 1;
            if part.text.is_empty() {
                continue;
            }
            let starts_before_main = part
                .words
                .as_deref()
                .and_then(|words| words.first())
                .map_or(part.time, |word| word.start_time)
                < self.main_start;
            if before_main.is_none_or(|before| before == starts_before_main) {
                return Some(RowText::Background(
                    part,
                    part.speaker.or(self.line.speaker),
                ));
            }
        }
        None
    }

    fn next_auxiliary(&mut self) -> Option<RowText<'a>> {
        let next = lyric_content::auxiliary_lines(
            self.line,
            self.style.translation,
            self.style.romanization,
        )
        .nth(self.auxiliary_index);
        if let Some((_, text)) = next {
            self.auxiliary_index += 1;
            Some(RowText::Auxiliary(text, self.line.speaker))
        } else {
            None
        }
    }
}

impl<'a> Iterator for RowTextIter<'a> {
    type Item = RowText<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match (self.style.background_always_below, self.phase) {
                (false, 0) => {
                    if let Some(part) = self.next_background(Some(true)) {
                        return Some(part);
                    }
                    self.background_index = 0;
                    self.phase = 1;
                }
                (false, 1) => {
                    self.phase = 2;
                    if self.line.text.trim().is_empty() && !self.line.background.is_empty() {
                        continue;
                    }
                    return Some(RowText::Main(self.line));
                }
                (false, 2) => {
                    if let Some(part) = self.next_background(Some(false)) {
                        return Some(part);
                    }
                    self.phase = 3;
                }
                (false, 3) => {
                    if let Some(part) = self.next_auxiliary() {
                        return Some(part);
                    }
                    self.phase = 4;
                }
                (true, 0) => {
                    self.phase = 1;
                    if self.line.text.trim().is_empty() && !self.line.background.is_empty() {
                        continue;
                    }
                    return Some(RowText::Main(self.line));
                }
                (true, 1) => {
                    if let Some(part) = self.next_auxiliary() {
                        return Some(part);
                    }
                    self.phase = 2;
                }
                (true, 2) => {
                    if let Some(part) = self.next_background(None) {
                        return Some(part);
                    }
                    self.phase = 3;
                }
                _ => return None,
            }
        }
    }
}

pub(super) fn row_text(line: &LyricLine, style: LyricStyle) -> RowTextIter<'_> {
    RowTextIter {
        line,
        style,
        main_start: line.words.first().map_or(line.time, |word| word.start_time),
        background_index: 0,
        auxiliary_index: 0,
        phase: 0,
    }
}

pub(super) fn speakers(lines: &[LyricLine]) -> SpeakerLayout {
    let mut present = [false; MAX_LYRIC_AGENTS as usize];
    for speaker in lines
        .iter()
        .flat_map(|line| {
            std::iter::once(line.speaker).chain(line.background.iter().map(|part| part.speaker))
        })
        .flatten()
    {
        present[usize::from(speaker).min(present.len() - 1)] = true;
    }
    let mut layout = SpeakerLayout::default();
    let mut next = 0u8;
    for (speaker, exists) in present.into_iter().enumerate() {
        if exists {
            layout.lanes[speaker] = next;
            next = next.saturating_add(1);
        }
    }
    layout.count = usize::from(next).max(1);
    layout
}

pub(super) fn lane(speaker: Option<u8>, speakers: SpeakerLayout, width: f32) -> (f32, f32) {
    if speaker.is_some() && speakers.count > 2 {
        let lane_width = width / speakers.count as f32;
        (lane_width * speakers.lane(speaker) as f32, lane_width)
    } else {
        (0., width)
    }
}

pub(super) fn measure_rows(
    lines: &[LyricLine],
    timeline: &LineTimeline,
    frame: &super::Frame<'_>,
    speakers: SpeakerLayout,
    window: &Window,
) -> (Vec<Row>, WrapPlans, Vec<Vec<PartLayout>>) {
    let mut wraps = WrapPlans::new();
    let mut rows = vec![Row::default(); lines.len()];
    let mut parts = Vec::with_capacity(lines.len());
    for line in lines {
        parts.push(vec![
            PartLayout::default();
            row_text(line, frame.style).count()
        ]);
    }

    let parallel_speakers = speakers.count > 2;
    let lane_count = if parallel_speakers { speakers.count } else { 1 };
    let mut group = 0usize;
    let mut group_top = 0f32;
    let mut first = 0usize;
    while first < lines.len() {
        let end = if speakers.count > 1 {
            timeline.overlap_group_end(lines, first)
        } else {
            first + 1
        };

        let mut pending = Vec::new();
        for index in first..end {
            for (part_index, part) in row_text(&lines[index], frame.style).enumerate() {
                let (size, line_height) = part.metrics(frame.font_size, frame.secondary_size);
                let (left, width) = lane(part.speaker(), speakers, frame.text_width);
                let (content_width, height, plan, visual_rows) = lyric_text::measure(
                    part.text(),
                    &frame.fonts,
                    size,
                    width,
                    frame.style.balanced_wrap,
                    line_height,
                    window,
                );
                if !plan.is_empty() {
                    wraps.insert((index, part_index), plan);
                }
                let (ruby, roman) = if part.text().len() <= MAX_DISPLAY_BYTES {
                    lyric_text::annotation_extra(
                        part.words(),
                        size,
                        frame.style.show_ruby,
                        frame.style.show_word_romanization,
                    )
                } else {
                    (0., 0.)
                };
                let part_height = (height + (ruby + roman) * visual_rows as f32).round();
                let start = if matches!(part, RowText::Auxiliary(_, _)) {
                    lines[index].time
                } else {
                    part.start()
                };
                pending.push(PendingPart {
                    line: index,
                    part: part_index,
                    section: part.section(frame.style.background_always_below, parallel_speakers),
                    lane: speakers
                        .vertical_lane(part.speaker())
                        .min(MAX_LYRIC_AGENTS as usize - 1),
                    background_below: frame.style.background_always_below
                        && matches!(part, RowText::Background(_, _)),
                    start,
                    height: part_height,
                    layout: PartLayout {
                        left,
                        top: 0.,
                        width,
                        height: part_height,
                    },
                });
                rows[index].width = rows[index].width.max(content_width);
                rows[index].group = if parallel_speakers { group } else { index };
            }
        }
        let group_bottom = assign_part_positions(
            &mut pending,
            group_top,
            lane_count,
            parallel_speakers,
            frame.font_size * 0.8,
        );
        for placed in pending {
            parts[placed.line][placed.part] = placed.layout;
        }
        for index in first..end {
            let main_top = parts[index].first().map_or(group_top, |part| part.top);
            let top = parts[index]
                .iter()
                .map(|part| part.top)
                .min_by(f32::total_cmp)
                .unwrap_or(main_top);
            let bottom = parts[index]
                .iter()
                .map(|part| part.top + part.height)
                .max_by(f32::total_cmp)
                .unwrap_or(main_top);
            let mut anchor_top = f32::INFINITY;
            let mut anchor_bottom = f32::NEG_INFINITY;
            for (part_index, part) in row_text(&lines[index], frame.style).enumerate() {
                if matches!(part, RowText::Background(_, _)) {
                    continue;
                }
                if let Some(layout) = parts[index].get(part_index) {
                    anchor_top = anchor_top.min(layout.top);
                    anchor_bottom = anchor_bottom.max(layout.top + layout.height);
                }
            }
            rows[index].top = top;
            rows[index].height = (bottom - top).max(1.);
            if anchor_top.is_finite() && anchor_bottom.is_finite() {
                rows[index].anchor_top = anchor_top;
                rows[index].anchor_height = (anchor_bottom - anchor_top).max(1.);
            } else {
                rows[index].anchor_top = top;
                rows[index].anchor_height = rows[index].height;
            }
        }
        group_top = group_bottom;
        first = end;
        group += 1;
    }
    (rows, wraps, parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auxiliary_opacity_is_independent_of_row_motion() {
        for row in [0.2, 0.5, 1.] {
            let part = RowText::Auxiliary("translation or romanization", None);
            assert_eq!(part.opacity(row, 0.2, false), 0.2);
            assert_eq!(part.opacity(row, 0.38, true), 0.38);
        }
    }

    #[test]
    fn background_vocals_and_translation_share_ordered_part_lanes() {
        let subline = |time, text: &str, speaker| LyricSubline {
            time,
            end_time: Some(time + 0.5),
            text: text.into(),
            speaker,
            words: None,
        };
        let line = LyricLine {
            time: 2.,
            end_time: Some(4.),
            text: "Main".into(),
            translated: Some("A longer translation".into()),
            roman: None,
            words: Vec::new(),
            speaker: Some(1),
            background: vec![
                subline(3., "Late harmony", Some(0)),
                subline(1., "Early harmony", Some(0)),
            ],
        };
        let texts = |style| {
            row_text(&line, style)
                .map(|part| (part.text(), part.speaker()))
                .collect::<Vec<_>>()
        };
        let style = LyricStyle {
            translation: true,
            background_always_below: false,
            ..Default::default()
        };
        assert_eq!(
            texts(style),
            [
                ("Early harmony", Some(0)),
                ("Main", Some(1)),
                ("Late harmony", Some(0)),
                ("A longer translation", Some(1)),
            ]
        );
        assert_eq!(
            texts(LyricStyle {
                background_always_below: true,
                ..style
            }),
            [
                ("Main", Some(1)),
                ("A longer translation", Some(1)),
                ("Late harmony", Some(0)),
                ("Early harmony", Some(0)),
            ],
        );
        let mapped = speakers(&[line]);
        assert_eq!(mapped.count, 2);
        assert_eq!(lane(Some(1), mapped, 400.), (0., 400.));
        assert_eq!(lane(Some(0), mapped, 400.), (0., 400.));
        assert_eq!(mapped.vertical_lane(Some(1)), 0);
    }

    #[test]
    fn background_always_below_stacks_after_vocal_and_auxiliary_parts() {
        let pending = |line, part, section, lane, height| PendingPart {
            line,
            part,
            section,
            lane,
            background_below: false,
            start: 0.,
            height,
            layout: PartLayout::default(),
        };
        let mut parts = vec![
            pending(0, 0, 0, 1, 20.),
            pending(1, 0, 0, 0, 24.),
            pending(0, 1, 1, 0, 8.),
            pending(0, 2, 0, 0, 10.),
        ];
        assign_part_positions(&mut parts, 5., 2, true, 4.);
        let top = |line, part| {
            parts
                .iter()
                .find(|item| item.line == line && item.part == part)
                .unwrap()
                .layout
                .top
        };
        assert_eq!(top(0, 0), 5.);
        assert_eq!(top(1, 0), 19.);
        assert_eq!(top(0, 2), 5.);
        assert_eq!(top(0, 1), 47.);
    }

    #[test]
    fn lowered_background_uses_interline_gap_without_shifting_the_next_singer() {
        let pending = |line, part, background_below, height| PendingPart {
            line,
            part,
            section: 0,
            lane: 0,
            background_below,
            start: 0.,
            height,
            layout: PartLayout::default(),
        };
        let mut parts = vec![
            pending(0, 0, false, 30.),
            pending(0, 1, true, 12.),
            pending(1, 0, false, 24.),
        ];
        let bottom = assign_part_positions(&mut parts, 0., 1, false, 32.);
        let top = |line, part| {
            parts
                .iter()
                .find(|item| item.line == line && item.part == part)
                .unwrap()
                .layout
                .top
        };
        assert_eq!(top(0, 0), 0.);
        assert_eq!(top(0, 1), 30. + 12.);
        assert_eq!(top(1, 0), 30. + 12. + 32.);
        assert_eq!(bottom, top(1, 0) + 24. + 32.);
    }

    #[test]
    fn two_singer_duet_rows_stack_the_lead_background_before_the_duet() {
        let pending = |line, part, start, height| PendingPart {
            line,
            part,
            section: 0,
            lane: 0,
            background_below: false,
            start,
            height,
            layout: PartLayout::default(),
        };
        let mut parts = vec![
            pending(0, 0, 2.3, 20.),
            pending(0, 1, 2.3, 10.),
            pending(0, 2, 3.0, 8.),
            pending(1, 0, 2.8, 22.),
        ];
        assign_part_positions(&mut parts, 5., 1, false, 4.);
        let top = |line, part| {
            parts
                .iter()
                .find(|item| item.line == line && item.part == part)
                .unwrap()
                .layout
                .top
        };
        assert_eq!(top(0, 0), 5.);
        assert_eq!(top(0, 1), 25.);
        assert_eq!(top(0, 2), 35.);
        assert_eq!(top(1, 0), 47.);
    }

    #[test]
    fn fully_parenthetical_background_line_does_not_emit_an_empty_main_row() {
        let line = LyricLine {
            time: 1.,
            end_time: Some(5.),
            text: String::new(),
            translated: None,
            roman: None,
            words: Vec::new(),
            speaker: None,
            background: vec![LyricSubline {
                time: 1.,
                end_time: Some(5.),
                text: "echo".into(),
                speaker: None,
                words: None,
            }],
        };
        let parts = row_text(&line, LyricStyle::default())
            .map(RowText::text)
            .collect::<Vec<_>>();
        assert_eq!(parts, ["echo"]);
    }

    #[test]
    fn two_singers_use_reference_alignment_while_three_singers_get_parallel_lanes() {
        let make_line = |speaker| LyricLine {
            time: 0.,
            end_time: Some(2.),
            text: "voice".into(),
            translated: None,
            roman: None,
            words: Vec::new(),
            speaker: Some(speaker),
            background: Vec::new(),
        };
        let two = speakers(&[make_line(2), make_line(7)]);
        assert_eq!(two.count, 2);
        assert_eq!(lane(Some(2), two, 600.), (0., 600.));
        assert_eq!(lane(Some(7), two, 600.), (0., 600.));
        assert_eq!(two.vertical_lane(Some(2)), 0);
        assert_eq!(two.vertical_lane(Some(7)), 0);

        let three = speakers(&[make_line(1), make_line(4), make_line(7)]);
        assert_eq!(three.count, 3);
        assert_eq!(lane(Some(1), three, 600.), (0., 200.));
        assert_eq!(lane(Some(4), three, 600.), (200., 200.));
        assert_eq!(lane(Some(7), three, 600.), (400., 200.));
        assert_eq!(three.vertical_lane(Some(7)), 2);
    }
}

//! Shape static and timed lyrics through one paragraph path. Timed words use
//! native glyphs with a device-pixel alpha ramp; no duplicated dim/bright layer.
use crate::lyric_timing::{Timeline, Wake};
use crate::theme::tokens;
use crate::{
    controls::tint,
    lyric_content::{LyricLine, Word},
};
use gpui_kit::*;
use std::{borrow::Cow, ops::Range, rc::Rc, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

pub(super) const MAIN_LINE_HEIGHT: f32 = 1.25;
pub(super) const SECONDARY_LINE_HEIGHT: f32 = 1.5;
pub(super) const MAX_DISPLAY_BYTES: usize = 4096;
const MAX_WRAP_POINTS: usize = 256;
const MAX_WRAP_ROWS: usize = 8;
const MAX_WRAP_CHECKS: usize = 32_768;

#[derive(Clone, Copy)]
pub(super) struct TextStyle<'a> {
    pub fonts: &'a crate::preferences::fonts::LyricFonts,
    pub width: f32,
    pub size: f32,
    pub weight: f32,
    pub ink: u32,
    pub opacity: f32,
    pub inactive: f32,
    pub alignment: crate::preferences::LyricAlignment,
    pub fade_width: f32,
    pub wrap: &'a [(usize, Box<[WrapBoundary]>)],
    pub word_highlight: bool,
    pub float_animation: bool,
    pub emphasize_effect: bool,
    pub show_ruby: bool,
    pub show_word_romanization: bool,
    pub reduced_motion: bool,
}
impl TextStyle<'_> {
    fn align(self) -> TextAlign {
        match self.alignment {
            crate::preferences::LyricAlignment::Auto | crate::preferences::LyricAlignment::Left => {
                TextAlign::Left
            }
            crate::preferences::LyricAlignment::Center => TextAlign::Center,
            crate::preferences::LyricAlignment::Right => TextAlign::Right,
        }
    }
}

#[derive(Clone, Copy)]
struct Timing {
    start: f64,
    end: f64,
}
impl Timing {
    fn progress(self, position: f64) -> f32 {
        if position >= self.end {
            1.
        } else if position <= self.start {
            0.
        } else {
            ((position - self.start) / (self.end - self.start).max(0.001)) as f32
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct TimedText<'a> {
    pub text: &'a str,
    pub time: f64,
    pub end_time: Option<f64>,
    pub words: &'a [Word],
}
impl<'a> From<&'a LyricLine> for TimedText<'a> {
    fn from(line: &'a LyricLine) -> Self {
        Self {
            text: &line.text,
            time: line.time,
            end_time: line.end_time,
            words: &line.words,
        }
    }
}
impl<'a> TimedText<'a> {
    pub fn from_subline(subline: &'a sumi_application::application::lyrics::LyricSubline) -> Self {
        Self {
            text: &subline.text,
            time: subline.time,
            end_time: subline.end_time,
            words: subline.words.as_deref().unwrap_or(&[]),
        }
    }
}

fn ruby_annotation_style(size: f32) -> (f32, f32) {
    // Match lyric-dom's `rt { font-size: .5em; line-height: 1em }` ruby treatment.
    (size * 0.5, -size)
}

fn word_ranges(line: TimedText<'_>) -> Vec<(Range<usize>, Timing)> {
    let mut offset = 0;
    line.words
        .iter()
        .filter_map(|word| {
            let start = offset;
            offset += word.text.len();
            let preroll = 0.08_f64.min((word.end_time - word.start_time).abs() * 0.3);
            (start != offset).then_some((
                start..offset,
                Timing {
                    start: word
                        .start_time
                        .min(line.time.max(word.start_time - preroll)),
                    end: word.end_time,
                },
            ))
        })
        .collect()
}

fn display_text(text: &str) -> Cow<'_, str> {
    if text.len() <= MAX_DISPLAY_BYTES {
        return Cow::Borrowed(text);
    }
    let prefix = &text[..text.floor_char_boundary(MAX_DISPLAY_BYTES - '…'.len_utf8())];
    // Drop the final cluster in the prefix because it may continue beyond the byte limit.
    let end = prefix
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i);
    let mut preview = String::with_capacity(end + '…'.len_utf8());
    preview.push_str(&prefix[..end]);
    preview.push('…');
    Cow::Owned(preview)
}

fn boundary_x(line: &WrappedLine, boundary: WrapBoundary) -> Pixels {
    line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
        .position
        .x
}

fn is_rtl(ch: char) -> bool {
    matches!(ch as u32, 0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff)
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x2e80..=0xa4cf | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xffef | 0x20000..=0x323af)
}

fn is_opening_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '(' | '['
            | '{'
            | '\u{2018}'
            | '\u{201c}'
            | '\u{3008}'
            | '\u{300a}'
            | '\u{300c}'
            | '\u{300e}'
            | '\u{3010}'
            | '\u{3014}'
            | '\u{3016}'
            | '\u{3018}'
            | '\u{301a}'
    )
}

fn is_closing_punctuation(ch: char) -> bool {
    matches!(
        ch,
        ')' | ']'
            | '}'
            | ','
            | '.'
            | ':'
            | ';'
            | '!'
            | '?'
            | '\u{2019}'
            | '\u{201d}'
            | '\u{3001}'
            | '\u{3002}'
            | '\u{3009}'
            | '\u{300b}'
            | '\u{300d}'
            | '\u{300f}'
            | '\u{3011}'
            | '\u{3015}'
            | '\u{3017}'
            | '\u{3019}'
            | '\u{301b}'
            | '\u{ff01}'
            | '\u{ff0c}'
            | '\u{ff0e}'
            | '\u{ff1a}'
            | '\u{ff1b}'
            | '\u{ff1f}'
            | '\u{ff09}'
            | '\u{ff3d}'
            | '\u{ff5d}'
    )
}

fn break_opportunities(text: &str) -> impl Iterator<Item = usize> + '_ {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        while let Some((_, ch)) = chars.next() {
            let &(byte, next) = chars.peek()?;
            if (ch.is_whitespace() && !next.is_whitespace())
                || (!ch.is_whitespace()
                    && !is_opening_punctuation(ch)
                    && !is_closing_punctuation(next)
                    && (is_cjk(ch)
                        || is_cjk(next)
                        || matches!(
                            ch,
                            '-' | '\u{2010}'
                                | '\u{2013}'
                                | '\u{2014}'
                                | '/'
                                | ','
                                | ';'
                                | ':'
                                | '!'
                                | '?'
                        )))
            {
                return Some(byte);
            }
        }
        None
    })
}

fn balanced_indices(
    points: &[f32],
    max_width: f32,
    line_count: usize,
) -> Option<[u8; MAX_WRAP_ROWS - 1]> {
    let last = points.len().checked_sub(1)?;
    if !(2..=MAX_WRAP_ROWS).contains(&line_count)
        || line_count > last
        || points.len() > MAX_WRAP_POINTS
        || !max_width.is_finite()
        || max_width <= 0.
    {
        return None;
    }

    // Only the previous row of costs is read. One byte per predecessor is enough
    // to reconstruct the result under the point limit.
    let mut costs = [f32::INFINITY; MAX_WRAP_POINTS];
    let mut next_costs = costs;
    let mut previous = [[0u8; MAX_WRAP_POINTS]; MAX_WRAP_ROWS];
    let mut checks = 0;
    costs[0] = 0.;

    for (row, predecessors) in previous.iter_mut().take(line_count).enumerate() {
        let lines = row + 1;
        next_costs[..points.len()].fill(f32::INFINITY);
        for end in lines..=last {
            for start in (row..end).rev() {
                checks += 1;
                if checks > MAX_WRAP_CHECKS {
                    return None;
                }
                let width = points[end] - points[start];
                if width > max_width + 0.5 {
                    break;
                }
                let slack = (max_width - width).max(0.);
                let cost = costs[start] + slack * slack;
                if cost < next_costs[end] {
                    next_costs[end] = cost;
                    predecessors[end] = start as u8;
                }
            }
        }
        std::mem::swap(&mut costs, &mut next_costs);
    }

    if !costs[last].is_finite() {
        return None;
    }
    let mut selected = [0; MAX_WRAP_ROWS - 1];
    let mut end = last;
    for row in (1..line_count).rev() {
        let start = previous[row][end];
        selected[row - 1] = start;
        end = usize::from(start);
    }
    Some(selected)
}

fn balanced_breaks(line: &WrappedLine, width: f32) -> Option<Box<[WrapBoundary]>> {
    let wrap_count = line.wrap_boundaries.len();
    if wrap_count == 0 || wrap_count >= MAX_WRAP_ROWS || line.text.chars().any(is_rtl) {
        return None;
    }
    let layout = &line.unwrapped_layout;
    let mut points = [0.; MAX_WRAP_POINTS];
    let mut boundaries = [WrapBoundary {
        run_ix: 0,
        glyph_ix: 0,
    }; MAX_WRAP_POINTS];
    let mut count = 1;
    let mut candidates = break_opportunities(line.text.as_ref()).peekable();
    let mut previous = (0, f32::NEG_INFINITY);
    let end_x = f32::from(layout.width);

    // Both iterators are ordered by UTF-8 byte index. Only accept complete
    // shaped clusters, preserving the previous break policy for ligatures.
    for (run_ix, run) in layout.runs.iter().enumerate() {
        for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
            let x = f32::from(glyph.position.x);
            if previous.0 > glyph.index || previous.1 > x + 0.01 {
                return None;
            }
            previous = (glyph.index, x);
            while candidates.next_if(|byte| *byte < glyph.index).is_some() {}
            if candidates.next_if_eq(&glyph.index).is_some()
                && x > points[count - 1] + 0.01
                && x < end_x - 0.01
            {
                if count == MAX_WRAP_POINTS - 1 {
                    return None;
                }
                points[count] = x;
                boundaries[count] = WrapBoundary { run_ix, glyph_ix };
                count += 1;
            }
        }
    }

    points[count] = end_x;
    let selected = balanced_indices(&points[..=count], width, wrap_count + 1)?;
    let breaks = selected[..wrap_count]
        .iter()
        .map(|&index| boundaries[usize::from(index)]);
    (!breaks.clone().eq(line.wrap_boundaries.iter().copied())).then(|| breaks.collect())
}

fn line_widths<'a>(
    line: &'a WrappedLine,
    breaks: &'a [WrapBoundary],
) -> impl Iterator<Item = f32> + 'a {
    breaks
        .iter()
        .map(|&boundary| f32::from(boundary_x(line, boundary)))
        .chain([f32::from(line.unwrapped_layout.width)])
        .scan(0., |previous, x| {
            let width = (x - *previous).max(0.);
            *previous = x;
            Some(width)
        })
}

/// Only paragraphs whose balanced breaks differ from GPUI's defaults need a plan.
pub(super) type WrapPlan = Vec<(usize, Box<[WrapBoundary]>)>;

pub(super) fn measure(
    text: &str,
    fonts: &crate::preferences::fonts::LyricFonts,
    size: f32,
    width: f32,
    balanced: bool,
    line_height: f32,
    window: &Window,
) -> (f32, f32, WrapPlan, usize) {
    let preview = display_text(text);
    let Ok(paragraphs) = crate::typography::paragraphs(
        &preview,
        fonts,
        px(size),
        rgb(tokens::WHITE).into(),
        px(width),
        window,
    ) else {
        return (width, size * line_height, Vec::new(), 1);
    };
    let mut content_width: f32 = 0.;
    let mut height = 0.;
    let mut plan = Vec::new();
    let mut row_count = 0;
    for (index, paragraph) in paragraphs.iter().enumerate() {
        let balanced_breaks = if balanced && matches!(preview, Cow::Borrowed(_)) {
            balanced_breaks(paragraph, width)
        } else {
            None
        };
        let breaks = balanced_breaks
            .as_deref()
            .unwrap_or(&paragraph.wrap_boundaries);
        row_count += breaks.len() + 1;
        content_width = content_width.max(line_widths(paragraph, breaks).fold(0., f32::max));
        height += f32::from(paragraph.size(px(size * line_height)).height);
        if let Some(breaks) = balanced_breaks {
            plan.push((index, breaks));
        }
    }
    (
        content_width.ceil().min(width),
        height,
        plan,
        row_count.max(1),
    )
}

pub(super) fn annotation_extra(
    words: &[crate::lyric_content::Word],
    size: f32,
    show_ruby: bool,
    show_word_romanization: bool,
) -> (f32, f32) {
    let ruby = if show_ruby
        && words
            .iter()
            .any(|word| word.ruby.as_deref().is_some_and(|text| !text.is_empty()))
    {
        ruby_annotation_style(size).0
    } else {
        0.
    };
    let romanization = if show_word_romanization
        && words
            .iter()
            .any(|word| word.roman.as_deref().is_some_and(|text| !text.is_empty()))
    {
        size * 0.55
    } else {
        0.
    };
    (ruby, romanization)
}

fn shape_for_draw(
    text: &str,
    style: TextStyle,
    color: Hsla,
    window: &Window,
) -> anyhow::Result<Vec<WrappedLine>> {
    let mut paragraphs = crate::typography::paragraphs(
        &display_text(text),
        style.fonts,
        px(style.size),
        color,
        px(style.width),
        window,
    )?;
    for (index, boundaries) in style.wrap {
        let line = &mut paragraphs[*index];
        **line = Arc::new(WrappedLineLayout {
            unwrapped_layout: line.unwrapped_layout.clone(),
            wrap_boundaries: boundaries.iter().copied().collect(),
            wrap_width: line.wrap_width,
        });
    }
    Ok(paragraphs)
}

fn word_float_offset(progress: f32, size: f32, enabled: bool) -> f32 {
    if !enabled || !progress.is_finite() {
        return 0.;
    }
    -(progress.clamp(0., 1.) * std::f32::consts::PI).sin() * (size * 0.1).min(6.)
}

// Preserve GPUI's first-in-visual-order x_for_index semantics, including RTL
// and repeated ligature indices. Only increasing prefix maxima can be answers.
fn index_positions(glyphs: impl Iterator<Item = (usize, f32)>) -> Vec<(usize, f32)> {
    let mut entries = Vec::new();
    for (index, x) in glyphs {
        if entries.last().is_none_or(|&(last, _)| index > last) {
            entries.push((index, x));
        }
    }
    entries
}
fn x_for_index(entries: &[(usize, f32)], index: usize, width: f32) -> f32 {
    entries
        .get(entries.partition_point(|&(i, _)| i < index))
        .map_or(width, |&(_, x)| x)
}
fn word_for_index(words: &[WordMask], index: usize) -> Option<usize> {
    let word = words.partition_point(|w| w.bytes.end <= index);
    words
        .get(word)
        .filter(|w| w.bytes.contains(&index))
        .map(|_| word)
}

// One active-line entry, owned by Layout (and reset on lyric/style replacement).
// Color, opacity, fade and clock are deliberately absent from the geometry key.
type GeometryKey = (
    usize,
    f32,
    f32,
    f32,
    crate::preferences::LyricAlignment,
    Option<f64>,
    bool,
    bool,
    f32,
);
#[derive(Default)]
pub(super) struct Cache {
    entry: Option<(GeometryKey, Rc<Geometry>)>,
}
struct Geometry {
    glyphs: Vec<Glyph>,
    words: Vec<WordMask>,
    height: Pixels,
    timeline: Timeline,
}
struct Glyph {
    origin: Point<Pixels>,
    font: FontId,
    id: GlyphId,
    emoji: bool,
    extent: Bounds<Pixels>,
    word: Option<usize>,
    ramp_offset: f32,
    ramp_width: f32,
    size: f32,
    annotation: bool,
}
#[derive(Clone, Copy)]
struct WordPlacement {
    origin: Point<Pixels>,
    width: f32,
}
struct WordMask {
    bytes: Range<usize>,
    timing: Timing,
    spans: Vec<WordSpan>,
    width: f32,
}
struct WordSpan {
    paragraph: usize,
    start: f32,
    prefix: f32,
}
impl WordMask {
    fn push_span(&mut self, paragraph: usize, start: f32, end: f32) {
        self.spans.push(WordSpan {
            paragraph,
            start,
            prefix: self.width,
        });
        self.width += (end - start).max(0.);
    }
    fn offset(&self, paragraph: usize, x: f32) -> f32 {
        let i = self.spans.partition_point(|s| s.paragraph < paragraph);
        let span = &self.spans[i];
        span.start - span.prefix - x
    }
    fn paragraph_width(&self, paragraph: usize) -> f32 {
        let index = self
            .spans
            .partition_point(|span| span.paragraph < paragraph);
        let Some(span) = self
            .spans
            .get(index)
            .filter(|span| span.paragraph == paragraph)
        else {
            return self.width;
        };
        self.spans
            .get(index + 1)
            .map_or(self.width, |next| next.prefix)
            - span.prefix
    }
}
impl Geometry {
    fn build(
        line: TimedText<'_>,
        style: TextStyle,
        line_height_ratio: f32,
        window: &Window,
    ) -> Option<Self> {
        let ranges = word_ranges(line);
        let shaped = shape_for_draw(line.text, style, rgb(tokens::WHITE).into(), window).ok()?;
        let line_height = px(style.size * line_height_ratio);
        let mut words: Vec<_> = ranges
            .into_iter()
            .map(|(bytes, timing)| WordMask {
                bytes,
                timing,
                spans: Vec::new(),
                width: 0.,
            })
            .collect();
        let (ruby_extra, roman_extra) = annotation_extra(
            line.words,
            style.size,
            style.show_ruby,
            style.show_word_romanization,
        );
        let row_extra = ruby_extra + roman_extra;
        let mut placements = vec![None; words.len()];
        let mut byte_offset = 0;
        for (paragraph_index, paragraph) in shaped.iter().enumerate() {
            let layout = &paragraph.unwrapped_layout;
            let positions = index_positions(
                layout
                    .runs
                    .iter()
                    .flat_map(|run| run.glyphs.iter())
                    .map(|glyph| (glyph.index, f32::from(glyph.position.x))),
            );
            let first = words.partition_point(|w| w.bytes.end <= byte_offset);
            let end_word = words.partition_point(|w| w.bytes.start < byte_offset + paragraph.len());
            for word in &mut words[first..end_word] {
                let start = word
                    .bytes
                    .start
                    .saturating_sub(byte_offset)
                    .min(paragraph.len());
                let end = word
                    .bytes
                    .end
                    .saturating_sub(byte_offset)
                    .min(paragraph.len());
                word.push_span(
                    paragraph_index,
                    x_for_index(&positions, start, layout.width.into()),
                    x_for_index(&positions, end, layout.width.into()),
                );
            }
            byte_offset += paragraph.len() + 1;
        }
        let mut glyphs = Vec::new();
        let mut y = px(0.);
        byte_offset = 0;
        for (paragraph_index, paragraph) in shaped.iter().enumerate() {
            let layout = &paragraph.unwrapped_layout;
            let mut wraps = paragraph.wrap_boundaries.iter().copied().peekable();
            let mut row = 0;
            let mut row_start = px(0.);
            let mut row_end = wraps
                .peek()
                .map_or(layout.width, |&b| boundary_x(paragraph, b));
            let baseline = (line_height - layout.ascent - layout.descent) / 2. + layout.ascent;
            let row_count = paragraph.wrap_boundaries.len() + 1;
            let row_height = line_height + px(row_extra);
            for (run_index, run) in layout.runs.iter().enumerate() {
                let extent = window
                    .text_system()
                    .bounding_box(run.font_id, layout.font_size);
                for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                    if wraps
                        .peek()
                        .is_some_and(|b| b.run_ix == run_index && b.glyph_ix == glyph_index)
                    {
                        wraps.next();
                        row += 1;
                        row_start = row_end;
                        row_end = wraps
                            .peek()
                            .map_or(layout.width, |&b| boundary_x(paragraph, b));
                    }
                    let row_width = row_end - row_start;
                    let alignment = match style.alignment {
                        crate::preferences::LyricAlignment::Auto
                        | crate::preferences::LyricAlignment::Left => px(0.),
                        crate::preferences::LyricAlignment::Center => {
                            (px(style.width) - row_width) / 2.
                        }
                        crate::preferences::LyricAlignment::Right => px(style.width) - row_width,
                    };
                    let word = word_for_index(&words, byte_offset + glyph.index);
                    let ramp_offset = word.map_or(0., |i| {
                        words[i].offset(paragraph_index, f32::from(glyph.position.x))
                    });
                    let origin = point(
                        alignment + glyph.position.x - row_start,
                        y + row_height * row + px(ruby_extra) + baseline + glyph.position.y,
                    );
                    if let Some(index) = word.filter(|index| placements[*index].is_none()) {
                        let width = words[index].paragraph_width(paragraph_index);
                        if width.is_finite() && width > 0. {
                            placements[index] = Some(WordPlacement { origin, width });
                        }
                    }
                    glyphs.push(Glyph {
                        origin,
                        font: run.font_id,
                        id: glyph.id,
                        emoji: glyph.is_emoji,
                        extent,
                        word,
                        ramp_offset,
                        ramp_width: word.map_or(0., |i| words[i].width),
                        size: style.size,
                        annotation: false,
                    });
                }
            }
            byte_offset += paragraph.len() + 1;
            y += paragraph.size(line_height).height + px(row_extra * row_count as f32);
        }
        for (index, word) in line
            .words
            .iter()
            .take(placements.len().min(MAX_WRAP_POINTS))
            .enumerate()
        {
            let Some(placement) = placements[index] else {
                continue;
            };
            if ruby_extra > 0.
                && let Some(ruby) = word.ruby.as_deref().filter(|text| !text.is_empty())
            {
                let (ruby_size, ruby_offset) = ruby_annotation_style(style.size);
                append_annotation(
                    &mut glyphs,
                    ruby,
                    index,
                    placement,
                    style,
                    AnnotationMetrics {
                        size: ruby_size,
                        vertical_offset: ruby_offset,
                    },
                    window,
                );
            }
            if roman_extra > 0.
                && let Some(roman) = word.roman.as_deref().filter(|text| !text.is_empty())
            {
                append_annotation(
                    &mut glyphs,
                    roman,
                    index,
                    placement,
                    style,
                    AnnotationMetrics {
                        size: style.size * 0.4,
                        vertical_offset: style.size * 0.7,
                    },
                    window,
                );
            }
        }
        Some(Self {
            glyphs,
            timeline: Timeline::new(words.iter().map(|word| word.timing.start..word.timing.end)),
            words,
            height: y,
        })
    }
}

#[derive(Clone, Copy)]
struct AnnotationMetrics {
    size: f32,
    vertical_offset: f32,
}

fn append_annotation(
    glyphs: &mut Vec<Glyph>,
    text: &str,
    word: usize,
    placement: WordPlacement,
    style: TextStyle,
    metrics: AnnotationMetrics,
    window: &Window,
) {
    if placement.width <= 1. || text.len() > MAX_DISPLAY_BYTES {
        return;
    }
    let mut annotation_style = style;
    annotation_style.size = metrics.size;
    annotation_style.width = MAX_DISPLAY_BYTES as f32 * metrics.size;
    annotation_style.wrap = &[];
    let Ok(shaped) = shape_for_draw(text, annotation_style, rgb(tokens::WHITE).into(), window)
    else {
        return;
    };
    let Some(paragraph) = shaped.first() else {
        return;
    };
    let layout = &paragraph.unwrapped_layout;
    let natural_width = f32::from(layout.width).max(1.);
    let scale = (placement.width / natural_width).min(1.);
    let rendered_width = natural_width * scale;
    let annotation_start = f32::from(placement.origin.x) + (placement.width - rendered_width) / 2.;
    for run in &layout.runs {
        let font_extent = window
            .text_system()
            .bounding_box(run.font_id, layout.font_size);
        let extent = Bounds {
            origin: point(font_extent.origin.x * scale, font_extent.origin.y * scale),
            size: size(
                font_extent.size.width * scale,
                font_extent.size.height * scale,
            ),
        };
        for glyph in &run.glyphs {
            let x = annotation_start + f32::from(glyph.position.x) * scale;
            let y = placement.origin.y + px(metrics.vertical_offset) + glyph.position.y * scale;
            glyphs.push(Glyph {
                origin: point(px(x), y),
                font: run.font_id,
                id: glyph.id,
                emoji: glyph.is_emoji,
                extent,
                word: Some(word),
                ramp_offset: annotation_start - x,
                ramp_width: placement.width,
                size: metrics.size * scale,
                annotation: true,
            });
        }
    }
}

/// Layout replaces the visible cache when the text, fonts or wrap plan changes.
type ShapedKey = (f32, f32, f32, u32);
type ShapedLines = Rc<[WrappedLine]>;

#[derive(Default)]
pub(super) struct PlainCache {
    entry: Option<(ShapedKey, ShapedLines)>,
}

pub(super) struct KaraokeFrame<'line, 'style> {
    pub(super) index: usize,
    pub(super) line: TimedText<'line>,
    pub(super) estimate_end: Option<f64>,
    pub(super) position: f64,
    pub(super) style: TextStyle<'style>,
    pub(super) line_height_ratio: f32,
}

fn shadow(window: &mut Window, paint: impl FnOnce(&mut Window)) {
    window.with_glyph_shadow(
        point(px(0.), px(4.)),
        px(6.),
        tint(tokens::BLACK, 0.2),
        paint,
    );
}

pub(super) fn plain(
    cache: &mut PlainCache,
    text: &str,
    style: TextStyle,
    height_ratio: f32,
    window: &Window,
) -> AnyElement {
    let line_height = px(style.size * height_ratio);
    let key = (style.width, style.size, style.weight, style.ink);
    if cache.entry.as_ref().is_none_or(|(old, _)| *old != key) {
        let shaped = shape_for_draw(text, style, rgb(style.ink).into(), window).unwrap_or_default();
        cache.entry = Some((key, shaped.into()));
    }
    // The miss branch above fills this entry; a hit already has one.
    let shaped = cache.entry.as_ref().unwrap().1.clone();
    let height: Pixels = shaped
        .iter()
        .map(|line| line.size(line_height).height)
        .sum();
    let align = style.align();
    div()
        .opacity(style.opacity)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let mut paint = |window: &mut Window| {
                        let mut origin = bounds.origin;
                        for line in shaped.iter() {
                            let _ =
                                line.paint(origin, line_height, align, Some(bounds), window, cx);
                            origin.y += line.size(line_height).height;
                        }
                    };
                    shadow(window, &mut paint);
                    paint(window);
                },
            )
            .w(px(style.width))
            .h(height),
        )
        .into_any_element()
}

pub(super) fn karaoke(
    cache: &mut Cache,
    frame: KaraokeFrame<'_, '_>,
    window: &Window,
) -> (AnyElement, Wake) {
    let KaraokeFrame {
        index,
        line,
        estimate_end,
        position,
        style,
        line_height_ratio,
    } = frame;
    let key = (
        index,
        style.width,
        style.size,
        style.weight,
        style.alignment,
        estimate_end,
        style.show_ruby,
        style.show_word_romanization,
        line_height_ratio,
    );
    if cache.entry.as_ref().is_none_or(|(old, _)| *old != key) {
        let estimated;
        let line = if line.words.is_empty() {
            let end = line
                .end_time
                .or(estimate_end)
                .filter(|end| end.is_finite() && *end > line.time);
            if let Some(end_time) = end {
                estimated = vec![Word {
                    text: line.text.to_owned(),
                    start_time: line.time,
                    end_time,
                    roman: None,
                    ruby: None,
                }];
                TimedText {
                    words: &estimated,
                    ..line
                }
            } else {
                line
            }
        } else {
            line
        };
        cache.entry = Geometry::build(line, style, line_height_ratio, window)
            .map(|geometry| (key, Rc::new(geometry)));
    }
    let Some((_, geometry)) = &cache.entry else {
        return (
            plain(
                &mut PlainCache::default(),
                line.text,
                style,
                line_height_ratio,
                window,
            ),
            Wake::Idle,
        );
    };
    let geometry = geometry.clone();
    let height = geometry.height;
    let wake = geometry.timeline.wake(position);
    let element = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let draw = |window: &mut Window, shadows: bool| {
                for glyph in &geometry.glyphs {
                    let progress = glyph
                        .word
                        .map(|index| geometry.words[index].timing.progress(position))
                        .unwrap_or(0.);
                    let animate_word = style.float_animation && !style.reduced_motion;
                    let origin = bounds.origin
                        + glyph.origin
                        + point(
                            px(0.),
                            px(word_float_offset(progress, style.size, animate_word)),
                        );
                    if glyph.emoji {
                        let _ = window.paint_emoji(origin, glyph.font, glyph.id, px(glyph.size));
                        continue;
                    }
                    let mut paint = |window: &mut Window, alpha: f32| {
                        let opacity =
                            style.opacity * alpha * if glyph.annotation { 0.9 } else { 1. };
                        let _ = window.paint_glyph(
                            origin,
                            glyph.font,
                            glyph.id,
                            px(glyph.size),
                            tint(style.ink, opacity),
                        );
                    };
                    if glyph.word.is_none() {
                        paint(
                            window,
                            if style.word_highlight || style.emphasize_effect {
                                style.inactive
                            } else {
                                1.
                            },
                        );
                        continue;
                    }
                    if !style.word_highlight && !style.emphasize_effect {
                        paint(window, 1.);
                        continue;
                    }
                    let inactive = if style.emphasize_effect {
                        style.inactive * 0.35
                    } else {
                        style.inactive
                    };
                    let fade = glyph.size * line_height_ratio * style.fade_width;
                    let ramp_end = f32::from(origin.x)
                        + (glyph.ramp_width + fade) * progress
                        + glyph.ramp_offset;
                    // Blur the complete glyph once, before the foreground is cut
                    // into highlight strips. Use coverage at the glyph center.
                    if shadows {
                        let center =
                            f32::from(origin.x + (glyph.extent.left() + glyph.extent.right()) / 2.);
                        let coverage = ((ramp_end - center) / fade.max(0.001)).clamp(0., 1.);
                        paint(window, inactive + (1. - inactive) * coverage);
                        continue;
                    }
                    paint_ramp(
                        window,
                        &mut paint,
                        origin.x + glyph.extent.left(),
                        origin.x + glyph.extent.right(),
                        ramp_end - fade,
                        ramp_end,
                        inactive,
                    );
                }
            };
            shadow(window, |window| draw(window, true));
            draw(window, false);
        },
    )
    .w(px(style.width))
    .h(height)
    .into_any_element();
    (element, wake)
}

/// GPUI's public glyph API accepts a solid color. Partition its coverage into
/// disjoint device-pixel bands instead of compositing dim and bright glyphs,
/// which would darken antialiased edges. Only the moving fade needs these bands.
fn paint_ramp(
    window: &mut Window,
    paint: &mut impl FnMut(&mut Window, f32),
    left: Pixels,
    right: Pixels,
    ramp_start: f32,
    ramp_end: f32,
    inactive: f32,
) {
    let transform = window.paint_transform();
    let scale = window.scale_factor() * transform.scale_factor();
    let offset = transform.map_point(Point::default()).x.0;
    let to_device = |x: f32| x.mul_add(scale, offset);
    let from_device = |x: f32| (x - offset) / scale;
    let left = to_device(left.into()).floor();
    let right = to_device(right.into()).ceil();
    let ramp_start = to_device(ramp_start);
    let ramp_end = to_device(ramp_end);
    let start = ramp_start.floor();
    let end = ramp_end.ceil();
    let mask = window.content_mask().bounds;
    let mut band = |a: f32, b: f32, alpha: f32| {
        if b > a {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: Bounds::new(
                        point(px(from_device(a)), mask.top()),
                        size(px((b - a) / scale), mask.size.height),
                    ),
                }),
                |window| paint(window, alpha),
            );
        }
    };
    band(left, right.min(start), 1.);
    let mut x = left.max(start);
    while x < right.min(end) {
        let next = (x + 1.).min(right.min(end));
        let coverage = if ramp_end > ramp_start {
            ((ramp_end - (x + next) * 0.5) / (ramp_end - ramp_start)).clamp(0., 1.)
        } else {
            f32::from((x + next) * 0.5 <= ramp_end)
        };
        band(x, next, inactive + (1. - inactive) * coverage);
        x = next;
    }
    band(left.max(end), right, inactive);
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_DISPLAY_BYTES, MAX_WRAP_POINTS, MAX_WRAP_ROWS, Timing, WordMask, balanced_indices,
        break_opportunities, display_text, index_positions, word_float_offset, x_for_index,
    };
    #[test]
    fn wrapped_line_widths_include_the_remainder_after_the_last_break() {
        use gpui_kit::{FontId, GlyphId, ShapedGlyph, ShapedRun, WrapBoundary, WrappedLine};
        use std::sync::Arc;

        let mut line = WrappedLine::default();
        let layout = Arc::get_mut(&mut *line).unwrap();
        let glyph_layout = Arc::get_mut(&mut layout.unwrapped_layout).unwrap();
        glyph_layout.width = gpui_kit::px(100.);
        glyph_layout.runs.push(ShapedRun {
            font_id: FontId(0),
            glyphs: [0., 30., 70.]
                .into_iter()
                .enumerate()
                .map(|(index, x)| ShapedGlyph {
                    id: GlyphId(0),
                    position: gpui_kit::point(gpui_kit::px(x), gpui_kit::px(0.)),
                    index,
                    is_emoji: false,
                })
                .collect(),
        });
        let breaks = [1, 2].map(|glyph_ix| WrapBoundary {
            run_ix: 0,
            glyph_ix,
        });
        assert_eq!(
            super::line_widths(&line, &breaks).collect::<Vec<_>>(),
            [30., 40., 30.],
        );
        assert_eq!(super::line_widths(&line, &[]).collect::<Vec<_>>(), [100.]);
    }

    #[test]
    fn balanced_wrapping_minimizes_line_width_variance_at_the_existing_line_count() {
        assert_eq!(
            balanced_indices(&[0., 8., 10., 12., 20.], 14., 2).unwrap()[0],
            2,
        );
        assert_eq!(balanced_indices(&[0., 20., 30.], 10., 2), None);
    }

    #[test]
    fn balanced_wrapping_uses_word_and_cjk_boundaries_without_orphan_punctuation() {
        assert_eq!(
            break_opportunities("one two three").collect::<Vec<_>>(),
            [4, 8]
        );
        let spaces = format!("first{}last", " ".repeat(3000));
        assert_eq!(break_opportunities(&spaces).collect::<Vec<_>>(), [3005]);
        let cjk = break_opportunities("你好，世界！").collect::<Vec<_>>();
        assert!(cjk.contains(&3));
        assert!(!cjk.contains(&"你好".len()));
    }

    #[test]
    fn balancing_falls_back_when_points_rows_or_search_exceed_budget() {
        let too_many_points = [0.; MAX_WRAP_POINTS + 1];
        assert!(balanced_indices(&too_many_points, 100., 2).is_none());
        let dense_points: Vec<f32> = (0..MAX_WRAP_POINTS).map(|i| i as f32).collect();
        assert!(balanced_indices(&dense_points, 200., MAX_WRAP_ROWS + 1).is_none());
        assert!(balanced_indices(&dense_points, 200., MAX_WRAP_ROWS).is_none());
    }

    #[test]
    fn display_limit_preserves_graphemes_and_keeps_the_source_for_copying() {
        let normal = "こんにちは 👩‍🎤";
        assert!(matches!(
            display_text(normal),
            std::borrow::Cow::Borrowed(_)
        ));
        let prefix = "a".repeat(MAX_DISPLAY_BYTES - 9);
        let text = format!("{prefix}👩‍🎤rest");
        let display = display_text(&text);
        assert_eq!(display, format!("{prefix}…"));
        assert!(display.len() <= MAX_DISPLAY_BYTES);
        assert!(text.ends_with("👩‍🎤rest"));
    }

    #[test]
    fn word_float_is_smooth_bounded_and_suppressed_when_disabled() {
        assert_eq!(word_float_offset(0., 48., true), 0.);
        assert!(word_float_offset(0.5, 48., true) < -4.7);
        assert!(word_float_offset(1., 48., true).abs() < 0.001);
        assert_eq!(word_float_offset(0.5, 48., false), 0.);
        assert_eq!(word_float_offset(f32::NAN, 48., true), 0.);
    }

    #[test]
    fn full_player_wakes_for_the_actual_preroll_mask_and_sleeps_in_gaps() {
        use crate::lyric_timing::{Timeline, Wake};
        let line = crate::lyric_content::LyricLine {
            time: 1.,
            end_time: Some(12.),
            text: "夜色slowly".into(),
            translated: None,
            roman: None,
            words: vec![
                crate::lyric_content::Word {
                    text: "夜色".into(),
                    start_time: 1.,
                    end_time: 2.,
                    roman: None,
                    ruby: None,
                },
                crate::lyric_content::Word {
                    text: "slowly".into(),
                    start_time: 5.,
                    end_time: 6.,
                    roman: None,
                    ruby: None,
                },
            ],
            speaker: None,
            background: vec![],
        };
        let intervals = super::word_ranges((&line).into());
        let timeline = Timeline::new(intervals.iter().map(|(_, t)| t.start..t.end));
        assert_eq!(timeline.wake(0.), Wake::At(1.));
        assert_eq!(timeline.wake(1.5), Wake::Frame);
        assert_eq!(timeline.wake(2.), Wake::At(4.92));
        assert_eq!(timeline.wake(4.95), Wake::Frame);
        assert_eq!(timeline.wake(6.), Wake::Idle);
        assert_eq!(timeline.wake(11.), Wake::Idle);
        assert_eq!(timeline.wake(1.9), Wake::Frame);
    }
    fn word_ranges(
        line: &crate::lyric_content::LyricLine,
        position: f64,
    ) -> Vec<(std::ops::Range<usize>, f32)> {
        super::word_ranges(line.into())
            .into_iter()
            .map(|(r, t)| (r, t.progress(position)))
            .collect()
    }

    #[test]
    fn ruby_uses_reference_half_em_size_and_over_base_offset() {
        assert_eq!(super::ruby_annotation_style(38.), (19., -38.));
    }

    #[test]
    fn annotation_measurement_reserves_only_enabled_metadata_bands() {
        let words = [
            Word {
                start_time: 0.,
                end_time: 1.,
                text: "漢字".into(),
                roman: Some("kanji".into()),
                ruby: Some("かんじ".into()),
            },
            Word {
                start_time: 1.,
                end_time: 2.,
                text: "歌".into(),
                roman: None,
                ruby: None,
            },
        ];
        assert_eq!(super::annotation_extra(&words, 40., true, true), (20., 22.));
        assert_eq!(super::annotation_extra(&words, 40., true, false), (20., 0.));
        assert_eq!(super::annotation_extra(&words, 40., false, true), (0., 22.));
        assert_eq!(super::annotation_extra(&words, 40., false, false), (0., 0.));
    }

    #[test]
    fn background_subline_uses_its_own_word_times() {
        use crate::lyric_timing::{Timeline, Wake};

        let subline = sumi_application::application::lyrics::LyricSubline {
            time: 4.,
            end_time: Some(7.),
            text: "lala".into(),
            speaker: Some(1),
            words: Some(vec![
                Word {
                    start_time: 4.,
                    end_time: 5.,
                    text: "la".into(),
                    roman: None,
                    ruby: None,
                },
                Word {
                    start_time: 6.,
                    end_time: 7.,
                    text: "la".into(),
                    roman: None,
                    ruby: None,
                },
            ]),
        };
        let ranges = super::word_ranges(super::TimedText::from_subline(&subline));
        assert_eq!(
            ranges
                .iter()
                .map(|(bytes, _)| bytes.clone())
                .collect::<Vec<_>>(),
            [0..2, 2..4]
        );
        let timeline = Timeline::new(ranges.iter().map(|(_, timing)| timing.start..timing.end));
        assert_eq!(timeline.wake(3.), Wake::At(4.));
        assert_eq!(timeline.wake(5.), Wake::At(5.92));
        assert_eq!(timeline.wake(6.5), Wake::Frame);
    }
    use crate::lyric_content::{LyricLine, Word};
    #[test]
    fn indexed_positions_match_visual_order_for_rtl_ligatures_and_gaps() {
        for indices in [
            vec![0, 3, 3, 8, 9],
            vec![9, 8, 5, 3, 0],
            vec![0, 3, 9, 8, 5, 12],
        ] {
            let source: Vec<_> = indices
                .into_iter()
                .enumerate()
                .map(|(x, i)| (i, x as f32 * 7.))
                .collect();
            let indexed = index_positions(source.iter().copied());
            for index in 0..15 {
                let expected = source
                    .iter()
                    .find(|(i, _)| *i >= index)
                    .map_or(90., |(_, x)| *x);
                assert_eq!(x_for_index(&indexed, index, 90.), expected);
            }
        }
    }
    #[test]
    fn timed_ranges_preserve_utf8_and_zero_duration_words() {
        let line = LyricLine {
            time: 1.,
            end_time: Some(5.),
            text: "夜色slowly".into(),
            translated: None,
            roman: None,
            words: vec![
                Word {
                    start_time: 1.,
                    end_time: 2.,
                    text: "夜".into(),
                    roman: None,
                    ruby: None,
                },
                Word {
                    start_time: 2.,
                    end_time: 2.,
                    text: "色".into(),
                    roman: None,
                    ruby: None,
                },
                Word {
                    start_time: 3.,
                    end_time: 5.,
                    text: "slowly".into(),
                    roman: None,
                    ruby: None,
                },
            ],
            speaker: None,
            background: vec![],
        };
        assert_eq!(
            word_ranges(&line, 1.5),
            vec![(0..3, 0.5), (3..6, 0.), (6..12, 0.)]
        );
        let ranges = word_ranges(&line, 4.);
        assert_eq!(ranges[0], (0..3, 1.));
        assert_eq!(ranges[1], (3..6, 1.));
        assert_eq!(ranges[2].0, 6..12);
        assert!((ranges[2].1 - (1.08 / 2.08)).abs() < 0.00001);
        assert!(word_ranges(&line, 2.95)[2].1 > 0.);
        assert_eq!(word_ranges(&line, 0.95)[0].1, 0.);
    }

    #[test]
    fn a_word_across_newlines_consumes_shaped_width_in_reading_order() {
        let mut mask = WordMask {
            bytes: 0..24,
            timing: Timing { start: 0., end: 4. },
            spans: Vec::new(),
            width: 0.,
        };
        mask.push_span(0, 20., 60.);
        mask.push_span(1, 0., 0.);
        mask.push_span(2, 0., 60.);
        assert_eq!(mask.width, 100.);
        assert_eq!(
            mask.spans.iter().map(|s| s.prefix).collect::<Vec<_>>(),
            [0., 40., 40.]
        );
        // At half progress with a 20px ramp, the third paragraph begins at full
        // ink and fades to dim over its next 20px, rather than restarting.
        assert_eq!(
            (mask.width + 20.) * mask.timing.progress(2.) + mask.offset(2, 0.),
            20.
        );
        assert_eq!(
            (mask.width + 20.) * mask.timing.progress(2.) + mask.offset(0, 20.),
            60.
        );
        let line = LyricLine {
            time: 0.,
            end_time: Some(4.),
            text: "月\n夜色ゆっくり\nA".into(),
            translated: None,
            roman: None,
            words: vec![Word {
                start_time: 0.,
                end_time: 4.,
                text: "月\n夜色ゆっくり\nA".into(),
                roman: None,
                ruby: None,
            }],
            speaker: None,
            background: vec![],
        };
        assert_eq!(word_ranges(&line, 2.), [(0..24, 0.5)]);
    }
}

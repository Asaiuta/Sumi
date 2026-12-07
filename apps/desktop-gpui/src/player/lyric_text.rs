//! Shape static and timed lyrics through one paragraph path. Timed words use
//! native glyphs with a device-pixel alpha ramp; no duplicated dim/bright layer.
use crate::lyric_timing::{Timeline, Wake};
use crate::theme::tokens;
use crate::{controls::tint, lyric_content::LyricLine};
use gpui_kit::*;
use std::{ops::Range, rc::Rc};

pub(super) const MAIN_LINE_HEIGHT: f32 = 1.25;
pub(super) const SECONDARY_LINE_HEIGHT: f32 = 1.5;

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
    pub balanced_wrap: bool,
    pub word_highlight: bool,
    pub float_animation: bool,
    pub emphasize_effect: bool,
    pub reduced_motion: bool,
}
impl TextStyle<'_> {
    fn align(self) -> TextAlign {
        match self.alignment {
            crate::preferences::LyricAlignment::Left => TextAlign::Left,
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
fn word_ranges(line: &LyricLine) -> Vec<(Range<usize>, Timing)> {
    crate::lyric_content::word_spans(line)
        .map(|(bytes, word)| {
            let preroll = 0.08_f64.min((word.end_time - word.start_time).abs() * 0.3);
            (
                bytes,
                Timing {
                    start: word
                        .start_time
                        .min(line.time.max(word.start_time - preroll)),
                    end: word.end_time,
                },
            )
        })
        .collect()
}

#[derive(Clone, Copy)]
struct WrapBreak {
    byte: usize,
    boundary: WrapBoundary,
    x: f32,
}

fn standard_breaks(line: &WrappedLine) -> Vec<WrapBreak> {
    line.wrap_boundaries
        .iter()
        .copied()
        .map(|boundary| {
            let glyph = &line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
            WrapBreak {
                byte: glyph.index,
                boundary,
                x: f32::from(glyph.position.x),
            }
        })
        .collect()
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

fn break_opportunities(text: &str) -> Vec<usize> {
    let chars: Vec<_> = text.char_indices().collect();
    let mut breaks = Vec::new();
    for (index, &(byte, ch)) in chars.iter().enumerate() {
        let Some(&(_, next)) = chars.get(index + 1) else {
            continue;
        };
        let boundary = if ch.is_whitespace() {
            let next_non_space = chars[index + 1..]
                .iter()
                .find(|(_, candidate)| !candidate.is_whitespace());
            next_non_space.map(|(byte, _)| *byte)
        } else if !is_opening_punctuation(ch)
            && !is_closing_punctuation(next)
            && (is_cjk(ch)
                || is_cjk(next)
                || matches!(
                    ch,
                    '-' | '\u{2010}' | '\u{2013}' | '\u{2014}' | '/' | ',' | ';' | ':' | '!' | '?'
                ))
        {
            Some(byte + ch.len_utf8())
        } else {
            None
        };
        if let Some(boundary) = boundary.filter(|boundary| *boundary <= text.len())
            && breaks.last() != Some(&boundary)
        {
            breaks.push(boundary);
        }
    }
    breaks
}

fn balanced_indices(points: &[f32], max_width: f32, line_count: usize) -> Option<Vec<usize>> {
    let last = points.len().checked_sub(1)?;
    if line_count == 0 || line_count > last || !max_width.is_finite() || max_width <= 0. {
        return None;
    }
    let mut costs = vec![vec![f32::INFINITY; points.len()]; line_count + 1];
    let mut previous = vec![vec![None; points.len()]; line_count + 1];
    costs[0][0] = 0.;

    for lines in 1..=line_count {
        for end in lines..=last {
            let latest_start = end.saturating_sub(1);
            for start in (lines - 1..=latest_start).rev() {
                let width = points[end] - points[start];
                if width > max_width + 0.5 {
                    break;
                }
                let prior = costs[lines - 1][start];
                if !prior.is_finite() {
                    continue;
                }
                let slack = (max_width - width).max(0.);
                let cost = prior + slack * slack;
                if cost < costs[lines][end] {
                    costs[lines][end] = cost;
                    previous[lines][end] = Some(start);
                }
            }
        }
    }

    if !costs[line_count][last].is_finite() {
        return None;
    }
    let mut selected = Vec::with_capacity(line_count.saturating_sub(1));
    let mut end = last;
    for lines in (1..=line_count).rev() {
        let start = previous[lines][end]?;
        if start != 0 {
            selected.push(start);
        }
        end = start;
    }
    selected.reverse();
    Some(selected)
}

fn balanced_breaks(line: &WrappedLine, width: f32) -> Option<Vec<WrapBreak>> {
    let text = line.text.as_ref();
    if text.chars().any(is_rtl) {
        return None;
    }
    let layout = &line.unwrapped_layout;
    let glyphs: Vec<_> = layout
        .runs
        .iter()
        .enumerate()
        .flat_map(|(run_ix, run)| {
            run.glyphs.iter().enumerate().map(move |(glyph_ix, glyph)| {
                (
                    WrapBoundary { run_ix, glyph_ix },
                    glyph.index,
                    f32::from(glyph.position.x),
                )
            })
        })
        .collect();
    if glyphs
        .windows(2)
        .any(|pair| pair[0].1 > pair[1].1 || pair[0].2 > pair[1].2 + 0.01)
    {
        return None;
    }

    let mut points = vec![WrapBreak {
        byte: 0,
        boundary: WrapBoundary {
            run_ix: 0,
            glyph_ix: 0,
        },
        x: 0.,
    }];
    for byte in break_opportunities(text) {
        if let Some((boundary, _, x)) = glyphs.iter().find(|(_, index, _)| *index == byte)
            && *x > points.last()?.x + 0.01
            && *x < f32::from(layout.width) - 0.01
        {
            points.push(WrapBreak {
                byte,
                boundary: *boundary,
                x: *x,
            });
        }
    }
    points.push(WrapBreak {
        byte: text.len(),
        boundary: WrapBoundary {
            run_ix: layout.runs.len().saturating_sub(1),
            glyph_ix: layout.runs.last()?.glyphs.len(),
        },
        x: f32::from(layout.width),
    });
    let target_lines = line.wrap_boundaries.len() + 1;
    if target_lines <= 1 {
        return Some(Vec::new());
    }
    let coordinates: Vec<_> = points.iter().map(|point| point.x).collect();
    let selected = balanced_indices(&coordinates, width, target_lines)?;
    Some(selected.into_iter().map(|index| points[index]).collect())
}

fn selected_breaks(line: &WrappedLine, width: f32, balanced: bool) -> Vec<WrapBreak> {
    if balanced && let Some(breaks) = balanced_breaks(line, width) {
        return breaks;
    }
    standard_breaks(line)
}

fn line_widths(line: &WrappedLine, breaks: &[WrapBreak]) -> Vec<f32> {
    breaks
        .iter()
        .map(|boundary| boundary.x)
        .chain([f32::from(line.unwrapped_layout.width)])
        .scan(0., |previous, x| {
            let width = (x - *previous).max(0.);
            *previous = x;
            Some(width)
        })
        .collect()
}

pub(super) fn measure(
    text: &str,
    fonts: &crate::preferences::fonts::LyricFonts,
    size: f32,
    width: f32,
    balanced: bool,
    line_height: f32,
    window: &Window,
) -> (f32, f32) {
    let Ok(paragraphs) = crate::typography::paragraphs(
        text,
        fonts,
        px(size),
        rgb(tokens::WHITE).into(),
        px(width),
        window,
    ) else {
        return (width, size * line_height);
    };
    let mut content_width: f32 = 0.;
    let mut height = 0.;
    for paragraph in &paragraphs {
        let breaks = selected_breaks(paragraph, width, balanced);
        content_width = content_width.max(
            line_widths(paragraph, &breaks)
                .into_iter()
                .fold(0., f32::max),
        );
        height += f32::from(paragraph.size(px(size * line_height)).height);
    }
    (content_width.ceil().min(width), height)
}

fn balanced_paragraphs(
    text: &str,
    style: TextStyle,
    window: &Window,
) -> anyhow::Result<Vec<WrappedLine>> {
    let mut reflowed = String::with_capacity(text.len());
    for (paragraph_index, paragraph_text) in text.split('\n').enumerate() {
        if paragraph_index > 0 {
            reflowed.push('\n');
        }
        let shaped = crate::typography::paragraphs(
            paragraph_text,
            style.fonts,
            px(style.size),
            rgb(style.ink).into(),
            px(style.width),
            window,
        )?;
        if let Some(paragraph) = shaped.first() {
            if let Some(breaks) = balanced_breaks(paragraph, style.width) {
                let mut start = 0;
                for boundary in breaks {
                    let index = boundary.byte.min(paragraph_text.len());
                    if paragraph_text.is_char_boundary(index) && index > start {
                        reflowed.push_str(&paragraph_text[start..index]);
                        reflowed.push('\n');
                        start = index;
                    }
                }
                reflowed.push_str(&paragraph_text[start..]);
            } else {
                reflowed.push_str(paragraph_text);
            }
        } else {
            reflowed.push_str(paragraph_text);
        }
    }
    crate::typography::paragraphs(
        &reflowed,
        style.fonts,
        px(style.size),
        rgb(style.ink).into(),
        px(style.width),
        window,
    )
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
    bool,
    Option<f64>,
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
}
impl Geometry {
    fn build(line: &LyricLine, style: TextStyle, window: &Window) -> Option<Self> {
        let ranges = word_ranges(line);
        let shaped = crate::typography::paragraphs(
            &line.text,
            style.fonts,
            px(style.size),
            rgb(tokens::WHITE).into(),
            px(style.width),
            window,
        )
        .ok()?;
        let line_height = px(style.size * MAIN_LINE_HEIGHT);
        let mut words: Vec<_> = ranges
            .into_iter()
            .map(|(bytes, timing)| WordMask {
                bytes,
                timing,
                spans: Vec::new(),
                width: 0.,
            })
            .collect();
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
            let wrap_breaks = selected_breaks(paragraph, style.width, style.balanced_wrap);
            let boundaries: Vec<_> = std::iter::once(px(0.))
                .chain(wrap_breaks.iter().map(|boundary| px(boundary.x)))
                .chain([layout.width])
                .collect();
            let mut wraps = wrap_breaks
                .iter()
                .map(|boundary| &boundary.boundary)
                .peekable();
            let mut row = 0;
            let baseline = (line_height - layout.ascent - layout.descent) / 2. + layout.ascent;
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
                    }
                    let row_start = boundaries[row];
                    let row_width = boundaries[row + 1] - row_start;
                    let alignment = match style.alignment {
                        crate::preferences::LyricAlignment::Left => px(0.),
                        crate::preferences::LyricAlignment::Center => {
                            (px(style.width) - row_width) / 2.
                        }
                        crate::preferences::LyricAlignment::Right => px(style.width) - row_width,
                    };
                    let word = word_for_index(&words, byte_offset + glyph.index);
                    let ramp_offset = word.map_or(0., |i| {
                        words[i].offset(paragraph_index, f32::from(glyph.position.x))
                    });
                    glyphs.push(Glyph {
                        origin: point(
                            alignment + glyph.position.x - row_start,
                            y + line_height * row + baseline + glyph.position.y,
                        ),
                        font: run.font_id,
                        id: glyph.id,
                        emoji: glyph.is_emoji,
                        extent,
                        word,
                        ramp_offset,
                    });
                }
            }
            byte_offset += paragraph.len() + 1;
            y += paragraph.size(line_height).height;
        }
        Some(Self {
            glyphs,
            timeline: Timeline::new(words.iter().map(|word| word.timing.start..word.timing.end)),
            words,
            height: y,
        })
    }
}

/// Shaping key (width, size, weight, ink, wrap mode) paired with the result.
type ShapedKey = (f32, f32, f32, u32, bool);
type ShapedLines = Rc<[WrappedLine]>;

#[derive(Default)]
pub(super) struct PlainCache {
    entry: Option<(ShapedKey, ShapedLines)>,
}

pub(super) fn plain(
    cache: &mut PlainCache,
    text: &str,
    style: TextStyle,
    height_ratio: f32,
    window: &Window,
) -> AnyElement {
    let line_height = px(style.size * height_ratio);
    let key = (
        style.width,
        style.size,
        style.weight,
        style.ink,
        style.balanced_wrap,
    );
    if cache.entry.as_ref().is_none_or(|(old, _)| *old != key) {
        let shaped = if style.balanced_wrap {
            balanced_paragraphs(text, style, window)
        } else {
            crate::typography::paragraphs(
                text,
                style.fonts,
                px(style.size),
                rgb(style.ink).into(),
                px(style.width),
                window,
            )
        }
        .unwrap_or_default();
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
                    let mut origin = bounds.origin;
                    for line in shaped.iter() {
                        let _ = line.paint(origin, line_height, align, Some(bounds), window, cx);
                        origin.y += line.size(line_height).height;
                    }
                },
            )
            .w(px(style.width))
            .h(height),
        )
        .into_any_element()
}

pub(super) fn karaoke(
    cache: &mut Cache,
    index: usize,
    line: &LyricLine,
    estimate_end: Option<f64>,
    position: f64,
    style: TextStyle,
    window: &Window,
) -> (AnyElement, Wake) {
    let key = (
        index,
        style.width,
        style.size,
        style.weight,
        style.alignment,
        style.balanced_wrap,
        estimate_end,
    );
    if cache.entry.as_ref().is_none_or(|(old, _)| *old != key) {
        let estimated;
        let line = if let Some(word) =
            estimate_end.and_then(|end| crate::lyric_content::estimated_word(line, end))
        {
            estimated = LyricLine {
                words: vec![word],
                ..line.clone()
            };
            &estimated
        } else {
            line
        };
        cache.entry = Geometry::build(line, style, window).map(|geometry| (key, Rc::new(geometry)));
    }
    let Some((_, geometry)) = &cache.entry else {
        return (
            plain(
                &mut PlainCache::default(),
                &line.text,
                style,
                MAIN_LINE_HEIGHT,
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
            for glyph in &geometry.glyphs {
                let progress = glyph
                    .word
                    .map(|index| geometry.words[index].timing.progress(position))
                    .unwrap_or(0.);
                let animate_word =
                    (style.float_animation || style.emphasize_effect) && !style.reduced_motion;
                let origin = bounds.origin
                    + glyph.origin
                    + point(
                        px(0.),
                        px(word_float_offset(progress, style.size, animate_word)),
                    );
                if glyph.emoji {
                    let _ = window.paint_emoji(origin, glyph.font, glyph.id, px(style.size));
                    continue;
                }
                let mut paint = |window: &mut Window, alpha: f32| {
                    let _ = window.paint_glyph(
                        origin,
                        glyph.font,
                        glyph.id,
                        px(style.size),
                        tint(style.ink, style.opacity * alpha),
                    );
                };
                let Some(word) = glyph.word.map(|i| &geometry.words[i]) else {
                    paint(
                        window,
                        if style.word_highlight || style.emphasize_effect {
                            style.inactive
                        } else {
                            1.
                        },
                    );
                    continue;
                };
                if !style.word_highlight && !style.emphasize_effect {
                    paint(window, 1.);
                    continue;
                }
                let inactive = if style.emphasize_effect {
                    style.inactive * 0.35
                } else {
                    style.inactive
                };
                let fade = style.size * MAIN_LINE_HEIGHT * style.fade_width;
                let ramp_end =
                    f32::from(origin.x) + (word.width + fade) * progress + glyph.ramp_offset;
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
        Timing, WordMask, balanced_indices, break_opportunities, index_positions,
        word_float_offset, x_for_index,
    };
    #[test]
    fn wrapped_line_widths_include_the_remainder_after_the_last_break() {
        use gpui_kit::{WrapBoundary, WrappedLine, px};
        use std::sync::Arc;

        let mut line = WrappedLine::default();
        let layout = Arc::get_mut(&mut *line).unwrap();
        Arc::get_mut(&mut layout.unwrapped_layout).unwrap().width = px(100.);
        let breaks = [30., 70.].map(|x| super::WrapBreak {
            byte: 0,
            boundary: WrapBoundary {
                run_ix: 0,
                glyph_ix: 0,
            },
            x,
        });

        assert_eq!(super::line_widths(&line, &breaks), [30., 40., 30.]);
        assert_eq!(super::line_widths(&line, &[]), [100.]);
    }

    #[test]
    fn balanced_wrapping_minimizes_line_width_variance_at_the_existing_line_count() {
        assert_eq!(
            balanced_indices(&[0., 8., 10., 12., 20.], 14., 2),
            Some(vec![2]),
        );
        assert_eq!(balanced_indices(&[0., 20., 30.], 10., 2), None);
    }

    #[test]
    fn balanced_wrapping_uses_word_and_cjk_boundaries_without_orphan_punctuation() {
        assert_eq!(break_opportunities("one two three"), [4, 8]);
        let cjk = break_opportunities("你好，世界！");
        assert!(cjk.contains(&3));
        assert!(!cjk.contains(&"你好".len()));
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
                },
                crate::lyric_content::Word {
                    text: "slowly".into(),
                    start_time: 5.,
                    end_time: 6.,
                },
            ],
        };
        let intervals = super::word_ranges(&line);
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
        super::word_ranges(line)
            .into_iter()
            .map(|(r, t)| (r, t.progress(position)))
            .collect()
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
                },
                Word {
                    start_time: 2.,
                    end_time: 2.,
                    text: "色".into(),
                },
                Word {
                    start_time: 3.,
                    end_time: 5.,
                    text: "slowly".into(),
                },
            ],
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
            }],
        };
        assert_eq!(word_ranges(&line, 2.), [(0..24, 0.5)]);
    }
}

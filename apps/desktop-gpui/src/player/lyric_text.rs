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
            let boundaries: Vec<_> = std::iter::once(px(0.))
                .chain(
                    paragraph
                        .wrap_boundaries
                        .iter()
                        .map(|b| layout.runs[b.run_ix].glyphs[b.glyph_ix].position.x),
                )
                .chain([layout.width])
                .collect();
            let mut wraps = paragraph.wrap_boundaries.iter().peekable();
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

/// Shaping key (width, size, weight, ink) paired with the wrapped result.
type ShapedKey = (f32, f32, f32, u32);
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
    let key = (style.width, style.size, style.weight, style.ink);
    if cache.entry.as_ref().is_none_or(|(old, _)| *old != key) {
        let shaped = crate::typography::paragraphs(
            text,
            style.fonts,
            px(style.size),
            rgb(style.ink).into(),
            px(style.width),
            window,
        )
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
                let origin = bounds.origin + glyph.origin;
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
                    paint(window, style.inactive);
                    continue;
                };
                let fade = style.size * MAIN_LINE_HEIGHT * style.fade_width;
                let ramp_end = f32::from(origin.x)
                    + (word.width + fade) * word.timing.progress(position)
                    + glyph.ramp_offset;
                paint_ramp(
                    window,
                    &mut paint,
                    origin.x + glyph.extent.left(),
                    origin.x + glyph.extent.right(),
                    ramp_end - fade,
                    ramp_end,
                    style.inactive,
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
    use super::{Timing, WordMask, index_positions, x_for_index};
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

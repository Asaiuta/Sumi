use super::{
    Pose,
    content::{self, Item},
};
use crate::lyric_timing::{Timeline, Wake};
use crate::theme::tokens;
use crate::{controls::tint, preferences};
use gpui_kit::*;

#[derive(Clone, Copy)]
pub(crate) struct LyricTextStyle {
    pub font_size: f32,
    pub word_by_word: bool,
    pub auto_timing: bool,
    pub played: preferences::Color,
    pub unplayed: preferences::Color,
    pub stroke: preferences::Color,
    pub background_mask: bool,
    pub mask: preferences::Color,
    pub vertical_padding: f32,
}
impl LyricTextStyle {
    pub(crate) fn desktop(style: &preferences::DesktopLyric) -> Self {
        Self {
            font_size: style.font_size,
            word_by_word: style.word_by_word,
            auto_timing: style.auto_timing,
            played: preferences::Color::new(style.played, 1.),
            unplayed: preferences::Color::new(style.unplayed, 1.),
            stroke: style.stroke,
            background_mask: style.background_mask,
            mask: style.mask,
            vertical_padding: 8.,
        }
    }
    pub(crate) fn island(
        style: &preferences::DynamicIslandSettings,
        font_size: f32,
        word_timed: bool,
    ) -> Self {
        Self {
            font_size,
            word_by_word: style.word_by_word && word_timed,
            auto_timing: false,
            played: style.played,
            unplayed: style.unplayed,
            stroke: preferences::Color::new(0, 0.),
            background_mask: false,
            mask: preferences::Color::new(0, 0.),
            vertical_padding: 0.,
        }
    }
    fn timed(self, item: &Item) -> bool {
        item.timed_with(self.word_by_word, self.auto_timing)
    }
}

fn solid_color(next: bool, style: &LyricTextStyle) -> preferences::Color {
    if next { style.unplayed } else { style.played }
}

struct Glyph {
    position: Point<Pixels>,
    font: FontId,
    id: GlyphId,
    emoji: bool,
    extent: Bounds<Pixels>,
    word: Option<usize>,
}
struct Span {
    timing: std::ops::Range<f64>,
    start: f32,
    width: f32,
}
pub(crate) struct Geometry {
    glyphs: Vec<Glyph>,
    spans: Vec<Span>,
    pub width: f32,
    pub height: f32,
    size: f32,
    timing: Timeline,
}
impl Geometry {
    pub(crate) fn new(item: &Item, font: &Font, style: &LyricTextStyle, window: &Window) -> Self {
        let size = style.font_size;
        let text = &item.line.text;
        let runs = crate::typography::runs(text, font.clone(), rgb(tokens::WHITE).into());
        let shaped = window
            .text_system()
            .shape_line(text.clone().into(), px(size), &runs, None);
        // CSS uses each resolved face's font metrics; DirectWrite's line layout
        // also includes its recommended line gap, which makes CJK rows too tall.
        let system = window.text_system();
        let ascent = runs
            .iter()
            .map(|run| system.ascent(system.resolve_font(&run.font), px(size)))
            .map(f32::from)
            .fold(
                f32::from(system.ascent(system.resolve_font(font), px(size))),
                f32::max,
            )
            .round();
        let descent = runs
            .iter()
            .map(|run| system.descent(system.resolve_font(&run.font), px(size)))
            .map(|v| f32::from(v).abs())
            .fold(
                f32::from(system.descent(system.resolve_font(font), px(size))).abs(),
                f32::max,
            )
            .round();
        let padding = if style.background_mask {
            size * 0.4
        } else {
            0.
        };
        let height = if style.background_mask {
            size * 1.5
        } else {
            ascent + descent
        } + style.vertical_padding;
        let baseline = px(if style.background_mask {
            size * 0.75 + (ascent - descent) / 2. + style.vertical_padding / 2.
        } else {
            ascent + style.vertical_padding / 2.
        });
        let mut spans = Vec::new();
        let mut ranges = Vec::new();
        for (bytes, word) in crate::lyric_content::word_spans(&item.line) {
            let x = f32::from(shaped.x_for_index(bytes.start));
            spans.push(Span {
                timing: content::sweep_range(word, item.line.time),
                start: x + padding,
                width: f32::from(shaped.x_for_index(bytes.end)) - x,
            });
            ranges.push(bytes);
        }
        let mut glyphs = Vec::new();
        for run in &shaped.runs {
            let extent = window.text_system().bounding_box(run.font_id, px(size));
            for glyph in &run.glyphs {
                glyphs.push(Glyph {
                    position: glyph.position + point(px(padding), baseline),
                    font: run.font_id,
                    id: glyph.id,
                    emoji: glyph.is_emoji,
                    extent,
                    word: ranges.iter().position(|r| r.contains(&glyph.index)),
                });
            }
        }
        let timing = Timeline::new(spans.iter().map(|span| span.timing.clone()));
        Self {
            glyphs,
            spans,
            width: f32::from(shaped.width) + padding * 2.,
            height,
            size,
            timing,
        }
    }
    pub(crate) fn wake(&self, item: &Item, style: &LyricTextStyle, position: f64) -> Wake {
        if style.timed(item) && style.played != style.unplayed {
            self.timing.wake(position)
        } else {
            Wake::Idle
        }
    }
    pub(crate) fn paint(
        &self,
        origin: Point<Pixels>,
        pose: Pose,
        item: &Item,
        style: &LyricTextStyle,
        position: f64,
        window: &mut Window,
    ) {
        let mask = window.content_mask().bounds;
        if style.background_mask {
            window.paint_quad(
                fill(
                    Bounds::new(
                        origin,
                        size(
                            px(self.width * pose.scale),
                            px((self.height - 8.) * pose.scale),
                        ),
                    ),
                    tint(style.mask.rgb, pose.opacity * style.mask.alpha),
                )
                .corner_radii(px(6. * pose.scale)),
            );
        }
        for glyph in &self.glyphs {
            let at = origin + glyph.position * pose.scale;
            if glyph.emoji {
                let _ = window.paint_emoji(at, glyph.font, glyph.id, px(self.size * pose.scale));
                continue;
            }
            let timed = style.timed(item);
            let span = glyph.word.and_then(|i| self.spans.get(i)).filter(|_| timed);
            let solid = solid_color(item.next, style);
            let paint = |window: &mut Window, color: preferences::Color| {
                let _ = window.paint_glyph(
                    at,
                    glyph.font,
                    glyph.id,
                    px(self.size * pose.scale),
                    tint(color.rgb, color.alpha * pose.opacity),
                );
            };
            // Both desktop lyric shadows use their independent stroke color.
            // A sampled Gaussian kernel keeps their geometry tied to native glyphs.
            if style.stroke.alpha > 0. && pose.opacity > 0. {
                for (radius, alpha) in [(1., 0.08), (2., 0.035)] {
                    for (x, y) in [
                        (-1., 0.),
                        (1., 0.),
                        (0., -1.),
                        (0., 1.),
                        (-0.707, -0.707),
                        (0.707, -0.707),
                        (-0.707, 0.707),
                        (0.707, 0.707),
                    ] {
                        let _ = window.paint_glyph(
                            at + point(px(x * radius * pose.scale), px(y * radius * pose.scale)),
                            glyph.font,
                            glyph.id,
                            px(self.size * pose.scale),
                            tint(
                                style.stroke.rgb,
                                alpha * 2. * style.stroke.alpha * pose.opacity,
                            ),
                        );
                    }
                }
            }
            let Some(span) = span else {
                paint(window, solid);
                continue;
            };
            let p = ((position - span.timing.start) / (span.timing.end - span.timing.start))
                .clamp(0., 1.) as f32;
            let ramp_end = f32::from(origin.x) + (span.start + (span.width + 6.) * p) * pose.scale;
            let ramp_start = ramp_end - 6. * pose.scale;
            let dpi = window.scale_factor();
            let left = ((f32::from(at.x) + f32::from(glyph.extent.left()) * pose.scale) * dpi)
                .floor()
                / dpi;
            let right = ((f32::from(at.x) + f32::from(glyph.extent.right()) * pose.scale) * dpi)
                .ceil()
                / dpi;
            let mut band = |a: f32, b: f32, progress: f32| {
                if b <= a {
                    return;
                }
                let mix = |shift: u32| {
                    let a = (style.unplayed.rgb >> shift & 255u32) as f32;
                    let b = (style.played.rgb >> shift & 255u32) as f32;
                    (a + (b - a) * progress).round() as u32
                };
                let color = preferences::Color::new(
                    mix(16) << 16 | mix(8) << 8 | mix(0),
                    style.unplayed.alpha + (style.played.alpha - style.unplayed.alpha) * progress,
                );
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: Bounds::new(
                            point(px(a), mask.top()),
                            size(px(b - a), mask.size.height),
                        ),
                    }),
                    |window| paint(window, color),
                );
            };
            let start = (ramp_start * dpi).floor() / dpi;
            let end = (ramp_end * dpi).ceil() / dpi;
            band(left, right.min(start), 1.);
            let mut x = left.max(start);
            while x < right.min(end) {
                let next = (x + 1. / dpi).min(right.min(end));
                band(
                    x,
                    next,
                    ((ramp_end - (x + next) * 0.5) / (6. * pose.scale)).clamp(0., 1.),
                );
                x = next;
            }
            band(left.max(end), right, 0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LyricTextStyle, solid_color};

    #[test]
    fn next_placeholder_uses_unplayed_color() {
        let style = LyricTextStyle {
            font_size: 20.,
            word_by_word: false,
            auto_timing: false,
            played: crate::preferences::Color::new(0x112233, 1.),
            unplayed: crate::preferences::Color::new(0x445566, 0.7),
            stroke: crate::preferences::Color::new(0, 0.),
            background_mask: false,
            mask: crate::preferences::Color::new(0, 0.),
            vertical_padding: 0.,
        };
        assert_eq!(solid_color(true, &style), style.unplayed);
        assert_eq!(solid_color(false, &style), style.played);
    }
}

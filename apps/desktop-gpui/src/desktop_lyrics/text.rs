use super::{
    content::{self, Item},
    stage::Pose,
    timing::{Timeline, Wake},
};
use crate::theme::tokens;
use crate::{controls::tint, preferences};
use gpui_kit::*;

struct Glyph {
    position: Point<Pixels>,
    font: FontId,
    id: GlyphId,
    emoji: bool,
    extent: Bounds<Pixels>,
    word: Option<usize>,
}
struct Span {
    word: crate::model::Word,
    start: f32,
    width: f32,
}
pub(super) struct Geometry {
    glyphs: Vec<Glyph>,
    spans: Vec<Span>,
    pub width: f32,
    pub height: f32,
    size: f32,
    timing: Timeline,
}
impl Geometry {
    pub fn new(
        item: &Item,
        font: &Font,
        style: &preferences::DesktopLyric,
        window: &Window,
    ) -> Self {
        let size = style.font_size;
        let text = item.line.text.replace(['\r', '\n'], " ");
        let runs = crate::typography::runs(&text, font.clone(), rgb(tokens::WHITE).into());
        let shaped = window
            .text_system()
            .shape_line(text.into(), px(size), &runs, None);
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
        } + 8.;
        let baseline = px(if style.background_mask {
            size * 0.75 + (ascent - descent) / 2.
        } else {
            ascent
        });
        let mut spans = Vec::new();
        let mut ranges = Vec::new();
        let mut offset = 0;
        for word in &item.line.words {
            if word.text.is_empty() {
                continue;
            }
            if let Some(start) = item
                .line
                .text
                .get(offset..)
                .and_then(|t| t.find(&word.text))
                .map(|i| i + offset)
            {
                let end = start + word.text.len();
                let x = f32::from(shaped.x_for_index(start));
                spans.push(Span {
                    word: word.clone(),
                    start: x + padding,
                    width: f32::from(shaped.x_for_index(end)) - x,
                });
                ranges.push(start..end);
                offset = end;
            }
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
        let timing = Timeline::new(
            spans
                .iter()
                .map(|span| content::sweep_range(&span.word, item.line.time)),
        );
        Self {
            glyphs,
            spans,
            width: f32::from(shaped.width) + padding * 2.,
            height,
            size,
            timing,
        }
    }
    pub fn wake(&self, item: &Item, style: &preferences::DesktopLyric, position: f64) -> Wake {
        if item.timed(style) && style.played != style.unplayed {
            self.timing.wake(position)
        } else {
            Wake::Idle
        }
    }
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        pose: Pose,
        item: &Item,
        style: &preferences::DesktopLyric,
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
            let timed = item.timed(style);
            let span = glyph.word.and_then(|i| self.spans.get(i)).filter(|_| timed);
            let solid = if item.next && !item.placeholder {
                style.unplayed
            } else {
                style.played
            };
            let paint = |window: &mut Window, color| {
                let _ = window.paint_glyph(
                    at,
                    glyph.font,
                    glyph.id,
                    px(self.size * pose.scale),
                    tint(color, pose.opacity),
                );
            };
            // Both desktop lyric shadows use their independent stroke color.
            // A sampled Gaussian kernel keeps their geometry tied to native glyphs.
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
            let Some(span) = span else {
                paint(window, solid);
                continue;
            };
            let p = content::sweep(&span.word, item.line.time, position);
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
                    let a = (style.unplayed >> shift & 255u32) as f32;
                    let b = (style.played >> shift & 255u32) as f32;
                    (a + (b - a) * progress).round() as u32
                };
                let color = mix(16) << 16 | mix(8) << 8 | mix(0);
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

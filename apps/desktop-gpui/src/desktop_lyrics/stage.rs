use super::text::Geometry;
use super::{
    DesktopLyric,
    content::{self, Item},
    timing::Wake,
};
use crate::{lyric_clock::LyricClock, preferences};
use gpui_kit::{base::motion::Easing, *};
use std::{rc::Rc, time::Instant};

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub y: f32,
    pub scale: f32,
    pub opacity: f32,
}
impl Pose {
    fn mix(self, target: Self, t: f32) -> Self {
        Self {
            y: self.y + (target.y - self.y) * t,
            scale: self.scale + (target.scale - self.scale) * t,
            opacity: self.opacity + (target.opacity - self.opacity) * t,
        }
    }
}
struct Row {
    item: Item,
    geometry: Rc<Geometry>,
    from: Pose,
    target: Pose,
    activated: f64,
}
#[derive(Default)]
pub(super) struct Stage {
    rows: Vec<Row>,
    changed: Option<Instant>,
    font: Option<Font>,
    size: f32,
    masked: bool,
}
impl Stage {
    pub fn seek(&mut self, position: f64) {
        for row in &mut self.rows {
            row.activated = position;
        }
    }
    pub fn render(
        &mut self,
        items: &[Item],
        style: &preferences::DesktopLyric,
        font: Font,
        clock: LyricClock<'_>,
        window: &mut Window,
        cx: &mut Context<DesktopLyric>,
    ) -> (Div, Wake) {
        let now = Instant::now();
        let position = clock.at(now);
        let duration = if style.animation && !cx.reduce_motion() {
            0.4
        } else {
            0.
        };
        let progress = self.changed.map_or(1., |start| {
            if duration == 0. {
                1.
            } else {
                (now.duration_since(start).as_secs_f32() / duration).min(1.)
            }
        });
        let progress = Easing::CubicBezier {
            x1: 0.55,
            y1: 0.,
            x2: 0.1,
            y2: 1.,
        }
        .sample(progress);
        self.rows
            .retain(|row| row.target.opacity > 0. || progress < 1.);
        let reset = self.font.as_ref() != Some(&font)
            || self.size != style.font_size
            || self.masked != style.background_mask;
        let mut visible = self.rows.iter().filter(|row| row.target.opacity > 0.);
        let changed = reset
            || items.iter().any(|item| {
                visible
                    .next()
                    .is_none_or(|row| !row.item.same_presentation(item))
            })
            || visible.next().is_some();
        if changed {
            // First content enters like any new line. Only restyling existing
            // content or reduced motion should settle without a transition.
            let settle = duration == 0. || (reset && self.font.is_some());
            let mut old = std::mem::take(&mut self.rows);
            for row in &mut old {
                row.from = row.from.mix(row.target, progress);
            }
            for item in items {
                let found = old.iter().position(|row| row.item.same_line(item));
                let retained = found.map(|i| old.remove(i));
                let geometry = retained.as_ref().filter(|_| !reset).map_or_else(
                    || Rc::new(Geometry::new(item, &font, style, window)),
                    |r| r.geometry.clone(),
                );
                let target = Pose {
                    y: if item.next {
                        (style.font_size * 1.6).round()
                    } else {
                        0.
                    },
                    scale: if item.next { 0.8 } else { 1. },
                    opacity: 1.,
                };
                let from = if settle {
                    target
                } else {
                    retained.as_ref().map_or(
                        Pose {
                            y: target.y + geometry.height,
                            opacity: 0.,
                            ..target
                        },
                        |r| r.from,
                    )
                };
                let activated = retained
                    .as_ref()
                    .filter(|row| row.item.next == item.next)
                    .map_or(position, |row| row.activated);
                self.rows.push(Row {
                    item: item.clone(),
                    geometry,
                    from,
                    target,
                    activated,
                });
            }
            if !settle {
                for mut row in old.into_iter().filter(|r| r.target.opacity > 0.).take(2) {
                    row.target = Pose {
                        y: row.from.y - row.geometry.height,
                        opacity: 0.,
                        ..row.from
                    };
                    self.rows.push(row);
                }
            }
            self.font = Some(font);
            self.size = style.font_size;
            self.masked = style.background_mask;
            self.changed = Some(now);
        }
        let progress = if changed && duration > 0. {
            0.
        } else {
            progress
        };
        let mut wake = if progress < 1. {
            Wake::Frame
        } else {
            Wake::Idle
        };
        let advancing = clock.playback.playing && position < clock.end();
        let width = f32::from(window.viewport_size().width);
        let mut stage = div()
            .absolute()
            .top(px(super::TOOLBAR_HEIGHT))
            .left_0()
            .w_full()
            .h(px(style.height() - super::TOOLBAR_HEIGHT));
        for row in &self.rows {
            let mut pose = row.from.mix(row.target, progress);
            // Bound the glyph atlas's font-size identities during repeated
            // transitions; preserve both settled sizes exactly.
            if pose.scale != 1. && pose.scale != 0.8 {
                pose.scale = (pose.scale * 2048.).round() / 2048.;
            }
            if pose.opacity <= 0. {
                continue;
            }
            let anchor = match row.item.alignment {
                preferences::LyricAlignment::Auto | preferences::LyricAlignment::Left => 24.,
                preferences::LyricAlignment::Center => width / 2.,
                preferences::LyricAlignment::Right => width - 24.,
            };
            let left = anchor * (1. - pose.scale) + 24. * pose.scale;
            let available = (width - 48.).max(0.);
            let overflow = (row.geometry.width - available).max(0.);
            if advancing {
                wake = wake.merge(row.geometry.wake(&row.item, style, position));
                if overflow > 0.5 && !row.item.placeholder {
                    wake = wake.merge(Wake::during(
                        content::scroll_range(
                            row.activated,
                            row.item.line.time,
                            row.item.line.end_time.unwrap_or(row.item.line.time),
                        ),
                        position,
                    ));
                }
            }
            let x = if overflow > 0.5 && !row.item.placeholder {
                -overflow
                    * content::scroll_progress(
                        position,
                        row.activated,
                        row.item.line.time,
                        row.item.line.end_time.unwrap_or(row.item.line.time),
                    )
            } else {
                match row.item.alignment {
                    preferences::LyricAlignment::Auto | preferences::LyricAlignment::Left => 0.,
                    preferences::LyricAlignment::Center => (available - row.geometry.width) / 2.,
                    preferences::LyricAlignment::Right => available - row.geometry.width,
                }
            };
            let geometry = row.geometry.clone();
            let item = row.item.clone();
            let style = style.clone();
            stage = stage.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let origin = bounds.origin + point(px(x * pose.scale), px(4. * pose.scale));
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            geometry.paint(origin, pose, &item, &style, position, window);
                        });
                    },
                )
                .absolute()
                .left(px(left))
                .top(px(pose.y + row.geometry.height * (1. - pose.scale) / 2.))
                .w(px(available * pose.scale))
                .h(px(row.geometry.height * pose.scale)),
            );
        }
        (stage, wake)
    }
}

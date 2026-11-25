use super::{
    lyric_motion::{LineMotion, MotionFrame, Row, row_positions},
    *,
};
use crate::lyric_timing::Wake;
use crate::model::LyricLine;
use crate::theme::tokens;

#[derive(Default)]
struct Hover {
    inside: bool,
    pressed: bool,
}

#[derive(Default)]
struct Layout {
    lines: Arc<Vec<LyricLine>>,
    width: f32,
    height: f32,
    rows: Vec<Row>,
    motion: Vec<LineMotion>,
    moving: Vec<usize>,
    samples: Vec<(usize, f32, f32, f32, f32)>,
    samples_dirty: bool,
    active: Option<usize>,
    frame: Option<Instant>,
    position: f64,
    offset_ms: i32,
    seek_revision: u64,
    scroll: f32,
    scrolled: Option<Instant>,
    dirty: bool,
    reset: Option<Task<()>>,
    style: crate::preferences::LyricStyle,
    karaoke: super::lyric_text::Cache,
    plain: Vec<[super::lyric_text::PlainCache; 3]>,
    font_revision: u64,
    measured_sizes: (f32, f32),
}

impl Layout {
    fn advance_frame(
        &mut self,
        dt: f32,
        active: Option<usize>,
        seek: bool,
        reduced: bool,
        height: f32,
    ) -> bool {
        self.advance(dt);
        if self.height != height {
            self.height = height;
            self.dirty = true;
        }
        if active != self.active || self.dirty || seek {
            self.retarget(active, seek || reduced);
        }
        self.advance(0.)
    }

    fn retarget(&mut self, active: Option<usize>, immediate: bool) {
        let targets = row_positions(
            &self.rows,
            active,
            self.height * self.style.align_position,
            self.scroll,
        );
        let mut delay = 0.;
        let mut step = if self.scrolled.is_some() { 0. } else { 0.05 };
        for (i, (motion, y)) in self.motion.iter_mut().zip(targets).enumerate() {
            if immediate {
                *motion = LineMotion::new(y, active == Some(i), self.style.inactive_opacity);
            } else {
                motion.retarget(y, active == Some(i), delay);
            }
            if y + self.rows[i].height >= 0. {
                delay += step;
                if active.is_some_and(|index| i >= index) {
                    step /= 1.05;
                }
            }
        }
        self.active = active;
        self.dirty = false;
        self.moving.clear();
        if !immediate {
            self.moving.extend(0..self.motion.len());
        }
        self.samples_dirty = true;
    }

    fn advance(&mut self, dt: f32) -> bool {
        self.samples_dirty |= !self.moving.is_empty();
        if !self.moving.is_empty() {
            let frame = MotionFrame::new(dt, self.style);
            self.moving.retain(|&i| {
                self.motion[i].advance(
                    &frame,
                    self.active == Some(i),
                    !self.lines[i].words.is_empty(),
                )
            });
        }
        if self.samples_dirty {
            self.samples.clear();
            for (i, motion) in self.motion.iter().enumerate() {
                let y = motion.y();
                let height = self.rows[i].height;
                if y + height >= -100. && y <= self.height + 100. {
                    self.samples
                        .push((i, y, height, motion.scale(), motion.alpha));
                }
            }
            self.samples_dirty = false;
        }
        !self.moving.is_empty()
    }
}

pub(super) struct LyricView {
    client: Arc<Client>,
    playback: Playback,
    lyrics: Lyrics,
    ink: u32,
    geometry: [f32; 4],
    active: bool,
    visible: bool,
    wake: Option<(Instant, Task<()>)>,
    demand: Wake,
    layout: Entity<Layout>,
    _layout: Subscription,
    _updates: Task<()>,
    _visibility: Vec<Subscription>,
    _preferences: Subscription,
}

impl LyricView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let layout = cx.new(|_| Layout::default());
        let layout_subscription = cx.observe(&layout, |_, _, cx| cx.notify());
        let updates = client
            .updates
            .subscribe(crate::updates::PLAYBACK | crate::updates::LYRICS);
        let source = client.clone();
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                let playback = source.playback.lock().unwrap().clone();
                let lyrics = source.lyrics.lock().unwrap().clone();
                if this
                    .update(cx, |this, cx| {
                        let now = Instant::now();
                        let changed = !same_presentation(&this.playback, &playback)
                            || this.playback.seek_revision != playback.seek_revision
                            || (this.playback.at(now) - playback.at(now)).abs() > 0.5
                            || this.lyrics.revision != lyrics.revision;
                        this.playback = playback;
                        this.lyrics = lyrics;
                        if changed && this.active && this.visible {
                            cx.notify();
                        } else {
                            this.schedule_deadline(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            client,
            playback: Playback::default(),
            lyrics: Lyrics::default(),
            ink: 0,
            geometry: [0.; 4],
            active: false,
            visible: crate::visibility::is_visible(window, cx),
            wake: None,
            demand: Wake::Idle,
            layout,
            _layout: layout_subscription,
            _updates: task,
            _visibility: crate::visibility::observe(window, cx, |this, visible, cx| {
                this.visible = visible;
                if !visible {
                    this.wake = None;
                    this.layout.update(cx, |layout, _| {
                        layout.reset = None;
                        layout.frame = None;
                        layout.scroll = 0.;
                        layout.scrolled = None;
                        layout.dirty = true;
                    });
                } else if this.active {
                    cx.notify();
                }
            }),
            _preferences: crate::preferences::observe(
                crate::preferences::Scope::Player,
                cx,
                |this, cx| {
                    this.wake = None;
                    if this.active && this.visible {
                        cx.notify();
                    }
                },
            ),
        }
    }

    pub fn configure(
        &mut self,
        geometry: [f32; 4],
        ink: u32,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = self.geometry != geometry || self.ink != ink || self.active != active;
        self.geometry = geometry;
        self.ink = ink;
        self.active = active;
        if !active {
            self.wake = None;
        }
        if changed {
            cx.notify();
        }
    }

    pub fn deactivate(&mut self) {
        self.active = false;
        self.wake = None;
    }

    fn schedule(&mut self, wake: Wake, window: &mut Window, cx: &mut Context<Self>) {
        self.demand = wake;
        if self.active && self.visible && wake == Wake::Frame {
            window.request_animation_frame();
        }
        self.schedule_deadline(cx);
    }

    fn schedule_deadline(&mut self, cx: &mut Context<Self>) {
        let offset = cx
            .global::<crate::preferences::Preferences>()
            .lyric_offsets
            .get(&self.playback);
        let clock = crate::lyric_clock::LyricClock::new(&self.playback, offset);
        let next = match self.demand {
            Wake::At(position) if self.active && self.visible && self.playback.playing => {
                clock.deadline(position)
            }
            _ => None,
        };
        if next == self.wake.as_ref().map(|(deadline, _)| *deadline) {
            return;
        }
        self.wake = next.map(|deadline| {
            (
                deadline,
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(deadline.saturating_duration_since(Instant::now()))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.wake = None;
                        cx.notify();
                    });
                }),
            )
        });
    }

    fn panel(
        &self,
        left: f32,
        width: f32,
        height: f32,
        top: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Wake) {
        let panel_width = width - left - 80.;
        let panel_height = (height - top - 80.).max(1.);
        let style = cx.global::<crate::preferences::Preferences>().lyrics;
        let resolved = cx.global::<crate::preferences::fonts::ResolvedFonts>();
        let font_revision = resolved.revision;
        let fonts = resolved.lyrics.weighted(style.weight);
        let (font_size, secondary_size) = style.sizes(height);
        let text_width = panel_width - 2. * font_size;
        let layout = self.layout.clone();
        let offset = cx
            .global::<crate::preferences::Preferences>()
            .lyric_offsets
            .get(&self.playback);
        let clock = crate::lyric_clock::LyricClock::new(&self.playback, offset);
        let position = clock.at(Instant::now());
        let active = active_line(&self.lyrics.lines, position);
        let mut wake = line_wake(
            &self.lyrics.lines,
            position,
            clock.end(),
            self.playback.playing,
        );
        let changed = !Arc::ptr_eq(&layout.read(cx).lines, &self.lyrics.lines)
            || layout.read(cx).width != text_width
            || layout.read(cx).measured_sizes != (font_size, secondary_size)
            || layout.read(cx).style.weight != style.weight
            || layout.read(cx).style.translation != style.translation
            || layout.read(cx).style.romanization != style.romanization
            || layout.read(cx).font_revision != font_revision;
        if changed {
            let rows = layout_rows(
                &self.lyrics.lines,
                text_width,
                font_size,
                secondary_size,
                style,
                &fonts,
                window,
            );
            layout.update(cx, |layout, _| {
                *layout = Layout {
                    lines: self.lyrics.lines.clone(),
                    width: text_width,
                    height: panel_height,
                    motion: rows
                        .iter()
                        .map(|_| LineMotion::new(0., false, 0.2))
                        .collect(),
                    plain: rows.iter().map(|_| Default::default()).collect(),
                    rows,
                    position,
                    offset_ms: offset,
                    seek_revision: self.playback.seek_revision,
                    style,
                    font_revision,
                    measured_sizes: (font_size, secondary_size),
                    ..Default::default()
                };
                layout.retarget(active, true);
            });
        }
        let samples = layout.update(cx, |layout, cx| {
            if layout.style != style {
                layout.dirty = true;
                layout.style = style;
            }
            let now = Instant::now();
            let dt = layout
                .frame
                .map(|last| now.duration_since(last).as_secs_f32())
                .unwrap_or(0.);
            layout.frame = Some(now);
            let seek = layout.offset_ms != offset
                || layout.seek_revision != self.playback.seek_revision
                || (position - layout.position).abs() > dt as f64 + 0.5;
            layout.offset_ms = offset;
            layout.seek_revision = self.playback.seek_revision;
            layout.position = position;
            if layout.advance_frame(dt, active, seek, cx.reduce_motion(), panel_height) {
                wake = Wake::Frame;
            }
            std::mem::take(&mut layout.samples)
        });
        let scroll_layout = layout.clone();
        let mut panel = div()
            .relative()
            .w(px(panel_width))
            .h(px(panel_height))
            .overflow_hidden()
            .on_scroll(move |event, _, cx| {
                let delta = f32::from(event.delta.pixel_delta(px(font_size)).y);
                scroll_layout.update(cx, |layout, cx| {
                    let limit = layout
                        .rows
                        .last()
                        .map(|row| row.top + row.height)
                        .unwrap_or(0.);
                    layout.scroll = (layout.scroll - delta).clamp(-limit, limit);
                    let stamp = Instant::now();
                    layout.scrolled = Some(stamp);
                    layout.dirty = true;
                    cx.notify();
                    layout.reset = Some(cx.spawn(async move |layout, cx| {
                        cx.background_executor().timer(Duration::from_secs(5)).await;
                        let _ = layout.update(cx, |layout, cx| {
                            if layout.scrolled == Some(stamp) {
                                layout.scroll = 0.;
                                layout.scrolled = None;
                                layout.dirty = true;
                                cx.notify();
                            }
                        });
                    }));
                });
                cx.stop_propagation();
            });
        for &(index, y, row_height, scale, alpha) in &samples {
            if style.hide_played && active.is_some_and(|active| index < active) {
                continue;
            }
            let scale = if style.scale {
                super::lyric_motion::paint_scale(scale)
            } else {
                1.
            };
            let line = &self.lyrics.lines[index];
            let content_width = layout.read(cx).rows[index].width;
            let anchor = match style.alignment {
                crate::preferences::LyricAlignment::Left => 0.,
                crate::preferences::LyricAlignment::Center => 0.5,
                crate::preferences::LyricAlignment::Right => 1.,
            };
            let hover = window.use_keyed_state(("lyric-hover", index), cx, |_, _| Hover::default());
            let hover_alpha = motion::transition(
                (ElementId::from(("lyric", index)), "hover"),
                if hover.read(cx).inside { 0.14 } else { 0. },
                ease(350),
                window,
                cx,
            );
            let hover_scale = motion::transition(
                (ElementId::from(("lyric", index)), "hover-scale"),
                if hover.read(cx).pressed {
                    0.95
                } else if hover.read(cx).inside {
                    1.
                } else {
                    1.05
                },
                ease(350),
                window,
                cx,
            );
            let down = hover.clone();
            let up = hover.clone();
            let outside = hover.clone();
            let hover_width = (content_width + font_size * 0.9) * scale;
            let hover_height = (row_height - font_size * 0.5) * scale;
            let fade = edge_alpha((y + row_height / 2.) / panel_height);
            let time = clock.seek(line.time);
            let text_style = super::lyric_text::TextStyle {
                fonts: &fonts,
                width: content_width * scale,
                size: font_size * scale,
                weight: style.weight,
                ink: self.ink,
                opacity: fade,
                inactive: style.inactive_opacity,
                alignment: style.alignment,
                fade_width: style.word_fade_width,
            };
            let text = div()
                .relative()
                .w(px(content_width * scale))
                .when(
                    style.alignment == crate::preferences::LyricAlignment::Center,
                    |el| el.text_center(),
                )
                .when(
                    style.alignment == crate::preferences::LyricAlignment::Right,
                    |el| el.text_right(),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(
                            -font_size * 0.45 * scale + hover_width * (1. - hover_scale) / 2.
                        ))
                        .top(px(
                            -font_size * 0.09 * scale + hover_height * (1. - hover_scale) / 2.
                        ))
                        .w(px(hover_width * hover_scale))
                        .h(px(hover_height * hover_scale))
                        .rounded(px(8. * scale * hover_scale))
                        .bg(tint(self.ink, hover_alpha)),
                )
                .child(
                    if active == Some(index) && style.word_highlight && !line.words.is_empty() {
                        let (element, word_wake) = layout.update(cx, |layout, _| {
                            super::lyric_text::karaoke(
                                &mut layout.karaoke,
                                index,
                                line,
                                position,
                                text_style,
                                window,
                            )
                        });
                        if self.playback.playing && position < clock.end() {
                            wake = wake.merge(word_wake);
                        }
                        element
                    } else {
                        layout.update(cx, |layout, _| {
                            super::lyric_text::plain(
                                &mut layout.plain[index][0],
                                &line.text,
                                super::lyric_text::TextStyle {
                                    opacity: alpha * fade,
                                    ..text_style
                                },
                                1.25,
                                window,
                            )
                        })
                    },
                )
                .children(
                    crate::lyric_content::secondary_lines(
                        line,
                        style.translation,
                        style.romanization,
                    )
                    .enumerate()
                    .map(|(secondary, (_, text))| {
                        layout.update(cx, |layout, _| {
                            super::lyric_text::plain(
                                &mut layout.plain[index][secondary + 1],
                                text,
                                super::lyric_text::TextStyle {
                                    size: secondary_size * scale,
                                    opacity: style.inactive_opacity * fade,
                                    ..text_style
                                },
                                1.5,
                                window,
                            )
                        })
                    }),
                );
            panel = panel.child(
                div()
                    .absolute()
                    .left(px(panel_width * (1. - scale) * anchor))
                    .top(px(y + row_height * (1. - scale) / 2.))
                    .w(px(panel_width * scale))
                    .h(px(row_height * scale))
                    .px(px(font_size * scale))
                    .py(px(font_size * 0.4 * scale))
                    .text_size(px(font_size * scale))
                    .line_height(px(font_size * 1.25 * scale))
                    .font_weight(FontWeight(style.weight))
                    .flex()
                    .when(
                        style.alignment == crate::preferences::LyricAlignment::Center,
                        |el| el.justify_center(),
                    )
                    .when(
                        style.alignment == crate::preferences::LyricAlignment::Right,
                        |el| el.justify_end(),
                    )
                    .items_start()
                    .child(
                        div()
                            .id(("lyric", index))
                            .cursor_pointer()
                            .child(text)
                            .on_hover(move |value, _, cx| {
                                hover.update(cx, |hover, cx| {
                                    hover.inside = *value;
                                    if !value {
                                        hover.pressed = false;
                                    }
                                    cx.notify();
                                })
                            })
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                down.update(cx, |state, cx| {
                                    state.pressed = true;
                                    cx.notify();
                                });
                            })
                            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                                up.update(cx, |state, cx| {
                                    state.pressed = false;
                                    cx.notify();
                                });
                            })
                            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                                outside.update(cx, |state, cx| {
                                    state.pressed = false;
                                    cx.notify();
                                });
                            })
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.client.send(Command::Seek(time))
                            })),
                    ),
            );
        }
        layout.update(cx, |layout, _| layout.samples = samples);
        (panel, wake)
    }
}

impl Render for LyricView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::LYRIC);
        if !crate::visibility::is_visible(window, cx) {
            self.wake = None;
            return div();
        }
        let [left, width, height, top] = self.geometry;
        let (panel, wake) = self.panel(left, width, height, top, window, cx);
        self.schedule(wake, window, cx);
        panel
    }
}

impl PlayerView {
    pub(super) fn lyric_panel(
        &self,
        left: f32,
        width: f32,
        height: f32,
        top: f32,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.lyric_view.update(cx, |view, cx| {
            view.configure([left, width, height, top], self.ink, self.full, cx)
        });
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width - left - 80.))
            .h(px((height - top - 80.).max(1.)))
            .child(self.lyric_view.clone())
    }
}

fn line_wake(lines: &[LyricLine], position: f64, end: f64, playing: bool) -> Wake {
    if !playing || position >= end {
        return Wake::Idle;
    }
    lines
        .get(lines.partition_point(|line| line.time <= position))
        .filter(|line| line.time < end)
        .map_or(Wake::Idle, |line| Wake::At(line.time))
}

fn edge_alpha(position: f32) -> f32 {
    match position {
        p if p < 0.05 => (p / 0.05 * 0.6).max(0.),
        p if p < 0.1 => 0.6 + (p - 0.05) / 0.05 * 0.4,
        p if p <= 0.75 => 1.,
        p if p < 0.85 => 1. - (p - 0.75) / 0.1 * 0.4,
        p => ((1. - p) / 0.15 * 0.6).max(0.),
    }
}

fn layout_rows(
    lines: &[LyricLine],
    width: f32,
    font_size: f32,
    secondary_size: f32,
    style: crate::preferences::LyricStyle,
    fonts: &crate::preferences::fonts::LyricFonts,
    window: &Window,
) -> Vec<Row> {
    let measure = |text: &str, size: f32, line_height: f32| {
        crate::typography::paragraphs(
            text,
            fonts,
            px(size),
            rgb(tokens::WHITE).into(),
            px(width),
            window,
        )
        .map(|lines| {
            let height = lines
                .iter()
                .map(|line| line.wrap_boundaries.len() + 1)
                .sum::<usize>() as f32
                * size
                * line_height;
            // Fit the hover surface to the widest visual row, including
            // translations. Rounded-up width avoids rewrapping at subpixels.
            let content_width = lines
                .iter()
                .map(|line| {
                    let mut start = 0.;
                    line.wrap_boundaries
                        .iter()
                        .map(|boundary| {
                            f32::from(
                                line.unwrapped_layout.runs[boundary.run_ix].glyphs
                                    [boundary.glyph_ix]
                                    .position
                                    .x,
                            )
                        })
                        .chain([f32::from(line.unwrapped_layout.width)])
                        .map(|end| {
                            let advance = end - start;
                            start = end;
                            advance
                        })
                        .fold(0., f32::max)
                })
                .fold(0., f32::max)
                .ceil()
                .min(width);
            (content_width, height)
        })
        .unwrap_or((width, size * line_height))
    };
    let mut top = 0.;
    lines
        .iter()
        .map(|line| {
            let (mut width, mut height) = measure(&line.text, font_size, 1.25);
            height += font_size * 0.8;
            for (_, text) in
                crate::lyric_content::secondary_lines(line, style.translation, style.romanization)
            {
                let (secondary_width, secondary_height) = measure(text, secondary_size, 1.5);
                width = width.max(secondary_width);
                height += secondary_height;
            }
            // DOM offsetHeight rounds the measured row to a whole CSS pixel.
            let height = height.round();
            let row = Row { top, height, width };
            top += height;
            row
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Layout, LineMotion, LyricLine, Row, row_positions};
    #[test]
    fn plain_line_deadlines_handle_intro_pause_end_and_backward_seek() {
        use crate::lyric_timing::Wake;
        let lines = [2., 5., 8.].map(|time| LyricLine {
            time,
            end_time: None,
            text: "plain".into(),
            translated: None,
            roman: None,
            words: Vec::new(),
        });
        assert_eq!(super::line_wake(&lines, -0.5, 10., true), Wake::At(2.));
        assert_eq!(super::line_wake(&lines, 2., 10., true), Wake::At(5.));
        assert_eq!(super::line_wake(&lines, 8., 10., true), Wake::Idle);
        assert_eq!(super::line_wake(&lines, 4.9, 10., true), Wake::At(5.));
        assert_eq!(super::line_wake(&lines, 4.9, 10., false), Wake::Idle);
        assert_eq!(super::line_wake(&lines, 5., 8., true), Wake::Idle);
        assert_eq!(super::line_wake(&lines, 10., 10., true), Wake::Idle);
    }
    use std::sync::Arc;

    #[test]
    fn settled_lyrics_reuse_visible_samples_and_cascade_matches_full_integration() {
        let count = 1000;
        let lines = Arc::new(
            (0..count)
                .map(|i| LyricLine {
                    time: i as f64,
                    end_time: None,
                    text: String::new(),
                    translated: None,
                    roman: None,
                    words: vec![],
                })
                .collect(),
        );
        let mut layout = Layout {
            lines,
            rows: (0..count)
                .map(|i| Row {
                    top: i as f32 * 70.,
                    height: 70.,
                    width: 400.,
                })
                .collect(),
            motion: (0..count)
                .map(|_| LineMotion::new(0., false, 0.2))
                .collect(),
            height: 600.,
            ..Default::default()
        };
        layout.retarget(Some(5), true);
        assert!(!layout.advance(0.));
        assert!(layout.samples.len() <= 14);
        let ptr = layout.samples.as_ptr();
        let capacity = layout.samples.capacity();
        for _ in 0..600 {
            assert!(!layout.advance(1. / 60.));
        }
        assert_eq!(layout.samples.as_ptr(), ptr);
        assert_eq!(layout.samples.capacity(), capacity);
        let mut expected: Vec<_> = layout
            .motion
            .iter()
            .map(|m| LineMotion::new(m.y(), m.scale() == 1., 0.2))
            .collect();
        layout.retarget(Some(6), false);
        let targets = row_positions(&layout.rows, Some(6), layout.height * 0.35, 0.);
        let (mut delay, mut step) = (0., 0.05);
        for (i, (motion, y)) in expected.iter_mut().zip(targets).enumerate() {
            motion.retarget(y, i == 6, delay);
            if y + 70. >= 0. {
                delay += step;
                if i >= 6 {
                    step /= 1.05;
                }
            }
        }
        for frame in 0..600 {
            let moving = layout.advance(1. / 60.);
            for (i, reference) in expected.iter_mut().enumerate() {
                reference.advance(
                    &super::MotionFrame::new(1. / 60., Default::default()),
                    i == 6,
                    false,
                );
                assert!(
                    (layout.motion[i].y() - reference.y()).abs() < 0.001,
                    "frame {frame}, row {i}"
                );
                assert!((layout.motion[i].alpha - reference.alpha).abs() < 0.001);
            }
            if frame == 599 {
                assert!(!moving);
            }
        }
        layout.retarget(Some(900), true);
        assert!(!layout.advance(0.));
        assert!(layout.samples.iter().any(|s| s.0 == 900));
        assert!(layout.samples.len() <= 14);
    }
    #[test]
    fn new_target_does_not_consume_time_spent_idle() {
        // `advance` reads `lines[i].words` to decide whether a row animates per
        // word, so the fixture has to carry the same number of lines as rows.
        let lines = Arc::new(
            (0..2)
                .map(|i| LyricLine {
                    time: i as f64,
                    end_time: None,
                    text: String::new(),
                    translated: None,
                    roman: None,
                    words: vec![],
                })
                .collect(),
        );
        let mut layout = Layout {
            lines,
            rows: vec![
                Row {
                    top: 0.,
                    height: 70.,
                    width: 400.,
                },
                Row {
                    top: 70.,
                    height: 70.,
                    width: 400.,
                },
            ],
            motion: vec![
                LineMotion::new(0., false, 0.2),
                LineMotion::new(0., false, 0.2),
            ],
            height: 600.,
            ..Default::default()
        };
        layout.retarget(Some(0), true);
        let before = layout.motion[0].y();
        assert!(layout.advance_frame(30., Some(1), false, false, 600.));
        assert!((layout.motion[0].y() - before).abs() < 0.001);
        layout.advance_frame(1. / 60., Some(1), false, false, 600.);
        assert!((layout.motion[0].y() - before).abs() > 0.001);
    }
}

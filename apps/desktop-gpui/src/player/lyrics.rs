use super::{
    lyric_motion::{LineMotion, MotionFrame, Row, blur_radius_half_pixels, row_positions},
    lyric_text::{self, MAX_DISPLAY_BYTES},
    *,
};
use crate::lyric_timing::Wake;
use crate::{lyric_content::LyricLine, service_adapter::Lyrics};
use std::collections::HashMap;

type RowSample = (usize, f32, f32, f32, f32);
mod layout;
mod timing;

use layout::{
    PartLayout, RowText, SpeakerLayout, WrapPlans, lane, measure_rows, row_text, speakers,
};
use timing::{ActiveRows, LineTimeline};

struct Frame<'a> {
    panel_width: f32,
    panel_height: f32,
    style: crate::preferences::LyricStyle,
    font_revision: u64,
    fonts: crate::preferences::fonts::LyricFonts,
    font_size: f32,
    secondary_size: f32,
    text_width: f32,
    offset: i32,
    clock: crate::lyric_clock::LyricClock<'a>,
    position: f64,
}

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
    sample_candidates: Vec<usize>,
    samples: Vec<RowSample>,
    samples_dirty: bool,
    timeline: LineTimeline,
    active: ActiveRows,
    frame: Option<Instant>,
    position: f64,
    offset_ms: i32,
    seek_revision: u64,
    scroll: f32,
    scroll_extent: f32,
    scrolled: Option<Instant>,
    hovering: bool,
    dirty: bool,
    reset: Option<Task<()>>,
    style: crate::preferences::LyricStyle,
    karaoke: HashMap<(usize, usize), super::lyric_text::Cache>,
    wraps: WrapPlans,
    plain: HashMap<(usize, usize), super::lyric_text::PlainCache>,
    font_revision: u64,
    measured_sizes: (f32, f32),
    speakers: SpeakerLayout,
    parts: Vec<Vec<PartLayout>>,
}

impl Layout {
    fn advance_frame(
        &mut self,
        dt: f32,
        active: ActiveRows,
        seek: bool,
        reduced: bool,
        height: f32,
    ) -> bool {
        self.advance_motion(dt);
        if self.height != height {
            self.height = height;
            self.dirty = true;
        }
        if active.changed_from(self.active) || self.dirty || seek {
            self.retarget(active, seek || reduced);
            self.advance_motion(0.);
        }
        self.active = active;
        self.sample_visible_rows();
        !self.moving.is_empty()
    }

    fn retarget(&mut self, active: ActiveRows, immediate: bool) {
        let first = active.layout_anchor();
        let rows = &self.rows;
        let timeline = &self.timeline;
        let anchors = first.into_iter().flat_map(|first| {
            (first..=active.anchor.unwrap_or(first)).filter(move |&index| {
                rows[index].group == rows[first].group
                    && (index == first || active.contains(index, timeline))
            })
        });
        let targets = row_positions(
            &self.rows,
            anchors,
            self.height * self.style.align_position,
            self.scroll,
        );
        let mut delay = 0.;
        let mut step = if self.scrolled.is_some() { 0. } else { 0.05 };
        let mut previous_group = None;
        let mut group_delay = 0.;
        self.moving.clear();
        self.sample_candidates.clear();
        for (i, (motion, y)) in self.motion.iter_mut().zip(targets).enumerate() {
            let group = self.rows[i].group;
            let new_group = previous_group != Some(group);
            if new_group {
                group_delay = delay;
            }
            let singing = active.contains(i, &self.timeline);
            let height = self.rows[i].height;
            let target_visible = y + height >= -100. && y <= self.height + 100.;
            let was_visible = self
                .samples
                .binary_search_by_key(&i, |sample| sample.0)
                .is_ok();
            if immediate {
                motion.snap_to(y, singing, self.style.inactive_opacity);
            } else {
                motion.retarget(y, singing, group_delay);
            }
            let (minimum_y, maximum_y) = motion.y_bounds(self.style);
            let can_enter_viewport = minimum_y <= self.height + 100. && maximum_y + height >= -100.;
            let candidate = target_visible || was_visible || singing || can_enter_viewport;
            if !immediate && candidate {
                self.moving.push(i);
            } else if !candidate {
                motion.snap_to(y, singing, self.style.inactive_opacity);
            }
            if candidate {
                self.sample_candidates.push(i);
            }
            if new_group && y + self.rows[i].height >= 0. {
                delay += step;
                if active
                    .anchor
                    .is_some_and(|index| group >= self.rows[index].group)
                {
                    step /= 1.05;
                }
            }
            previous_group = Some(group);
        }
        self.active = active;
        self.dirty = false;
        self.samples_dirty = true;
    }

    fn advance_motion(&mut self, dt: f32) {
        self.samples_dirty |= !self.moving.is_empty();
        if !self.moving.is_empty() {
            let frame = MotionFrame::new(dt, self.style);
            self.moving.retain(|&i| {
                self.motion[i].advance(
                    &frame,
                    self.active.contains(i, &self.timeline),
                    !self.lines[i].words.is_empty(),
                )
            });
        }
    }

    fn sample_visible_rows(&mut self) {
        if self.samples_dirty {
            self.samples.clear();
            for &i in &self.sample_candidates {
                let motion = &self.motion[i];
                let y = motion.y();
                let height = self.rows[i].height;
                if y + height >= -100. && y <= self.height + 100. {
                    self.samples
                        .push((i, y, height, motion.scale(), motion.alpha));
                }
            }
            let visible = |index: usize| {
                self.samples
                    .binary_search_by_key(&index, |sample| sample.0)
                    .is_ok()
            };
            self.plain.retain(|&(index, _), _| visible(index));
            self.karaoke.retain(|&(index, _), _| visible(index));
            self.samples_dirty = false;
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct LyricGeometry {
    width: f32,
    height: f32,
    viewport_height: f32,
}

pub(super) struct LyricView {
    client: Arc<Client>,
    playback: Arc<Playback>,
    lyrics: Arc<Lyrics>,
    ink: u32,
    geometry: LyricGeometry,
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
                let snapshot = source.state.snapshot();
                let playback = snapshot.playback.clone();
                let lyrics = snapshot.lyrics.clone();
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
            playback: Arc::new(Playback::default()),
            lyrics: Arc::new(Lyrics::default()),
            ink: 0,
            geometry: LyricGeometry::default(),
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
                crate::preferences::Scope::PlayerLyrics,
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
        geometry: LyricGeometry,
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

    fn frame(&self, cx: &App) -> Frame<'_> {
        let LyricGeometry {
            width: panel_width,
            height: panel_height,
            viewport_height,
        } = self.geometry;
        let preferences = cx.global::<crate::preferences::Preferences>();
        let style = preferences.lyrics;
        let resolved = cx.global::<crate::preferences::fonts::ResolvedFonts>();
        let fonts = resolved.lyrics.weighted(style.weight);
        let (font_size, secondary_size) = style.sizes(viewport_height);
        let offset = preferences.lyric_offsets.get(&self.playback);
        let clock = crate::lyric_clock::LyricClock::new(&self.playback, offset);
        let position = clock.at(Instant::now());
        Frame {
            panel_width,
            panel_height,
            style,
            font_revision: resolved.revision,
            fonts,
            font_size,
            secondary_size,
            text_width: (panel_width - 2. * font_size).max(1.),
            offset,
            clock,
            position,
        }
    }

    fn prepare_layout(
        &self,
        frame: &Frame<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<RowSample>, Wake) {
        let layout = &self.layout;
        let changed = !Arc::ptr_eq(&layout.read(cx).lines, &self.lyrics.lines)
            || layout.read(cx).width != frame.text_width
            || layout.read(cx).measured_sizes != (frame.font_size, frame.secondary_size)
            || layout.read(cx).style.weight != frame.style.weight
            || layout.read(cx).style.auto_timing != frame.style.auto_timing
            || layout.read(cx).style.balanced_wrap != frame.style.balanced_wrap
            || layout.read(cx).style.translation != frame.style.translation
            || layout.read(cx).style.romanization != frame.style.romanization
            || layout.read(cx).style.show_ruby != frame.style.show_ruby
            || layout.read(cx).style.show_word_romanization != frame.style.show_word_romanization
            || layout.read(cx).style.background_always_below != frame.style.background_always_below
            || layout.read(cx).font_revision != frame.font_revision;
        if changed {
            let lines = &self.lyrics.lines;
            let timeline = LineTimeline::new(lines);
            let speakers = speakers(lines);
            let (rows, wraps, parts) = measure_rows(lines, &timeline, frame, speakers, window);
            let scroll_extent = rows
                .iter()
                .fold(0f32, |end, row| end.max(row.top + row.height));
            layout.update(cx, |layout, _| {
                *layout = Layout {
                    lines: self.lyrics.lines.clone(),
                    width: frame.text_width,
                    height: frame.panel_height,
                    motion: rows
                        .iter()
                        .map(|_| LineMotion::new(0., false, 0.2))
                        .collect(),
                    wraps,
                    rows,
                    scroll_extent,
                    position: frame.position,
                    offset_ms: frame.offset,
                    seek_revision: self.playback.seek_revision,
                    style: frame.style,
                    font_revision: frame.font_revision,
                    measured_sizes: (frame.font_size, frame.secondary_size),
                    speakers,
                    parts,
                    timeline,
                    ..Default::default()
                };
                let active = layout.timeline.at(&layout.lines, frame.position);
                layout.retarget(active, true);
            });
        }
        layout.update(cx, |layout, cx| {
            if layout.style != frame.style {
                layout.dirty = true;
                layout.style = frame.style;
            }
            let now = Instant::now();
            let dt = layout
                .frame
                .map(|last| now.duration_since(last).as_secs_f32())
                .unwrap_or(0.);
            layout.frame = Some(now);
            let seek = layout.offset_ms != frame.offset
                || layout.seek_revision != self.playback.seek_revision
                || (frame.position - layout.position).abs() > dt as f64 + 0.5;
            layout.offset_ms = frame.offset;
            layout.seek_revision = self.playback.seek_revision;
            layout.position = frame.position;
            let active = layout.timeline.at(&layout.lines, frame.position);
            let mut wake = active.wake(&layout.lines, frame.clock.end(), self.playback.playing);
            if layout.advance_frame(dt, active, seek, cx.reduce_motion(), frame.panel_height) {
                wake = Wake::Frame;
            }
            (std::mem::take(&mut layout.samples), wake)
        })
    }

    fn scroll_panel(&self, frame: &Frame<'_>) -> Stateful<Div> {
        let scroll_layout = self.layout.clone();
        let hover_layout = self.layout.clone();
        let hover_exit_layout = hover_layout.clone();
        let font_size = frame.font_size;
        div()
            .id("player-lyrics-scroll-panel")
            .relative()
            .w(px(frame.panel_width))
            .h(px(frame.panel_height))
            .overflow_hidden()
            .on_mouse_move(move |_, _, cx| {
                hover_layout.update(cx, |layout, cx| {
                    if !layout.hovering {
                        layout.hovering = true;
                        cx.notify();
                    }
                });
            })
            .on_mouse_exit(move |_, _, cx| {
                hover_exit_layout.update(cx, |layout, cx| {
                    if layout.hovering {
                        layout.hovering = false;
                        cx.notify();
                    }
                });
            })
            .on_scroll(move |event, _, cx| {
                let delta = f32::from(event.delta.pixel_delta(px(font_size)).y);
                scroll_layout.update(cx, |layout, cx| {
                    let limit = layout.scroll_extent;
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
            })
    }

    fn line(
        &self,
        sample: RowSample,
        frame: &Frame<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Wake) {
        let (index, y, row_height, scale, alpha) = sample;
        let layout = &self.layout;
        let mut wake = Wake::Idle;
        let scale = if frame.style.scale {
            super::lyric_motion::paint_scale(scale)
        } else {
            1.
        };
        let line = &self.lyrics.lines[index];
        let (
            lane_count,
            lane_left,
            lane_width,
            content_width,
            active,
            active_anchor,
            blur_suppressed,
            row_top,
            part_layouts,
        ) = {
            let measured = layout.read(cx);
            let speakers = measured.speakers;
            let (lane_left, lane_width) = lane(line.speaker, speakers, frame.text_width);
            (
                speakers.count,
                lane_left,
                lane_width,
                measured.rows[index].width,
                measured.active.contains(index, &measured.timeline),
                measured.active.layout_anchor().unwrap_or(index),
                measured.scrolled.is_some() || measured.hovering,
                measured.rows[index].top,
                measured.parts[index].clone(),
            )
        };
        let alignment = if lane_count > 2
            && line.speaker.is_some()
            && frame.style.alignment == crate::preferences::LyricAlignment::Auto
        {
            crate::preferences::LyricAlignment::Left
        } else {
            crate::lyric_content::alignment(line, frame.style.alignment)
        };
        let anchor = match alignment {
            crate::preferences::LyricAlignment::Auto | crate::preferences::LyricAlignment::Left => {
                0.
            }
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
        let content_left = frame.font_size + lane_left + (lane_width - content_width) * anchor;
        let (hover_left, hover_top, hover_width, hover_height) =
            hover_bounds(content_left, content_width, row_height, frame.font_size);
        let fade = edge_alpha((y + row_height / 2.) / frame.panel_height);
        let time = frame.clock.seek(line.time);
        let blur_half_pixels = if frame.style.blur && !blur_suppressed && !active {
            blur_radius_half_pixels(index.abs_diff(active_anchor))
        } else {
            0
        };
        let blend_mode = frame.style.blend_mode.index() as u8;
        let text_style = super::lyric_text::TextStyle {
            fonts: &frame.fonts,
            width: lane_width,
            size: frame.font_size,
            weight: frame.style.weight,
            ink: self.ink,
            opacity: fade,
            inactive: frame.style.inactive_opacity,
            alignment,
            fade_width: frame.style.word_fade_width,
            wrap: &[],
            word_highlight: frame.style.word_highlight,
            float_animation: frame.style.float_animation,
            emphasize_effect: frame.style.emphasize_effect,
            show_ruby: frame.style.show_ruby,
            show_word_romanization: frame.style.show_word_romanization,
            reduced_motion: cx.reduce_motion(),
        };
        let mut text = div()
            .absolute()
            .left(px(frame.font_size))
            .top(px(0.))
            .w(px(frame.text_width))
            .h(px(row_height))
            .relative();
        let animate = self.playback.playing && frame.position < frame.clock.end();
        for (part_index, part) in row_text(line, frame.style).enumerate() {
            let (size, line_height) = part.metrics(frame.font_size, frame.secondary_size);
            let (timed, estimate_end, opacity, effects) = match part {
                RowText::Main(line) => (
                    uses_karaoke(frame.style, active, line).then_some(line.into()),
                    frame.style.auto_timing.then(|| {
                        self.lyrics
                            .lines
                            .get(index + 1)
                            .map_or(self.playback.duration, |next| next.time)
                    }),
                    if active { fade } else { alpha * fade },
                    active,
                ),
                RowText::Background(subline, _) => (
                    uses_timed_subline(frame.style, subline)
                        .then(|| lyric_text::TimedText::from_subline(subline)),
                    None,
                    alpha * frame.style.inactive_opacity * fade,
                    true,
                ),
                RowText::Auxiliary(_, _) => (
                    None,
                    None,
                    alpha * frame.style.inactive_opacity * fade,
                    false,
                ),
            };
            let (element, part_wake) = layout.update(cx, |layout, _| {
                let key = (index, part_index);
                // Plain main text follows the whole-line motion when the
                // active row has no timed rendering.
                let opacity = if timed.is_none() && matches!(part, RowText::Main(_)) {
                    alpha * fade
                } else {
                    opacity
                };
                let part_alignment = if lane_count > 2
                    && part.speaker().is_some()
                    && frame.style.alignment == crate::preferences::LyricAlignment::Auto
                {
                    crate::preferences::LyricAlignment::Left
                } else {
                    crate::lyric_content::alignment_for_speaker(
                        part.speaker(),
                        frame.style.alignment,
                    )
                };
                let style = lyric_text::TextStyle {
                    wrap: layout.wraps.get(&key).map_or(&[], Vec::as_slice),
                    width: part_layouts[part_index].width,
                    size,
                    opacity,
                    alignment: part_alignment,
                    word_highlight: effects && text_style.word_highlight,
                    float_animation: effects && text_style.float_animation,
                    emphasize_effect: effects && text_style.emphasize_effect,
                    ..text_style
                };
                if let Some(timed) = timed {
                    let (element, wake) = lyric_text::karaoke(
                        layout.karaoke.entry(key).or_default(),
                        lyric_text::KaraokeFrame {
                            index,
                            line: timed,
                            estimate_end,
                            position: frame.position,
                            style,
                            line_height_ratio: line_height,
                        },
                        window,
                    );
                    let animates =
                        style.word_highlight || style.float_animation || style.emphasize_effect;
                    (element, if animates { wake } else { Wake::Idle })
                } else {
                    (
                        lyric_text::plain(
                            layout.plain.entry(key).or_default(),
                            part.text(),
                            style,
                            line_height,
                            window,
                        ),
                        Wake::Idle,
                    )
                }
            });
            let part_layout = part_layouts[part_index];
            text = text.child(
                div()
                    .absolute()
                    .left(px(part_layout.left))
                    .top(px(part_layout.top - row_top))
                    .w(px(part_layout.width))
                    .h(px(part_layout.height))
                    .child(crate::player::lyric_glyph_effects::apply(
                        element,
                        blend_mode,
                        blur_half_pixels,
                    )),
            );
            if animate {
                wake = wake.merge(part_wake);
            }
        }
        let hit_target = div()
            .id(("lyric", index))
            .absolute()
            .left(px(hover_left))
            .top(px(hover_top))
            .w(px(hover_width))
            .h(px(hover_height))
            .cursor_pointer()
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
            .on_click(cx.listener(move |this, _, _, _| this.client.send(Command::Seek(time))));
        let content = div()
            .relative()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left(px(hover_left + hover_width * (1. - hover_scale) / 2.))
                    .top(px(hover_top + hover_height * (1. - hover_scale) / 2.))
                    .w(px(hover_width * hover_scale))
                    .h(px(hover_height * hover_scale))
                    .rounded(px(8. * hover_scale))
                    .bg(tint(self.ink, hover_alpha)),
            )
            .child(text)
            .child(hit_target);
        // Shape and measure at the same logical width and font size. Scale the
        // finished row so spring motion cannot change its line breaks.
        let row = div()
            .absolute()
            .left(px(frame.panel_width * (1. - scale) * (anchor - 0.5)))
            .top(px(y))
            .w(px(frame.panel_width))
            .h(px(row_height))
            .child(crate::paint_scale::paint_scale(content, scale));
        (row, wake)
    }

    fn panel(&self, window: &mut Window, cx: &mut Context<Self>) -> (Stateful<Div>, Wake) {
        let frame = self.frame(cx);
        let (samples, mut wake) = self.prepare_layout(&frame, window, cx);
        let mut panel = self.scroll_panel(&frame);
        for &sample in &samples {
            let layout = self.layout.read(cx);
            if frame.style.hide_played && layout.active.played(sample.0, &layout.timeline) {
                continue;
            }
            let (line, line_wake) = self.line(sample, &frame, window, cx);
            panel = panel.child(line);
            wake = wake.merge(line_wake);
        }
        self.layout.update(cx, |layout, _| layout.samples = samples);
        (panel, wake)
    }
}

impl Render for LyricView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::LYRIC);
        if !crate::visibility::is_visible(window, cx) {
            self.wake = None;
            return div().id("player-lyrics-scroll-panel");
        }
        let (panel, wake) = self.panel(window, cx);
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
        bottom: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let geometry = LyricGeometry {
            width: (width - left - 80.).max(1.),
            height: (height - top - bottom).max(1.),
            viewport_height: height,
        };
        self.lyric_view.update(cx, |view, cx| {
            view.configure(geometry, self.ink, self.full, cx)
        });
        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(geometry.width))
            .h(px(geometry.height))
            .child(self.lyric_view.clone())
    }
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

fn uses_karaoke(style: crate::preferences::LyricStyle, active: bool, line: &LyricLine) -> bool {
    if line.text.len() > MAX_DISPLAY_BYTES {
        return false;
    }
    let has_annotations = !line.words.is_empty()
        && ((style.show_ruby
            && line
                .words
                .iter()
                .any(|word| word.ruby.as_deref().is_some_and(|text| !text.is_empty())))
            || (style.show_word_romanization
                && line
                    .words
                    .iter()
                    .any(|word| word.roman.as_deref().is_some_and(|text| !text.is_empty()))));
    let timed_effect = active
        && (style.word_highlight || style.float_animation || style.emphasize_effect)
        && (!line.words.is_empty() || style.auto_timing);
    has_annotations || timed_effect
}

fn uses_timed_subline(
    style: crate::preferences::LyricStyle,
    subline: &sumi_application::application::lyrics::LyricSubline,
) -> bool {
    if subline.text.len() > MAX_DISPLAY_BYTES {
        return false;
    }
    let Some(words) = subline.words.as_deref().filter(|words| !words.is_empty()) else {
        return false;
    };
    let has_annotations = (style.show_ruby
        && words
            .iter()
            .any(|word| word.ruby.as_deref().is_some_and(|text| !text.is_empty())))
        || (style.show_word_romanization
            && words
                .iter()
                .any(|word| word.roman.as_deref().is_some_and(|text| !text.is_empty())));
    has_annotations || style.word_highlight || style.float_animation || style.emphasize_effect
}

fn hover_bounds(
    content_left: f32,
    content_width: f32,
    row_height: f32,
    font_size: f32,
) -> (f32, f32, f32, f32) {
    // `row_height` is now pure text height (`text` starts at `top = 0`), with
    // `0.8 * font_size` inter-row gap placed outside the row in `measure_rows`.
    // Keep the hover backdrop and hit target padded around `[0, row_height]`
    // (`-0.09em` top, `+0.21em` bottom) so adjacent rows retain `0.5em` clearance.
    (
        content_left - font_size * 0.45,
        -font_size * 0.09,
        content_width + font_size * 0.9,
        row_height + font_size * 0.3,
    )
}

#[cfg(test)]
mod tests {
    use super::{Layout, LineMotion, LyricLine, Row, row_positions, uses_karaoke};

    #[test]
    fn scrolling_tracks_active_hosts_even_when_layout_groups_span_many_rows() {
        let lines: Arc<Vec<_>> = Arc::new(
            (0..60)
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
                .collect(),
        );
        let mut layout = Layout {
            timeline: super::LineTimeline::new(&lines),
            lines,
            rows: (0..60)
                .map(|i| Row {
                    top: i as f32 * 100.,
                    height: 180.,
                    anchor_top: i as f32 * 100.,
                    anchor_height: 70.,
                    group: 0,
                    ..Default::default()
                })
                .collect(),
            motion: (0..60).map(|_| LineMotion::new(0., false, 0.2)).collect(),
            height: 600.,
            ..Default::default()
        };
        // Includes early/late seeks, a backward seek, and the earlier singer
        // ending while the latest-started line stays the same.
        for position in [0.5, 60.5, 61.5, 118.5, 20.5] {
            let active = layout.timeline.at(&layout.lines, position);
            layout.retarget(active, true);
            let singing: Vec<_> = (0..60)
                .filter(|&i| active.contains(i, &layout.timeline))
                .collect();
            let first = singing[0];
            let last = *singing.last().unwrap();
            let top = layout.motion[first].y();
            let bottom = layout.motion[last].y() + layout.rows[last].anchor_height;
            assert!(top >= 0. && bottom < layout.height, "position {position}");
            assert!(
                ((top + bottom) / 2. - layout.height * layout.style.align_position).abs() < 0.001
            );
        }
    }

    #[test]
    fn per_word_effects_reuse_the_timed_glyph_path() {
        let line = LyricLine {
            time: 0.,
            end_time: Some(2.),
            text: "hello".into(),
            translated: None,
            roman: None,
            words: vec![crate::lyric_content::Word {
                start_time: 0.,
                end_time: 1.,
                text: "hello".into(),
                roman: None,
                ruby: None,
            }],
            speaker: None,
            background: vec![],
        };
        let mut style = crate::preferences::LyricStyle {
            word_highlight: false,
            ..Default::default()
        };

        assert!(!uses_karaoke(style, true, &line));
        style.float_animation = true;
        assert!(uses_karaoke(style, true, &line));
        style.float_animation = false;
        style.emphasize_effect = true;
        assert!(uses_karaoke(style, true, &line));
        assert!(!uses_karaoke(style, false, &line));
    }

    #[test]
    fn rich_annotations_render_on_non_active_word_timed_lines() {
        let line = LyricLine {
            time: 0.,
            end_time: Some(2.),
            text: "漢字".into(),
            translated: None,
            roman: None,
            words: vec![crate::lyric_content::Word {
                start_time: 0.,
                end_time: 2.,
                text: "漢字".into(),
                roman: Some("kanji".into()),
                ruby: Some("かんじ".into()),
            }],
            speaker: None,
            background: vec![],
        };
        let mut style = crate::preferences::LyricStyle {
            word_highlight: false,
            ..Default::default()
        };
        assert!(uses_karaoke(style, false, &line));
        style.show_ruby = false;
        assert!(uses_karaoke(style, false, &line));
        style.show_word_romanization = false;
        assert!(!uses_karaoke(style, false, &line));

        let background = sumi_application::application::lyrics::LyricSubline {
            time: 0.5,
            end_time: Some(1.5),
            text: "la".into(),
            speaker: Some(1),
            words: Some(vec![crate::lyric_content::Word {
                start_time: 0.5,
                end_time: 1.5,
                text: "la".into(),
                roman: None,
                ruby: None,
            }]),
        };
        assert!(!super::uses_timed_subline(style, &background));
        style.word_highlight = true;
        assert!(super::uses_timed_subline(style, &background));
    }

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
            speaker: None,
            background: vec![],
        });
        let timeline = super::LineTimeline::new(&lines);
        let wake =
            |position, end, playing| timeline.at(&lines, position).wake(&lines, end, playing);
        assert_eq!(wake(-0.5, 10., true), Wake::At(2.));
        assert_eq!(wake(2., 10., true), Wake::At(5.));
        assert_eq!(wake(8., 10., true), Wake::Idle);
        assert_eq!(wake(4.9, 10., true), Wake::At(5.));
        assert_eq!(wake(4.9, 10., false), Wake::Idle);
        assert_eq!(wake(5., 8., true), Wake::Idle);
        assert_eq!(wake(10., 10., true), Wake::Idle);
    }
    use std::sync::Arc;

    #[test]
    fn settled_lyrics_reuse_samples_and_visible_cascade_matches_full_integration() {
        let count = 1000;
        let lines: Arc<Vec<LyricLine>> = Arc::new(
            (0..count)
                .map(|i| LyricLine {
                    time: i as f64,
                    end_time: None,
                    text: String::new(),
                    translated: None,
                    roman: None,
                    words: vec![],
                    speaker: None,
                    background: vec![],
                })
                .collect(),
        );
        let mut layout = Layout {
            timeline: super::LineTimeline::new(&lines),
            lines,
            rows: (0..count)
                .map(|i| Row {
                    top: i as f32 * 70.,
                    height: 70.,
                    width: 400.,
                    group: i,
                    ..Default::default()
                })
                .collect(),
            motion: (0..count)
                .map(|_| LineMotion::new(0., false, 0.2))
                .collect(),
            height: 600.,
            ..Default::default()
        };
        layout.retarget(layout.timeline.at(&layout.lines, 5.), true);
        assert!(!layout.advance_frame(0., layout.active, false, false, layout.height));
        assert!(layout.samples.len() <= 14);
        let ptr = layout.samples.as_ptr();
        let capacity = layout.samples.capacity();
        for _ in 0..600 {
            assert!(!layout.advance_frame(1. / 60., layout.active, false, false, layout.height));
        }
        assert_eq!(layout.samples.as_ptr(), ptr);
        assert_eq!(layout.samples.capacity(), capacity);
        let mut expected: Vec<_> = layout
            .motion
            .iter()
            .map(|m| LineMotion::new(m.y(), m.scale() == 1., 0.2))
            .collect();
        layout.retarget(layout.timeline.at(&layout.lines, 6.), false);
        assert!(layout.moving.len() <= 16);
        assert!(layout.sample_candidates.len() <= 16);
        let targets = row_positions(&layout.rows, Some(6), layout.height * 0.35, 0.);
        let (mut delay, mut step) = (0., 0.05);
        for (i, (motion, y)) in expected.iter_mut().zip(targets.iter().copied()).enumerate() {
            motion.retarget(y, i == 6, delay);
            if y + 70. >= 0. {
                delay += step;
                if i >= 6 {
                    step /= 1.05;
                }
            }
        }
        for frame in 0..600 {
            let moving = layout.advance_frame(1. / 60., layout.active, false, false, layout.height);
            for (i, reference) in expected.iter_mut().enumerate() {
                if layout.sample_candidates.binary_search(&i).is_err() {
                    // Invisible rows now snap; candidate rows retain the original
                    // cascade trajectory and frame-by-frame integration.
                    assert_eq!(layout.motion[i].y(), targets[i]);
                    continue;
                }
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
        layout.retarget(layout.timeline.at(&layout.lines, 900.), true);
        assert!(!layout.advance_frame(0., layout.active, false, false, layout.height));
        assert!(layout.samples.iter().any(|s| s.0 == 900));
        assert!(layout.samples.len() <= 14);

        let previously_visible: Vec<_> = layout.samples.iter().map(|sample| sample.0).collect();
        layout.scroll = 500.;
        layout.scrolled = Some(std::time::Instant::now());
        layout.dirty = true;
        assert!(layout.advance_frame(0., layout.active, false, false, layout.height));
        assert!(layout.moving.len() < count / 2);
        assert!(
            previously_visible
                .iter()
                .any(|index| layout.samples.iter().any(|sample| sample.0 == *index))
        );
        let targets = row_positions(&layout.rows, Some(900), layout.height * 0.35, 500.);
        let enters = targets
            .iter()
            .enumerate()
            .find(|(index, y)| {
                **y + layout.rows[*index].height >= -100.
                    && **y <= layout.height + 100.
                    && !previously_visible.contains(index)
            })
            .map(|(index, _)| index)
            .expect("scroll reveals rows beyond the previous viewport");
        let exits = previously_visible
            .iter()
            .copied()
            .find(|index| {
                targets[*index] + layout.rows[*index].height < -100.
                    || targets[*index] > layout.height + 100.
            })
            .expect("scroll moves previous rows outside the viewport");
        for _ in 0..120 {
            if !layout.advance_frame(1. / 60., layout.active, false, false, layout.height) {
                break;
            }
        }
        assert!(layout.samples.iter().any(|sample| sample.0 == enters));
        assert!(!layout.samples.iter().any(|sample| sample.0 == exits));

        layout.dirty = true;
        assert!(!layout.advance_frame(0., layout.active, false, true, layout.height));
        assert!(layout.moving.is_empty());
        let targets = row_positions(&layout.rows, Some(900), layout.height * 0.35, 500.);
        for (motion, target) in layout.motion.iter().zip(targets) {
            assert_eq!(motion.y(), target);
        }
        assert!(layout.samples.iter().any(|s| s.0 > 900));

        let sought = layout.timeline.at(&layout.lines, 10.);
        assert!(!layout.advance_frame(0., sought, true, false, layout.height));
        assert!(layout.moving.is_empty());
        let targets = row_positions(&layout.rows, Some(10), layout.height * 0.35, 500.);
        for (motion, target) in layout.motion.iter().zip(targets) {
            assert_eq!(motion.y(), target);
        }
        assert!(layout.samples.iter().all(|s| s.0 < 30));
    }
    #[test]
    fn new_target_does_not_consume_time_spent_idle() {
        // `advance` reads `lines[i].words` to decide whether a row animates per
        // word, so the fixture has to carry the same number of lines as rows.
        let lines: Arc<Vec<LyricLine>> = Arc::new(
            (0..2)
                .map(|i| LyricLine {
                    time: i as f64,
                    end_time: None,
                    text: String::new(),
                    translated: None,
                    roman: None,
                    words: vec![],
                    speaker: None,
                    background: vec![],
                })
                .collect(),
        );
        let mut layout = Layout {
            timeline: super::LineTimeline::new(&lines),
            lines,
            rows: vec![
                Row {
                    top: 0.,
                    height: 70.,
                    width: 400.,
                    group: 0,
                    ..Default::default()
                },
                Row {
                    top: 70.,
                    height: 70.,
                    width: 400.,
                    group: 1,
                    ..Default::default()
                },
            ],
            motion: vec![
                LineMotion::new(0., false, 0.2),
                LineMotion::new(0., false, 0.2),
            ],
            height: 600.,
            ..Default::default()
        };
        layout.retarget(layout.timeline.at(&layout.lines, 0.), true);
        let before = layout.motion[0].y();
        assert!(layout.advance_frame(
            30.,
            layout.timeline.at(&layout.lines, 1.),
            false,
            false,
            600.
        ));
        assert!((layout.motion[0].y() - before).abs() < 0.001);
        layout.advance_frame(
            1. / 60.,
            layout.timeline.at(&layout.lines, 1.),
            false,
            false,
            600.,
        );
        assert!((layout.motion[0].y() - before).abs() > 0.001);
    }

    #[test]
    fn hover_bounds_wrap_row_text_without_overlapping_adjacent_rows() {
        let font_size = 32.;
        let row_height = font_size * 1.25;
        let content_left = 48.;
        let content_width = 240.;
        let (left, top, width, height) =
            super::hover_bounds(content_left, content_width, row_height, font_size);

        assert!((left - (content_left - font_size * 0.45)).abs() < 0.001);
        assert!((width - (content_width + font_size * 0.9)).abs() < 0.001);
        assert!(top < 0., "hover top should pad above y=0 text start");
        assert!((top - (-font_size * 0.09)).abs() < 0.001);
        let bottom = top + height;
        assert!(
            bottom > row_height,
            "hover bottom should pad below row_height"
        );
        assert!((bottom - (row_height + font_size * 0.21)).abs() < 0.001);

        let next_row_hover_top = row_height + font_size * 0.8 + top;
        assert!(
            next_row_hover_top - bottom > font_size * 0.49,
            "adjacent row hover boxes must stay separated within the 0.8em inter-row gap"
        );
    }
}

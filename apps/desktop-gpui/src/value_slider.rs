//! Native slider behavior with local previews and one service command on release.
use crate::{
    client::{Client, Command},
    controls::{ease, tint},
};
use gpui_kit::{
    base::{
        Placement, Positioner,
        motion::{self, Presence},
        slider::{Slider, SliderEvent, SliderIndicator, SliderState, SliderThumb, SliderTrack},
    },
    prelude::FluentBuilder,
    *,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub enum SliderKind {
    Seek,
    Volume,
}
#[derive(Clone, Copy, PartialEq)]
pub struct SliderStyle {
    pub ink: u32,
    pub track: Hsla,
    pub height: f32,
    pub rail: f32,
    pub thumb: f32,
    pub vertical: bool,
}
pub struct ValueSlider {
    state: Entity<SliderState>,
    style: SliderStyle,
    duration: f64,
    dragging: bool,
    hovered: bool,
    thumb_hovered: bool,
    bounds: Bounds<Pixels>,
    lyrics: Arc<Vec<crate::model::LyricLine>>,
    lyric_offset: f64,
    playback: Option<crate::model::Playback>,
    active: bool,
    visible: bool,
    scale: f32,
    wake: Option<(Instant, Task<()>)>,
    _playback: Option<Task<()>>,
    _visibility: Vec<Subscription>,
    _events: Subscription,
}
impl ValueSlider {
    pub fn new(client: Arc<Client>, kind: SliderKind, cx: &mut Context<Self>) -> Self {
        let source = client.clone();
        let playback = matches!(kind, SliderKind::Seek).then(|| {
            let updates = source.updates.subscribe(crate::updates::PLAYBACK);
            cx.spawn(async move |this, cx| {
                while updates.recv().await.is_ok() {
                    let next = source.playback.lock().unwrap().clone();
                    if this
                        .update(cx, |this, cx| {
                            let previous = this.playback.replace(next);
                            let next = this.playback.as_ref().unwrap();
                            let changed = previous.as_ref().is_none_or(|old| {
                                old.duration != next.duration
                                    || old.seek_revision != next.seek_revision
                                    || old.playing != next.playing
                            });
                            let width =
                                f64::from(f32::from(this.bounds.size.width) * this.scale).max(1.);
                            let ratio = if next.duration > 0. {
                                next.at(Instant::now()) / next.duration
                            } else {
                                0.
                            };
                            if this.active
                                && this.visible
                                && (changed
                                    || (f64::from(this.state.read(cx).value().end()) * width)
                                        .floor()
                                        != (ratio * width).floor())
                            {
                                cx.notify();
                            }
                            this.schedule(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        let step = match kind {
            SliderKind::Seek => 0.001,
            SliderKind::Volume => 0.01,
        };
        let state = cx.new(|_| SliderState::new().min(0.).max(1.).step(step));
        let events = cx.subscribe(&state, move |this, _, event, cx| {
            match event {
                SliderEvent::Change(_) => this.dragging = true,
                SliderEvent::Release(value) => {
                    this.dragging = false;
                    let value = value.end() as f64;
                    match kind {
                        SliderKind::Seek => {
                            let position = value * this.duration;
                            let position = if cx
                                .global::<crate::preferences::Preferences>()
                                .snap_to_lyric
                            {
                                crate::progress::snap(&this.lyrics, position + this.lyric_offset)
                                    - this.lyric_offset
                            } else {
                                position
                            };
                            let position = position.clamp(0., this.duration.max(0.));
                            // From here the display must read the target, not the
                            // position the drag started from. Both projections are
                            // written: a surface may still hold a clone made before
                            // this slider received its own.
                            let now = Instant::now();
                            if let Some(playback) = &this.playback {
                                playback.intend_seek(position, now);
                            }
                            if let Ok(playback) = client.playback.lock() {
                                playback.intend_seek(position, now);
                            }
                            client.send(Command::Seek(position));
                        }
                        SliderKind::Volume => client.send(Command::Volume(volume_gain(value))),
                    }
                }
            }
            cx.notify();
        });
        Self {
            state,
            style: SliderStyle {
                ink: 0,
                track: tint(0, 0.25),
                height: 20.,
                rail: 4.,
                thumb: 12.,
                vertical: false,
            },
            duration: 0.,
            dragging: false,
            hovered: false,
            thumb_hovered: false,
            bounds: Bounds::default(),
            lyrics: Arc::default(),
            lyric_offset: 0.,
            playback: None,
            active: false,
            visible: false,
            scale: 1.,
            wake: None,
            _playback: playback,
            _visibility: Vec::new(),
            _events: events,
        }
    }
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            if !active {
                self.cancel_drag(cx);
            }
            self.schedule(cx);
            if active {
                cx.notify();
            }
        }
    }

    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.dragging = false;
        self.hovered = false;
        self.thumb_hovered = false;
        self.state.update(cx, |state, _| state.cancel_drag());
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        let next = self
            .playback
            .as_ref()
            .filter(|p| p.playing && self.active && self.visible && !self.dragging)
            .and_then(|p| {
                next_pixel(
                    p,
                    f32::from(self.bounds.size.width) * self.scale,
                    Instant::now(),
                )
            });
        if self.wake.as_ref().map(|(deadline, _)| *deadline) == next {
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
    pub fn set_lyrics(&mut self, lyrics: Arc<Vec<crate::model::LyricLine>>, offset_ms: i32) {
        self.lyrics = lyrics;
        self.lyric_offset = f64::from(offset_ms) / 1000.;
    }
    /// `ratio` is `Some` only for a slider whose value has a single writer. The
    /// seek rail passes `None` because its own render is that writer; a second
    /// writer here would drive the thumb from an older projection.
    pub fn configure(
        &mut self,
        ratio: Option<f32>,
        duration: f64,
        style: SliderStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self._visibility.is_empty() {
            self.visible = crate::visibility::is_visible(window, cx);
            self._visibility = crate::visibility::observe(window, cx, |this, visible, cx| {
                this.visible = visible;
                if !visible {
                    this.cancel_drag(cx);
                }
                this.schedule(cx);
                if visible && this.active {
                    cx.notify();
                }
            });
        }
        if self.style != style {
            self.style = style;
            cx.notify();
        }
        self.duration = duration;
        if let Some(ratio) = ratio
            && !self.dragging
            && (self.state.read(cx).value().end() - ratio).abs() > 0.0001
        {
            self.state.update(cx, |state, cx| {
                state.set_value(ratio.clamp(0., 1.), window, cx)
            });
        }
    }
}
impl Render for ValueSlider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::SLIDER);
        self.visible = crate::visibility::is_visible(window, cx);
        if !self.visible {
            self.cancel_drag(cx);
            self.wake = None;
            return div().id("value-slider");
        }
        self.scale = window.scale_factor();
        if !self.dragging
            && let Some(playback) = &self.playback
        {
            self.duration = playback.duration;
            let ratio = if playback.duration > 0. {
                (playback.at(Instant::now()) / playback.duration) as f32
            } else {
                0.
            };
            if (self.state.read(cx).value().end() - ratio).abs() > 0.0001 {
                self.state
                    .update(cx, |state, cx| state.set_value(ratio, window, cx));
            }
        }
        self.schedule(cx);
        let style = self.style;
        let axis = if style.vertical {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let ratio = self.state.read(cx).value().end();
        let alpha = motion::transition(
            "thumb",
            if style.vertical || self.hovered || self.dragging {
                1.
            } else {
                0.
            },
            ease(150),
            window,
            cx,
        );
        let thumb = style.thumb * if style.vertical { 1. } else { alpha };
        let preferences = cx.global::<crate::preferences::Preferences>();
        let show = !style.vertical
            && preferences.progress_tooltip
            && (self.thumb_hovered || self.dragging);
        let tooltip_text = crate::progress::tooltip(
            &self.lyrics,
            ratio as f64 * self.duration,
            self.lyric_offset,
            preferences.progress_lyrics,
        );
        let presence = Presence::new("seek-tooltip", show)
            .transition(crate::controls::ease_out(200))
            .sample(window, cx);
        let bounds = self.bounds;
        let measure = cx.entity().downgrade();
        let indicator = SliderIndicator::new(&self.state)
            .relative()
            .rounded_full()
            .bg(style.track)
            .when(!style.vertical, |el| el.w_full().h(px(style.rail)))
            .when(style.vertical, |el| el.h_full().w(px(style.rail)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .rounded_full()
                    .bg(rgb(style.ink))
                    .when(!style.vertical, |el| el.h_full().w(relative(ratio)))
                    .when(style.vertical, |el| el.w_full().h(relative(ratio))),
            )
            .child(
                SliderThumb::new(&self.state)
                    .on_hover(cx.listener(|this, hovered, _, cx| {
                        this.thumb_hovered = *hovered;
                        cx.notify();
                    }))
                    .axis(axis)
                    .absolute()
                    .size(px(thumb))
                    .rounded_full()
                    .bg(rgb(style.ink))
                    .shadow_sm()
                    .when(!style.vertical, |el| {
                        el.left(relative(ratio))
                            .ml(px(-thumb / 2.))
                            .top(px((style.rail - thumb) / 2.))
                    })
                    .when(style.vertical, |el| {
                        let inset = (thumb / 2. - 2.).max(0.);
                        el.bottom(px((ratio * style.height).clamp(inset, style.height - inset)))
                            .mb(px(-thumb / 2.))
                            .left(px((style.rail - thumb) / 2.))
                    }),
            );
        div()
            .id("value-slider")
            .w_full()
            .h(px(style.height + if style.vertical { 24. } else { 0. }))
            .cursor_pointer()
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.hovered = *hovered;
                if !hovered {
                    this.thumb_hovered = false;
                }
                cx.notify();
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = measure.update(cx, |this, cx| {
                            if this.bounds != bounds {
                                this.bounds = bounds;
                                this.schedule(cx);
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                Slider::new(&self.state)
                    .axis(axis)
                    .w_full()
                    .h(px(style.height))
                    .accessibility_label(if style.vertical {
                        "音量"
                    } else {
                        "播放进度"
                    })
                    .child(
                        SliderTrack::new(&self.state)
                            .axis(axis)
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(indicator),
                    ),
            )
            .when(style.vertical, |el| {
                el.child(
                    div()
                        .mt(px(8.))
                        .text_center()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .child(format!("{}%", (ratio * 100.).round() as u32)),
                )
            })
            .when(presence.should_render(), |el| {
                let width = f32::from(bounds.size.width);
                let anchor = Bounds::new(
                    point(
                        bounds.origin.x + px((ratio * width).clamp(24., (width - 24.).max(24.))),
                        bounds.origin.y,
                    ),
                    size(px(0.), px(0.)),
                );
                el.child(
                    deferred(
                        Positioner::side(anchor)
                            .placement(Placement::Top)
                            .offset(px(8.))
                            .margin(px(8.))
                            .child(
                                div()
                                    .id("seek-tooltip-content")
                                    .role(Role::Tooltip)
                                    .max_w(px(360.))
                                    .truncate()
                                    .opacity(presence.progress)
                                    .px(px(8.))
                                    .py(px(4.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(tint(crate::theme::colors(cx).border, 0.3))
                                    .bg(rgb(crate::theme::colors(cx).bright))
                                    .text_color(rgb(crate::theme::colors(cx).ink))
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .shadow_lg()
                                    .child(crate::typography::label(tooltip_text)),
                            ),
                    )
                    .with_priority(200),
                )
            })
    }
}

fn next_pixel(
    playback: &crate::model::Playback,
    physical_width: f32,
    now: Instant,
) -> Option<Instant> {
    if playback.seek_intent_position(now).is_some() {
        return None;
    }
    let position = playback.at(now);
    if !physical_width.is_finite()
        || physical_width <= 0.
        || !playback.playing
        || position >= playback.duration
    {
        return None;
    }
    let width = f64::from(physical_width);
    let next_position = (((position / playback.duration * width).floor() + 1.) / width
        * playback.duration)
        .min(playback.duration);
    playback
        .anchor
        .checked_add(Duration::try_from_secs_f64(next_position - playback.position).ok()?)
        .map(|deadline| deadline.max(now + Duration::from_millis(1)))
}

/// Next uses a cubic perceptual scale; the service consumes linear gain.
pub fn volume_gain(position: f64) -> f64 {
    position.clamp(0., 1.).powi(3)
}
pub fn volume_position(gain: f64) -> f64 {
    gain.clamp(0., 1.).cbrt()
}

#[cfg(test)]
mod tests {
    use super::{volume_gain as gain, volume_position as position};
    #[test]
    fn seek_clock_tracks_physical_pixels_and_stops_at_pause_or_end() {
        use super::next_pixel;
        use crate::model::Playback;
        use std::time::Duration;
        let p = Playback {
            playing: true,
            position: 2.03,
            duration: 10.,
            ..Default::default()
        };
        let now = p.anchor;
        let delay = |width| {
            next_pixel(&p, width, now)
                .unwrap()
                .duration_since(now)
                .as_secs_f64()
        };
        assert!((delay(100.) - 0.07).abs() < 1e-6);
        assert!((delay(200.) - 0.02).abs() < 1e-6);
        assert!(next_pixel(&p, 0., now).is_none());
        assert!(next_pixel(&p, 100., now + Duration::from_secs(10)).is_none());
        assert!(
            next_pixel(
                &Playback {
                    playing: false,
                    ..p
                },
                100.,
                now
            )
            .is_none()
        );
    }
    #[test]
    fn displayed_volume_uses_perceptual_curve_and_clamps_wheel_edges() {
        assert_eq!(gain(0.5), 0.125);
        assert_eq!(position(0.125), 0.5);
        assert_eq!(gain(-0.05), 0.);
        assert_eq!(gain(1.05), 1.);
        for percent in 0..=100 {
            let p = f64::from(percent) / 100.;
            assert!((position(gain(p)) - p).abs() < 1e-10);
        }
    }
}

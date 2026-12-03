//! Native slider behavior with local previews and one service command on release.
use crate::theme::tokens;
mod numeric;
pub(crate) mod primitive;
mod range_overlay;

pub use numeric::{NumericSlider, NumericSliderEvent};
pub use primitive::Fill as SliderFill;

use crate::{
    controls::{ease, tint},
    service_adapter::{Client, Command},
};
use gpui_kit::{
    base::{
        Placement, Positioner,
        motion::{self, Presence},
        slider::{SliderEvent, SliderState},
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

const SEEK_PREVIEW_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct PendingSeek {
    request: u64,
    position: f64,
    seek_revision: u64,
    queue_entry_id: Option<i64>,
    track_id: Option<sumi_application::TrackId>,
    file_path: Option<String>,
}

impl PendingSeek {
    fn new(
        request: u64,
        position: f64,
        playback: &crate::service_adapter::state::Playback,
    ) -> Self {
        Self {
            request,
            position,
            seek_revision: playback.seek_revision,
            queue_entry_id: playback.current_queue_entry_id,
            track_id: playback.track_id,
            file_path: playback.file_path.clone(),
        }
    }

    fn should_clear(
        &self,
        playback: &crate::service_adapter::state::Playback,
        physical_width: f32,
        now: Instant,
    ) -> bool {
        if !self.matches_track(playback) {
            return true;
        }
        if self.seek_revision == playback.seek_revision
            || playback.duration <= 0.
            || !physical_width.is_finite()
            || physical_width <= 0.
        {
            return false;
        }
        let pixel_distance = (playback.at(now) - self.position).abs() / playback.duration
            * f64::from(physical_width);
        pixel_distance <= 0.5
    }

    fn matches_track(&self, playback: &crate::service_adapter::state::Playback) -> bool {
        if let (Some(entry_id), Some(current_entry_id)) =
            (self.queue_entry_id, playback.current_queue_entry_id)
        {
            return entry_id == current_entry_id;
        }
        if let (Some(track_id), Some(current_track_id)) = (self.track_id, playback.track_id) {
            return track_id == current_track_id;
        }
        self.file_path == playback.file_path
    }

    fn ratio(&self, duration: f64) -> f32 {
        if duration > 0. {
            (self.position / duration).clamp(0., 1.) as f32
        } else {
            0.
        }
    }
}

pub struct ValueSlider {
    kind: SliderKind,
    state: Entity<SliderState>,
    style: SliderStyle,
    duration: f64,
    dragging: bool,
    hovered: bool,
    thumb_hovered: bool,
    bounds: Bounds<Pixels>,
    lyrics: Arc<Vec<crate::lyric_content::LyricLine>>,
    lyric_offset: f64,
    playback: Option<Arc<crate::service_adapter::state::Playback>>,
    active: bool,
    visible: bool,
    scale: f32,
    wake: Option<(Instant, Task<()>)>,
    pending_seek: Option<PendingSeek>,
    seek_request: u64,
    seek_timeout: Option<Task<()>>,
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
                    let next = source.state.snapshot().playback.clone();
                    if this
                        .update(cx, |this, cx| {
                            let previous = this.playback.replace(next);
                            // replace(next) above guarantees the new playback is present.
                            let next = this.playback.as_ref().unwrap().clone();
                            let changed = previous.as_ref().is_none_or(|old| {
                                old.duration != next.duration
                                    || old.seek_revision != next.seek_revision
                                    || old.playing != next.playing
                                    || old.ab_loop != next.ab_loop
                            });
                            let width =
                                f64::from(f32::from(this.bounds.size.width) * this.scale).max(1.);
                            let now = Instant::now();
                            let physical_width = f32::from(this.bounds.size.width) * this.scale;
                            let seek_settled = this.pending_seek.as_ref().is_some_and(|pending| {
                                pending.should_clear(&next, physical_width, now)
                            });
                            if seek_settled {
                                this.clear_pending_seek();
                            }
                            let ratio = f64::from(this.displayed_ratio(&next, now));
                            if this.active
                                && this.visible
                                && (changed
                                    || seek_settled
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
                SliderEvent::Cancel => this.cancel_drag(cx),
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
                            let playback = client.state.snapshot().playback.clone();
                            this.begin_pending_seek(position, playback, cx);
                            client.send(Command::Seek(position));
                        }
                        SliderKind::Volume => client.send(Command::Volume(volume_gain(value))),
                    }
                }
            }
            cx.notify();
        });
        Self {
            kind,
            state,
            style: SliderStyle {
                ink: 0,
                track: tint(tokens::BLACK, 0.25),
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
            pending_seek: None,
            seek_request: 0,
            seek_timeout: None,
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
            .filter(|p| {
                p.playing
                    && self.active
                    && self.visible
                    && !self.dragging
                    && self.pending_seek.is_none()
            })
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

    fn begin_pending_seek(
        &mut self,
        position: f64,
        playback: Arc<crate::service_adapter::state::Playback>,
        cx: &mut Context<Self>,
    ) {
        self.clear_pending_seek();
        self.seek_request = self.seek_request.wrapping_add(1);
        let request = self.seek_request;
        self.pending_seek = Some(PendingSeek::new(request, position, &playback));
        self.seek_timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEEK_PREVIEW_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .pending_seek
                    .as_ref()
                    .is_some_and(|pending| pending.request == request)
                {
                    this.clear_pending_seek();
                    this.schedule(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn clear_pending_seek(&mut self) {
        self.pending_seek = None;
        self.seek_timeout = None;
    }

    fn displayed_ratio(
        &self,
        playback: &crate::service_adapter::state::Playback,
        now: Instant,
    ) -> f32 {
        self.pending_seek.as_ref().map_or_else(
            || {
                if playback.duration > 0. {
                    (playback.at(now) / playback.duration).clamp(0., 1.) as f32
                } else {
                    0.
                }
            },
            |pending| pending.ratio(playback.duration),
        )
    }

    pub fn set_lyrics(
        &mut self,
        lyrics: Arc<Vec<crate::lyric_content::LyricLine>>,
        offset_ms: i32,
    ) {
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
            self._visibility
                .push(cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() {
                        this.cancel_drag(cx);
                        cx.stop_active_drag(window);
                        window.release_pointer();
                        this.schedule(cx);
                        cx.notify();
                    }
                }));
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
            let ratio = self.displayed_ratio(playback, Instant::now());
            if (self.state.read(cx).value().end() - ratio).abs() > 0.0001 {
                self.state
                    .update(cx, |state, cx| state.set_value(ratio, window, cx));
            }
        }
        self.schedule(cx);
        let mut style = self.style;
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
        // Thumbless player rails expand inside their existing hit area on hover.
        if style.thumb == 0. && !style.vertical {
            style.rail += (style.height - style.rail) * alpha;
        }
        let seek = matches!(self.kind, SliderKind::Seek);
        let thumb = style.thumb * if style.vertical { 1. } else { alpha };
        let preferences = cx.global::<crate::preferences::Preferences>();
        let show = seek
            && preferences.progress_tooltip
            && (self.thumb_hovered || self.dragging || (style.thumb == 0. && self.hovered));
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
            .child(primitive::render(
                &self.state,
                primitive::Appearance {
                    style,
                    ratio,
                    thumb,
                    fill: primitive::Fill::Start,
                    disabled: false,
                    label: if !seek {
                        crate::tr!("value_slider.volume")
                    } else {
                        crate::tr!("value_slider.playback_progress")
                    }
                    .into(),
                    vertical_bleed: 2.,
                    overlay: self.playback.as_ref().and_then(|p| {
                        range_overlay::RangeOverlay::from_seconds(
                            p.ab_loop.a,
                            p.ab_loop.b,
                            p.duration,
                            p.ab_loop.enabled,
                        )
                    }),
                    horizontal_thumb_x: None,
                },
                cx.listener(|this, hovered, _, cx| {
                    this.thumb_hovered = *hovered;
                    cx.notify();
                }),
            ))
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
    playback: &crate::service_adapter::state::Playback,
    physical_width: f32,
    now: Instant,
) -> Option<Instant> {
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
        .checked_add(
            Duration::try_from_secs_f64(
                (next_position - playback.position) / playback.speed.effective_rate,
            )
            .ok()?,
        )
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
    use crate::service_adapter::state::Playback;
    use std::time::Instant;

    #[test]
    fn seek_clock_tracks_physical_pixels_and_stops_at_pause_or_end() {
        use super::next_pixel;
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
    fn pending_seek_waits_for_the_matching_track_position() {
        use super::PendingSeek;

        let now = Instant::now();
        let before = Playback {
            duration: 100.,
            position: 10.,
            seek_revision: 4,
            file_path: Some("track.flac".into()),
            current_queue_entry_id: Some(7),
            ..Playback::default()
        };
        let pending = PendingSeek::new(1, 60., &before);

        assert!(!pending.should_clear(&before, 100., now));
        let request_started = Playback {
            seek_revision: 5,
            ..before.clone()
        };
        assert!(!pending.should_clear(&request_started, 100., now));

        let applied = Playback {
            position: 60.25,
            seek_revision: 5,
            ..before.clone()
        };
        assert!(pending.should_clear(&applied, 100., now));

        let different_entry = Playback {
            current_queue_entry_id: Some(8),
            ..before
        };
        assert!(pending.should_clear(&different_entry, 100., now));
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

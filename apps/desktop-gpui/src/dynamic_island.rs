//! Compact lyric surface. Projection, word timing and glyph painting are shared
//! with the desktop lyric window; only this surface's layout and transition differ.
use crate::theme::tokens;
use crate::{
    external_lyrics::{
        Pose,
        content::{self, Item, Projection, ProjectionOptions},
        native,
        text::{Geometry, LyricTextStyle},
    },
    lyric_clock::LyricClock,
    lyric_timing as timing,
    preferences::{self, DynamicIslandMode, DynamicIslandSettings, DynamicIslandTransition},
    service_adapter::{Client, Lyrics, state::Playback},
};
use gpui_kit::{
    base::motion::{self, Easing},
    prelude::FluentBuilder,
    *,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const BASE_HEIGHT: f32 = 40.;
const MAX_WIDTH: f32 = 620.;
const SNAP_THRESHOLD: f32 = 8.;
const BOUNCE_SHRINK: f32 = 0.25;
const BOUNCE_EXPAND: f32 = 0.5;
const SMOOTH_DURATION: f32 = 0.5;

#[derive(Clone, Copy)]
struct SmoothWidth {
    from: f32,
    to: f32,
    started: Instant,
}

impl SmoothWidth {
    fn sample(self, now: Instant) -> (f32, bool) {
        let progress = now.duration_since(self.started).as_secs_f32() / SMOOTH_DURATION;
        if progress >= 1. {
            return (self.to, false);
        }
        let eased = Easing::CubicBezier {
            x1: 0.34,
            y1: 1.56,
            x2: 0.64,
            y2: 1.,
        }
        .sample(progress)
        .clamp(0., 1.);
        (self.from + (self.to - self.from) * eased, true)
    }
}

fn smooth_width_content_slot(
    slot_width: f32,
    text_width: f32,
    factor: f32,
    shrinking: bool,
) -> f32 {
    let width = if shrinking {
        text_width * factor
    } else {
        slot_width
    };
    width.clamp(0., slot_width)
}

fn hover_updates_content(non_occlusive: bool, windows: bool) -> bool {
    !windows && non_occlusive
}

struct Row {
    item: Item,
    geometry: Rc<Geometry>,
    activated: f64,
}

#[derive(Clone, Copy)]
enum Motion {
    Idle,
    BounceShrink(Instant),
    BounceExpand(Instant),
    Smooth(Instant),
}

pub(crate) struct DynamicIsland {
    client: Arc<Client>,
    playback: Arc<Playback>,
    lyrics: Arc<Lyrics>,
    projection: Projection,
    displayed: Vec<Item>,
    pending: Vec<Item>,
    rows: Vec<Row>,
    geometry_key: Option<(u64, u32, u32)>,
    style: DynamicIslandSettings,
    mode: DynamicIslandMode,
    scale_factor: f32,
    artwork_revision: u64,
    artwork_bytes: Arc<[u8]>,
    cover: Option<Arc<RenderImage>>,
    cover_task: Option<Task<()>>,
    motion: Motion,
    smooth_width: Option<SmoothWidth>,
    hovered: bool,
    visible: bool,
    released: bool,
    ready: Rc<Cell<bool>>,
    desired_width: f32,
    desired_height: f32,
    #[cfg(not(target_os = "windows"))]
    last_requested_origin: Option<Point<Pixels>>,
    drag: Option<native::Drag>,
    cursor_poll: Option<Task<()>>,
    wake: Option<(Instant, Task<()>)>,
    _updates: Task<()>,
    _preferences: Subscription,
    _visibility: Subscription,
    _bounds: Subscription,
}

impl DynamicIsland {
    pub(crate) fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title("Sumi Dynamic Island");
        let style = cx
            .global::<preferences::Preferences>()
            .dynamic_island
            .clone();
        let scale_factor = window.scale_factor();
        let initial = size(
            window.viewport_size().width,
            px((BASE_HEIGHT * style.scale).round()),
        );
        let ready = native::configure(
            window,
            style.always_on_top,
            Some((initial, window.bounds().origin)),
            cx,
        );
        window.on_window_should_close(cx, |_, cx| {
            preferences::change(cx, |p| p.dynamic_island.enabled = false);
            cx.defer(crate::external_lyrics::sync);
            false
        });

        let snapshot = client.state.snapshot();
        let playback = snapshot.playback.clone();
        let lyrics = snapshot.lyrics.clone();
        let artwork_revision = snapshot.artwork.revision;
        let artwork_bytes = snapshot.artwork.bytes.clone();
        let mode = style
            .placement
            .map_or(DynamicIslandMode::Snapped, |placement| placement.mode);
        let updates = client
            .updates
            .subscribe(crate::updates::PLAYBACK | crate::updates::LYRICS | crate::updates::ARTWORK);
        let update_task = crate::updates::observe(updates, cx, |this, cx| {
            let snapshot = this.client.state.snapshot();
            let playback = snapshot.playback.clone();
            let lyrics = snapshot.lyrics.clone();
            let artwork = snapshot.artwork.clone();
            let now = Instant::now();
            let source_changed = this.playback.file_path != playback.file_path;
            let sought = this.playback.seek_revision != playback.seek_revision
                || (this.playback.at(now) - playback.at(now)).abs() > 0.5;
            let presentation_changed = this.playback.title != playback.title
                || this.playback.artist != playback.artist
                || this.playback.duration != playback.duration
                || this.playback.playing != playback.playing;
            let lyrics_changed = this.lyrics.revision != lyrics.revision;
            let artwork_changed = this.artwork_revision != artwork.revision
                || !Arc::ptr_eq(&this.artwork_bytes, &artwork.bytes);
            this.playback = playback;
            this.lyrics = lyrics;
            if artwork_changed {
                this.artwork_revision = artwork.revision;
                this.artwork_bytes = artwork.bytes.clone();
                this.load_cover(this.scale_factor, cx);
            }
            if source_changed || sought {
                this.projection = Projection::default();
            }
            if source_changed || sought || presentation_changed || lyrics_changed || artwork_changed
            {
                cx.notify();
            }
        });
        let preference_subscription = preferences::observe_in(
            preferences::Scope::DynamicIsland,
            window,
            cx,
            |this, window, cx| this.configure(window, cx),
        );
        let visibility = cx.observe_window_visibility(window, |this, _, window, cx| {
            this.sync_cursor_poll(window, cx);
            if this.visible {
                cx.notify();
            }
        });
        let bounds = cx.observe_window_bounds(window, |this, window, cx| {
            if this.released || !this.visible || !this.ready.get() {
                return;
            }
            let scale_factor = window.scale_factor();
            if this.scale_factor != scale_factor {
                this.scale_factor = scale_factor;
                this.geometry_key = None;
                this.load_cover(scale_factor, cx);
            }
            this.desired_width = f32::from(window.viewport_size().width);
            this.desired_height = f32::from(window.viewport_size().height);
            let work_area = native::work_area(window)
                .or_else(|| cx.primary_display().map(|display| display.bounds()));
            let top = work_area.map_or(window.bounds().origin.y, |area| area.origin.y);
            let origin = window.bounds().origin;
            let mode = if (origin.y - top).abs() <= px(SNAP_THRESHOLD) {
                DynamicIslandMode::Snapped
            } else {
                DynamicIslandMode::Floating
            };
            if this.mode != mode {
                this.mode = mode;
                cx.notify();
            }
            #[cfg(not(target_os = "windows"))]
            {
                let moved_externally = this.last_requested_origin.is_none_or(|requested| {
                    (requested.x - origin.x).abs() > px(1.)
                        || (requested.y - origin.y).abs() > px(1.)
                });
                if moved_externally {
                    this.last_requested_origin = Some(origin);
                    this.persist_placement(cx, origin, mode);
                }
            }
        });
        cx.on_release(|this, cx| this.release(cx)).detach();
        let mut result = Self {
            client,
            playback,
            lyrics,
            projection: Projection::default(),
            displayed: Vec::new(),
            pending: Vec::new(),
            rows: Vec::new(),
            geometry_key: None,
            style,
            mode,
            scale_factor,
            artwork_revision,
            artwork_bytes,
            cover: None,
            cover_task: None,
            motion: Motion::Idle,
            smooth_width: None,
            hovered: false,
            visible: false,
            released: false,
            ready,
            desired_width: f32::from(initial.width),
            desired_height: f32::from(initial.height),
            #[cfg(not(target_os = "windows"))]
            last_requested_origin: Some(window.bounds().origin),
            drag: None,
            cursor_poll: None,
            wake: None,
            _updates: update_task,
            _preferences: preference_subscription,
            _visibility: visibility,
            _bounds: bounds,
        };
        result.load_cover(scale_factor, cx);
        result.sync_cursor_poll(window, cx);
        if result.is_snapped() {
            result.resize_to(
                result.desired_width,
                result.desired_height,
                window,
                cx,
                true,
            );
        }
        result
    }

    pub(crate) fn release(&mut self, _cx: &mut App) {
        if self.released {
            return;
        }
        self.released = true;
        self.cursor_poll = None;
        self.wake = None;
        self.cover_task = None;
        self.drag = None;
        self._updates = Task::ready(());
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_state(&self) -> serde_json::Value {
        let mode = if self.is_snapped() {
            "snapped"
        } else {
            "floating"
        };
        let motion = match self.motion {
            Motion::Idle => "idle",
            Motion::BounceShrink(_) => "bounce_shrink",
            Motion::BounceExpand(_) => "bounce_expand",
            Motion::Smooth(_) => "smooth",
        };
        serde_json::json!({
            "enabled": self.style.enabled,
            "visible": self.visible,
            "mode": mode,
            "motion": motion,
            "rows": self.displayed.len(),
            "projected_rows": self
                .rows
                .iter()
                .map(|row| row.item.line.text.clone())
                .collect::<Vec<_>>(),
            "width": self.desired_width,
            "height": self.desired_height,
            "scale": self.style.scale,
            "transition": self.style.transition,
            "non_occlusive": self.style.non_occlusive,
            "hovered": self.hovered,
        })
    }

    fn configure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.released {
            return;
        }
        let style = cx
            .global::<preferences::Preferences>()
            .dynamic_island
            .clone();
        if style.always_on_top != self.style.always_on_top {
            native::configure(window, style.always_on_top, None, cx);
        }
        let geometry_changed = style.scale != self.style.scale || style.weight != self.style.weight;
        let transition_changed = style.transition != self.style.transition;
        let placement_changed = style.snap_centered != self.style.snap_centered;
        let stored_placement_changed = style.placement != self.style.placement;
        let stored_placement = style.placement;
        self.style = style;
        if transition_changed {
            self.motion = Motion::Idle;
            self.smooth_width = None;
            self.pending.clear();
        }
        if stored_placement_changed {
            self.mode =
                stored_placement.map_or(DynamicIslandMode::Snapped, |placement| placement.mode);
            if let Some(placement) = stored_placement {
                let origin = point(px(placement.x), px(placement.y));
                #[cfg(not(target_os = "windows"))]
                {
                    self.last_requested_origin = Some(origin);
                }
                native::resize_at(window, window.viewport_size(), Some(origin), cx);
            }
        }
        if self.style.non_occlusive {
            self.drag = None;
        }
        if geometry_changed {
            self.geometry_key = None;
            self.load_cover(window.scale_factor(), cx);
        }
        if cx.reduce_motion() && !matches!(self.motion, Motion::Idle) {
            self.motion = Motion::Idle;
            self.pending.clear();
            self.displayed.clear();
            self.rows.clear();
            self.geometry_key = None;
        }
        if placement_changed && self.is_snapped() {
            self.resize_current(window, cx, true);
            let origin = self.origin_for(self.desired_width, window, cx);
            self.persist_placement(cx, origin, DynamicIslandMode::Snapped);
        }
        if !self.style.enabled {
            self.cursor_poll = None;
            self.wake = None;
        }
        self.sync_cursor_poll(window, cx);
        if self.visible {
            cx.notify();
        }
    }

    fn is_snapped(&self) -> bool {
        self.mode == DynamicIslandMode::Snapped
    }

    fn sync_cursor_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visible =
            !self.released && self.style.enabled && crate::visibility::window_visible(window);
        if !self.visible {
            self.cursor_poll = None;
            self.wake = None;
            self.hovered = false;
            return;
        }
        if !self.style.non_occlusive {
            self.cursor_poll = None;
            self.hovered = false;
            if cfg!(target_os = "windows") {
                native::cursor_inside_passthrough(window, false);
            }
            return;
        }
        if !cfg!(target_os = "windows") {
            self.cursor_poll = None;
            return;
        }
        self.hovered = native::cursor_inside_passthrough(window, true);
        if self.cursor_poll.is_some() {
            return;
        }
        let handle = window.window_handle();
        self.cursor_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let running = handle.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this.released
                            || !this.style.enabled
                            || !this.style.non_occlusive
                            || !crate::visibility::window_visible(window)
                        {
                            this.cursor_poll = None;
                            this.hovered = false;
                            return false;
                        }
                        let hovered = native::cursor_inside_passthrough(window, true);
                        if hovered != this.hovered {
                            this.hovered = hovered;
                            cx.notify();
                        }
                        true
                    })
                });
                if !matches!(running, Ok(Ok(true))) {
                    break;
                }
            }
        }));
    }

    fn load_cover(&mut self, scale: f32, cx: &mut Context<Self>) {
        if self.artwork_bytes.is_empty() {
            self.cover = None;
            self.cover_task = None;
            return;
        }
        let bytes = self.artwork_bytes.clone();
        let revision = self.artwork_revision;
        let edge = (BASE_HEIGHT * self.style.scale * 0.65 * scale)
            .round()
            .max(1.) as u32;
        self.cover_task = Some(cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    crate::image_decode::playback_thumbnail(&bytes, edge)
                        .map(crate::image_decode::render_image)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.artwork_revision != revision || this.artwork_bytes.is_empty() {
                    return;
                }
                this.cover = decoded.ok();
                this.cover_task = None;
                cx.notify();
            });
        }));
    }

    fn resize_current(&mut self, window: &mut Window, cx: &mut Context<Self>, force: bool) {
        let width = self.desired_width.max(1.);
        let height = self.desired_height.max(1.);
        self.resize_to(width, height, window, cx, force);
    }

    fn resize_to(&mut self, width: f32, height: f32, window: &mut Window, cx: &App, force: bool) {
        if !force
            && (width - self.desired_width).abs() < 0.75
            && (height - self.desired_height).abs() < 0.75
        {
            return;
        }
        let width = width.max(1.).round();
        let height = height.max(1.).round();
        self.desired_width = width;
        self.desired_height = height;
        let origin = self.origin_for(width, window, cx);
        #[cfg(not(target_os = "windows"))]
        {
            self.last_requested_origin = Some(origin);
        }
        native::resize_at(window, size(px(width), px(height)), Some(origin), cx);
    }

    fn smooth_window_width(&mut self, target: f32, now: Instant) -> (f32, bool) {
        let Motion::Smooth(started) = self.motion else {
            self.smooth_width = None;
            return (target, false);
        };
        let target = target.round();
        let current = self.smooth_width.map(|transition| transition.sample(now).0);
        let transition = match self.smooth_width {
            Some(transition) if (transition.to - target).abs() < 0.75 => transition,
            Some(_) => SmoothWidth {
                from: current.unwrap_or(self.desired_width),
                to: target,
                started: now,
            },
            None => SmoothWidth {
                from: self.desired_width,
                to: target,
                started,
            },
        };
        let (width, animating) = transition.sample(now);
        self.smooth_width = animating.then_some(transition);
        (width.round(), animating)
    }

    fn origin_for(&self, width: f32, window: &Window, cx: &App) -> Point<Pixels> {
        let mut origin = window.bounds().origin;
        if self.is_snapped()
            && let Some(bounds) = native::work_area(window)
                .or_else(|| cx.primary_display().map(|display| display.bounds()))
        {
            origin.y = bounds.origin.y;
            if self.style.snap_centered {
                origin.x = bounds.origin.x + (bounds.size.width - px(width)) / 2.;
            }
        }
        origin
    }

    fn persist_placement(&mut self, cx: &mut App, origin: Point<Pixels>, mode: DynamicIslandMode) {
        let placement = preferences::DynamicIslandPlacement {
            x: f32::from(origin.x),
            y: f32::from(origin.y),
            mode,
        };
        if self.style.placement != Some(placement) {
            self.style.placement = Some(placement);
            preferences::change(cx, |p| p.dynamic_island.placement = Some(placement));
        }
    }

    fn drag_events(&self, cx: &Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    if event.pressed_button != Some(MouseButton::Left) {
                        let _ = moved.update(cx, |this, _| {
                            this.drag = None;
                        });
                        return;
                    }
                    let _ = moved.update(cx, |this, cx| {
                        if let Some(drag) = &this.drag {
                            drag.update_dynamic_island(window, cx);
                        }
                    });
                });
                let released = entity.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                        return;
                    }
                    let _ = released.update(cx, |this, cx| {
                        if let Some(drag) = this.drag.take() {
                            let origin = drag
                                .update_dynamic_island(window, cx)
                                .unwrap_or_else(|| window.bounds().origin);
                            this.finish_drag(window, cx, origin);
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn finish_drag(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        mut origin: Point<Pixels>,
    ) {
        let bounds = window.bounds();
        let work_area = native::work_area(window)
            .or_else(|| cx.primary_display().map(|display| display.bounds()));
        let top = work_area.map_or(origin.y, |area| area.origin.y);
        let snapped = (origin.y - top).abs() <= px(SNAP_THRESHOLD);
        let mode = if snapped {
            DynamicIslandMode::Snapped
        } else {
            DynamicIslandMode::Floating
        };
        if snapped {
            origin.y = top;
            if self.style.snap_centered
                && let Some(area) = work_area
            {
                origin.x = area.origin.x + (area.size.width - bounds.size.width) / 2.;
            }
            native::resize_at(window, window.viewport_size(), Some(origin), cx);
        }
        self.mode = mode;
        self.persist_placement(cx, origin, mode);
    }

    fn build_rows(&self, items: &[Item], window: &Window, cx: &App, position: f64) -> Vec<Row> {
        let font = &cx
            .global::<preferences::fonts::ResolvedFonts>()
            .dynamic_island;
        let main_size = (BASE_HEIGHT * self.style.scale * 0.5).round().max(13.);
        let sub_size = (main_size * 0.65).round().max(11.);
        items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let font_size = if index == 0 { main_size } else { sub_size };
                let mut face = font.clone();
                face.weight = FontWeight(self.style.weight);
                let style = LyricTextStyle::island(&self.style, font_size, Self::word_timed(item));
                Row {
                    item: item.clone(),
                    geometry: Rc::new(Geometry::new(item, &face, &style, window)),
                    activated: position,
                }
            })
            .collect()
    }

    fn word_timed(item: &Item) -> bool {
        item.line.words.len() > 1
            && item
                .line
                .words
                .iter()
                .any(|word| word.end_time > word.start_time)
    }

    fn same_items(&self, items: &[Item]) -> bool {
        self.displayed.len() == items.len()
            && self
                .displayed
                .iter()
                .zip(items)
                .all(|(old, new)| old.same_presentation(new))
    }

    fn ensure_geometry(&mut self, window: &Window, cx: &App, position: f64) {
        let fonts = cx.global::<preferences::fonts::ResolvedFonts>();
        let key = (
            fonts.revision,
            (self.style.scale * 1000.).round() as u32,
            (self.style.weight * 10.).round() as u32,
        );
        if self.geometry_key != Some(key) || self.rows.len() != self.displayed.len() {
            self.rows = self.build_rows(&self.displayed, window, cx, position);
            self.geometry_key = Some(key);
        }
    }

    fn content_size(&self, window: &Window, cx: &App) -> (f32, f32, f32, f32, f32) {
        let row_height = (BASE_HEIGHT * self.style.scale).round();
        let main_size = (BASE_HEIGHT * self.style.scale * 0.5).round().max(13.);
        let sub_size = (main_size * 0.65).round().max(11.);
        let sub_height = (sub_size * 1.2).round();
        let has_sub = self.rows.len() > 1;
        let height = row_height + if has_sub { sub_height } else { 0. };
        let padding = (row_height * 0.4).round();
        let cover = (row_height * 0.65).round();
        let gap = (row_height * 0.25).round();
        let text_width = self
            .rows
            .iter()
            .map(|row| row.geometry.width)
            .fold(1., f32::max);
        let display_limit = native::work_area(window)
            .map(|area| f32::from(area.size.width) * 0.55)
            .or_else(|| {
                cx.primary_display()
                    .map(|display| f32::from(display.bounds().size.width) * 0.55)
            })
            .unwrap_or(MAX_WIDTH);
        let max_width = MAX_WIDTH
            .min(display_limit)
            .max(padding * 2. + cover + gap + 1.);
        let available_text = (max_width - padding * 2. - cover - gap).max(1.);
        let text_width = text_width.min(available_text);
        let overshoot = if self.style.transition == DynamicIslandTransition::Bounce {
            (text_width * 0.15).ceil()
        } else {
            0.
        };
        let width = (padding * 2. + cover + gap + text_width + overshoot)
            .max(padding * 2. + cover + gap + 1.)
            .min(max_width);
        (width, height, padding, cover, gap)
    }

    fn accept_projection(&mut self, items: Vec<Item>, now: Instant, reduce_motion: bool) {
        if reduce_motion {
            if !self.same_items(&items) {
                self.displayed = items;
                self.pending.clear();
                self.motion = Motion::Idle;
                self.smooth_width = None;
                self.geometry_key = None;
            }
            return;
        }
        if self.displayed.is_empty() {
            self.displayed = items;
            self.motion = Motion::Idle;
        } else if self.same_items(&items) {
            if matches!(self.motion, Motion::BounceShrink(_)) {
                self.pending = items;
            }
        } else if matches!(self.motion, Motion::BounceShrink(_)) {
            self.pending = items;
        } else {
            match self.style.transition {
                DynamicIslandTransition::Bounce => {
                    self.pending = items;
                    self.motion = Motion::BounceShrink(now);
                }
                DynamicIslandTransition::Smooth => {
                    self.displayed = items;
                    self.motion = Motion::Smooth(now);
                    self.smooth_width = None;
                    self.geometry_key = None;
                }
            }
        }
    }

    fn transition_pose(&mut self, now: Instant) -> (f32, f32, f32, bool) {
        match self.motion {
            Motion::Idle => (1., 0., 1., false),
            Motion::BounceShrink(start) => {
                let raw = now.duration_since(start).as_secs_f32() / BOUNCE_SHRINK;
                if raw >= 1. {
                    self.displayed = std::mem::take(&mut self.pending);
                    self.geometry_key = None;
                    self.motion = Motion::BounceExpand(now);
                    (0., 0., 1., true)
                } else {
                    let eased = Easing::CubicBezier {
                        x1: 0.42,
                        y1: 0.,
                        x2: 1.,
                        y2: 1.,
                    }
                    .sample(raw);
                    (1. - eased, 0., 1., true)
                }
            }
            Motion::BounceExpand(start) => {
                let raw = now.duration_since(start).as_secs_f32() / BOUNCE_EXPAND;
                if raw >= 1. {
                    self.motion = Motion::Idle;
                    (1., 0., 1., false)
                } else {
                    let eased = Easing::CubicBezier {
                        x1: 0.34,
                        y1: 1.56,
                        x2: 0.64,
                        y2: 1.,
                    }
                    .sample(raw);
                    (eased.clamp(0., 1.15), 0., 1., true)
                }
            }
            Motion::Smooth(start) => {
                let raw = now.duration_since(start).as_secs_f32() / SMOOTH_DURATION;
                if raw >= 1. {
                    self.motion = Motion::Idle;
                    (1., 0., 1., false)
                } else {
                    let eased = Easing::CubicBezier {
                        x1: 0.33,
                        y1: 1.,
                        x2: 0.68,
                        y2: 1.,
                    }
                    .sample(raw);
                    (1., 10. * (1. - eased), eased, true)
                }
            }
        }
    }

    fn schedule(&mut self, wake: timing::Wake, window: &mut Window, cx: &mut Context<Self>) {
        if self.released || !self.visible || !crate::visibility::window_visible(window) {
            self.wake = None;
            return;
        }
        match wake {
            timing::Wake::Idle => self.wake = None,
            timing::Wake::Frame => {
                self.wake = None;
                window.request_animation_frame();
            }
            timing::Wake::At(position) => {
                let clock = LyricClock::new(
                    &self.playback,
                    cx.global::<preferences::Preferences>()
                        .lyric_offsets
                        .get(&self.playback),
                );
                let Some(deadline) = clock.deadline(position) else {
                    self.wake = None;
                    return;
                };
                if self.wake.as_ref().is_some_and(|(old, _)| *old == deadline) {
                    return;
                }
                self.wake = Some((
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
                ));
            }
        }
    }
}

impl Render for DynamicIsland {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let visible =
            !self.released && self.style.enabled && crate::visibility::window_visible(window);
        if visible != self.visible
            || (cfg!(target_os = "windows")
                && visible
                && self.style.non_occlusive
                && self.cursor_poll.is_none())
        {
            self.sync_cursor_poll(window, cx);
        }
        if !visible {
            return div().id("dynamic-island-root").size_full();
        }
        let playback = self.playback.clone();
        let lyrics = self.lyrics.clone();
        let offset = cx
            .global::<preferences::Preferences>()
            .lyric_offsets
            .get(&playback);
        let fallback_title = if !playback.title.is_empty() {
            playback.title.clone()
        } else {
            "Sumi".to_owned()
        };
        let clock = LyricClock::new(&playback, offset);
        let position = clock.at(Instant::now());
        let options = ProjectionOptions {
            translation: self.style.show_translation,
            double_line: self.style.double_line,
            alignment: preferences::DesktopAlignment::Center,
            auto_timing: false,
            placeholder_title: fallback_title,
            fallback_artist: !playback.artist.is_empty(),
            keep_empty_secondary: true,
        };
        let items = self
            .projection
            .sync_with_options(&playback, &lyrics, position, options)
            .to_vec();
        self.accept_projection(items, Instant::now(), cx.reduce_motion());
        self.ensure_geometry(window, cx, position);

        let now = Instant::now();
        let (width_factor, vertical_offset, motion_opacity, animating) = self.transition_pose(now);
        if animating {
            window.request_animation_frame();
        }
        if self.geometry_key.is_none() {
            self.ensure_geometry(window, cx, position);
        }
        let (target_width, height, padding, cover_size, gap) = self.content_size(window, cx);
        let (width, width_animating) = self.smooth_window_width(target_width, now);
        if width_animating {
            window.request_animation_frame();
        }
        self.resize_to(width, height, window, cx, false);
        let row_height = (BASE_HEIGHT * self.style.scale).round();
        let cover_radius = (cover_size * 0.35).round().max(6.);
        let slot_width = (width - padding * 2. - cover_size - gap).max(1.);
        let old_content_width = self
            .rows
            .iter()
            .map(|row| row.geometry.width)
            .fold(1., f32::max)
            .min(slot_width);
        let target_content_width = self
            .rows
            .iter()
            .map(|row| row.geometry.width)
            .fold(1., f32::max);
        let current_slot = if matches!(self.motion, Motion::BounceShrink(_)) {
            smooth_width_content_slot(slot_width, old_content_width, width_factor, true)
        } else if matches!(self.motion, Motion::BounceExpand(_)) {
            smooth_width_content_slot(slot_width, target_content_width, width_factor, true)
        } else {
            smooth_width_content_slot(
                slot_width,
                target_content_width,
                1.,
                self.style.transition == DynamicIslandTransition::Bounce,
            )
        };
        let content_width = padding * 2. + cover_size + gap + current_slot;
        let content_left = ((width - content_width) / 2.).max(0.);
        let text_left = content_left + padding + cover_size + gap;
        let main_size = (BASE_HEIGHT * self.style.scale * 0.5).round().max(13.);
        let sub_size = (main_size * 0.65).round().max(11.);
        let sub_height = (sub_size * 1.2).round();
        let advancing = playback.playing && position < clock.end();
        let mut wake = if animating {
            timing::Wake::Frame
        } else {
            timing::Wake::Idle
        };
        for (index, row) in self.rows.iter().enumerate() {
            let font_size = if index == 0 { main_size } else { sub_size };
            if advancing {
                let style =
                    LyricTextStyle::island(&self.style, font_size, Self::word_timed(&row.item));
                wake = wake.merge(row.geometry.wake(&row.item, &style, position));
                if row.geometry.width > slot_width + 0.5 && !row.item.placeholder {
                    let start = row.item.line.time;
                    let end = row.item.line.end_time.unwrap_or(start);
                    wake = wake.merge(timing::Wake::during(
                        content::scroll_range(row.activated, start, end),
                        position,
                    ));
                }
            }
        }
        if advancing
            && position < clock.end()
            && let Some(next) = self
                .projection
                .next_change(position)
                .filter(|time| *time < clock.end())
        {
            wake = wake.merge(timing::Wake::At(next));
        }
        if matches!(wake, timing::Wake::At(next) if next >= clock.end()) {
            wake = timing::Wake::Idle;
        }
        self.schedule(wake, window, cx);

        let bg = self.style.background;
        let content_opacity = if self.style.non_occlusive && self.hovered {
            0.
        } else {
            1.
        };
        let target_radius = if self.is_snapped() {
            (row_height * 0.6).round()
        } else {
            (height / 2.).round()
        };
        let radius = motion::transition(
            "dynamic-island-radius",
            target_radius,
            crate::controls::ease(300),
            window,
            cx,
        );
        let opacity = motion::transition(
            "dynamic-island-hover",
            content_opacity,
            crate::controls::ease(200),
            window,
            cx,
        );
        let background = div()
            .absolute()
            .size_full()
            .bg(crate::controls::tint(bg.rgb, bg.alpha))
            .when(self.is_snapped(), |background| {
                background
                    .rounded_tl(px(0.))
                    .rounded_tr(px(0.))
                    .rounded_bl(px(radius))
                    .rounded_br(px(radius))
            })
            .when(!self.is_snapped(), |background| {
                background.rounded(px(radius))
            });
        let cover = self.cover.clone();
        let mut root = div()
            .id("dynamic-island-root")
            .size_full()
            .relative()
            .overflow_hidden()
            .font(crate::theme::app_font(cx))
            .text_color(rgb(tokens::WHITE))
            .cursor(CursorStyle::ClosedHand)
            .opacity(opacity)
            .child(background)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.style.non_occlusive {
                        this.drag = native::begin_drag(window, native::DragKind::Move);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if hover_updates_content(this.style.non_occlusive, cfg!(target_os = "windows")) {
                    this.hovered = *hovered;
                    cx.notify();
                }
            }))
            .child(self.drag_events(cx));
        if let Some(image) = cover {
            root = root.child(
                div()
                    .absolute()
                    .left(px(content_left + padding))
                    .top(px((row_height - cover_size) / 2.))
                    .size(px(cover_size))
                    .rounded(px(cover_radius))
                    .overflow_hidden()
                    .child(
                        img(image)
                            .size_full()
                            .rounded(px(cover_radius))
                            .object_fit(ObjectFit::Cover),
                    ),
            );
        } else {
            root = root.child(
                crate::theme::cover(cover_size, cover_radius)
                    .absolute()
                    .left(px(content_left + padding))
                    .top(px((row_height - cover_size) / 2.)),
            );
        }
        let mut row_children = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            let font_size = if index == 0 { main_size } else { sub_size };
            let line_height = if index == 0 { row_height } else { sub_height };
            let y = if index == 0 { 0. } else { row_height };
            let row_y = y + (line_height - row.geometry.height).max(0.) / 2. + vertical_offset;
            if current_slot <= 0.5 || motion_opacity <= 0. {
                continue;
            }
            let overflow = (row.geometry.width - current_slot).max(0.);
            let x_offset = if overflow > 0.5 && !row.item.placeholder {
                -overflow
                    * content::scroll_progress(
                        position,
                        row.activated,
                        row.item.line.time,
                        row.item.line.end_time.unwrap_or(row.item.line.time),
                    )
            } else {
                ((current_slot - row.geometry.width) / 2.).max(0.)
            };
            let geometry = row.geometry.clone();
            let item = row.item.clone();
            let style = LyricTextStyle::island(&self.style, font_size, Self::word_timed(&item));
            let pose = Pose {
                y: 0.,
                scale: 1.,
                opacity: motion_opacity
                    * if index > 0 && item.placeholder {
                        0.65
                    } else {
                        1.
                    },
            };
            let local_x = x_offset;
            let row_width = current_slot;
            let row_height = row.geometry.height;
            row_children.push(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let mask =
                            Bounds::new(bounds.origin, size(px(row_width), bounds.size.height));
                        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                            geometry.paint(
                                bounds.origin + point(px(local_x), px(0.)),
                                pose,
                                &item,
                                &style,
                                position,
                                window,
                            );
                        });
                    },
                )
                .absolute()
                .left(px(text_left))
                .top(px(row_y))
                .w(px(row_width))
                .h(px(row_height)),
            );
        }
        root.children(row_children)
    }
}

#[cfg(test)]
mod tests {
    use super::{SmoothWidth, hover_updates_content, smooth_width_content_slot};
    use std::time::{Duration, Instant};

    #[test]
    fn smooth_width_transitions_for_half_a_second_then_settles() {
        let started = Instant::now();
        let transition = SmoothWidth {
            from: 120.,
            to: 320.,
            started,
        };

        let (initial, active) = transition.sample(started);
        assert_eq!(initial, 120.);
        assert!(active);

        let (middle, active) = transition.sample(started + Duration::from_millis(250));
        assert!(active);
        assert!(middle > 120.);
        assert!(middle <= 320.);

        let shrinking = SmoothWidth {
            from: 620.,
            to: 100.,
            started,
        };
        for elapsed in [100, 250, 400] {
            let (width, active) = shrinking.sample(started + Duration::from_millis(elapsed));
            assert!((100. ..=620.).contains(&width));
            assert!(active);
        }

        let (settled, active) = transition.sample(started + Duration::from_millis(500));
        assert!(!active);
        assert_eq!(settled, 320.);
    }

    #[test]
    fn content_animation_never_exceeds_available_text_slot() {
        for (slot, width) in [(400., 620.), (100., 600.), (300., 100.)] {
            for factor in [0., 0.5, 1., 1.15] {
                let sampled = smooth_width_content_slot(slot, width, factor, true);
                assert!((0. ..=slot).contains(&sampled));
            }
        }
        assert_eq!(smooth_width_content_slot(200., 620., 1., false), 200.);
    }

    #[test]
    fn non_windows_hover_follows_non_occlusive_mode() {
        assert!(hover_updates_content(true, false));
        assert!(!hover_updates_content(false, false));
        assert!(!hover_updates_content(true, true));
    }
}

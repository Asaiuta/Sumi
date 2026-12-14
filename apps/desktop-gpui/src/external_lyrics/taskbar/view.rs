//! Windows taskbar lyric presentation. Lyric projection and glyph painting are
//! shared with the desktop lyric window and Dynamic Island.
use super::super::{
    Pose,
    content::{self, Item, Projection, ProjectionOptions},
    text::{Geometry, LyricTextStyle},
};
use super::native;
use crate::{
    actions::{self, Action},
    assets::Icon,
    controls::tint,
    lyric_clock::LyricClock,
    lyric_timing::Wake,
    preferences::{self, Preferences, TaskbarLyricColorMode, TaskbarLyricSettings},
    service_adapter::{Client, Lyrics, state::Playback},
    shortcuts,
    theme::tokens,
};
use gpui_component::InteractiveElementExt;
use gpui_kit::{
    base::{
        Button,
        motion::{self, Easing, Transition},
    },
    prelude::FluentBuilder,
    *,
};
#[cfg(feature = "native-probe")]
use std::cell::Cell;
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const LINE_MOTION: Duration = Duration::from_millis(400);
const MIN_CONTENT_WIDTH: f32 = 120.;

pub(super) fn shape_width(max_width: f32, content_width: f32, shrink: bool) -> f32 {
    if shrink {
        let maximum = max_width.max(1.);
        content_width
            .ceil()
            .clamp(MIN_CONTENT_WIDTH.min(maximum), maximum)
    } else {
        max_width
    }
}

struct Row {
    item: Item,
    geometry: Rc<Geometry>,
    activated: f64,
    from: Pose,
    target: Pose,
    started: Instant,
    exiting: bool,
}

impl Row {
    fn sample(&self, now: Instant) -> Pose {
        let t = (now.saturating_duration_since(self.started).as_secs_f32()
            / LINE_MOTION.as_secs_f32())
        .clamp(0., 1.);
        let t = t * t * (3. - 2. * t);
        self.from.mix(self.target, t)
    }

    fn complete(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= LINE_MOTION
    }

    fn begin_exit(&mut self, now: Instant) {
        let sampled = self.sample(now);
        self.from = sampled;
        self.target = Pose {
            y: sampled.y - 8.,
            scale: 0.96,
            opacity: 0.,
        };
        self.started = now;
        self.exiting = true;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OldRowAction {
    BeginExit,
    KeepExiting,
    Remove,
}

fn old_row_action(exiting: bool, complete: bool) -> OldRowAction {
    match (exiting, complete) {
        (false, _) => OldRowAction::BeginExit,
        (true, false) => OldRowAction::KeepExiting,
        (true, true) => OldRowAction::Remove,
    }
}

fn merge_next_change(wake: Wake, advancing: bool, end: f64, next: Option<f64>) -> Wake {
    if advancing && let Some(next) = next.filter(|time| *time < end) {
        wake.merge(Wake::At(next))
    } else {
        wake
    }
}

fn cover_decode_edge(scale_factor: f32) -> u32 {
    (48. * scale_factor).round().clamp(1., 320.) as u32
}

#[derive(Clone, Copy, PartialEq)]
struct GeometryKey {
    font_revision: u64,
    size: f32,
    weight: f32,
    double_line: bool,
}

struct RowUpdate<'a> {
    desired: &'a [Item],
    key: GeometryKey,
    content_height: f32,
    primary_size: f32,
    secondary_size: f32,
    window: &'a Window,
    cx: &'a App,
    now: Instant,
    position: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Unknown,
    Full,
    Content {
        max_width: i32,
        width: i32,
        height: i32,
        right: bool,
    },
}

pub(crate) struct TaskbarLyric {
    client: Arc<Client>,
    playback: Arc<Playback>,
    lyrics: Arc<Lyrics>,
    artwork_revision: u64,
    artwork_bytes: Arc<[u8]>,
    cover: Option<Arc<RenderImage>>,
    cover_task: Option<Task<()>>,
    cover_scale: f32,
    show_cover: bool,
    projection: Projection,
    rows: Vec<Row>,
    geometry_key: Option<GeometryKey>,
    anchor_right: bool,
    taskbar_light: bool,
    hovered: bool,
    shape_expanded: bool,
    collapse_task: Option<Task<()>>,
    hover_motion_until: Option<Instant>,
    #[cfg(feature = "native-probe")]
    painted_rows: Rc<Cell<u32>>,
    #[cfg(feature = "native-probe")]
    row_reuses: u64,
    #[cfg(feature = "native-probe")]
    row_creations: u64,
    #[cfg(feature = "native-probe")]
    geometry_resets: u64,
    applied_shape: Shape,
    wake: Option<(Instant, Task<()>)>,
    released: bool,
    _updates: Task<()>,
    _preferences: Subscription,
}

impl TaskbarLyric {
    fn effective_light(mode: TaskbarLyricColorMode, taskbar_light: bool) -> bool {
        match mode {
            TaskbarLyricColorMode::Taskbar => taskbar_light,
            TaskbarLyricColorMode::TaskbarInverse => !taskbar_light,
            TaskbarLyricColorMode::Light => true,
            TaskbarLyricColorMode::Dark => false,
        }
    }

    pub(crate) fn new(
        client: Arc<Client>,
        anchor_right: bool,
        taskbar_light: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title("Sumi Taskbar Lyric");
        let snapshot = client.state.snapshot();
        let subscription = client
            .updates
            .subscribe(crate::updates::PLAYBACK | crate::updates::LYRICS | crate::updates::ARTWORK);
        let cover_scale = window.scale_factor();
        let updates = crate::updates::observe(subscription, cx, |this, cx| {
            let snapshot = this.client.state.snapshot();
            let old_playback = this.playback.clone();
            let artwork_changed = this.artwork_revision != snapshot.artwork.revision
                || !Arc::ptr_eq(&this.artwork_bytes, &snapshot.artwork.bytes);
            this.playback = snapshot.playback.clone();
            this.lyrics = snapshot.lyrics.clone();
            if old_playback.file_path != this.playback.file_path
                || old_playback.seek_revision != this.playback.seek_revision
            {
                this.projection = Projection::default();
            }
            if artwork_changed {
                this.artwork_revision = snapshot.artwork.revision;
                this.artwork_bytes = snapshot.artwork.bytes.clone();
                this.load_cover(cx);
            }
            cx.notify();
        });
        let preferences =
            preferences::observe(preferences::Scope::TaskbarLyrics, cx, |this, cx| {
                let show_cover = cx.global::<Preferences>().taskbar_lyric.show_cover;
                if this.show_cover != show_cover {
                    this.show_cover = show_cover;
                    if show_cover {
                        this.load_cover(cx);
                    } else {
                        this.cover = None;
                        this.cover_task = None;
                    }
                }
                cx.notify();
            });
        let mut this = Self {
            client,
            playback: snapshot.playback.clone(),
            lyrics: snapshot.lyrics.clone(),
            artwork_revision: snapshot.artwork.revision,
            artwork_bytes: snapshot.artwork.bytes.clone(),
            cover: None,
            cover_task: None,
            cover_scale,
            show_cover: cx.global::<Preferences>().taskbar_lyric.show_cover,
            projection: Projection::default(),
            rows: Vec::new(),
            geometry_key: None,
            anchor_right,
            taskbar_light,
            hovered: false,
            shape_expanded: false,
            collapse_task: None,
            hover_motion_until: None,
            #[cfg(feature = "native-probe")]
            painted_rows: Rc::new(Cell::new(0)),
            #[cfg(feature = "native-probe")]
            row_reuses: 0,
            #[cfg(feature = "native-probe")]
            row_creations: 0,
            #[cfg(feature = "native-probe")]
            geometry_resets: 0,
            applied_shape: Shape::Full,
            wake: None,
            released: false,
            _updates: updates,
            _preferences: preferences,
        };
        this.load_cover(cx);
        this
    }

    pub(crate) fn update_layout(
        &mut self,
        anchor_right: bool,
        taskbar_light: bool,
        scale_factor: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        let scale_changed = self.cover_scale != scale_factor;
        let changed = self.anchor_right != anchor_right
            || self.taskbar_light != taskbar_light
            || scale_changed;
        if changed {
            self.anchor_right = anchor_right;
            self.taskbar_light = taskbar_light;
        }
        if scale_changed {
            self.cover_scale = scale_factor;
            self.load_cover(cx);
        }
        changed
    }

    #[cfg(feature = "native-probe")]
    pub(crate) fn probe_state(&self) -> serde_json::Value {
        serde_json::json!({
            "title": self.playback.title,
            "playback": self.playback.playing,
            "lyrics_track_matches": self.lyrics.track == self.playback.file_path,
            "lyric_line_count": self.lyrics.lines.len(),
            "projected_rows": self.rows.iter().map(|row| row.item.line.text.clone()).collect::<Vec<_>>(),
            "row_geometry": self.rows.iter().map(|row| serde_json::json!({
                "text": row.item.line.text,
                "width": row.geometry.width,
                "height": row.geometry.height,
                "opacity": row.sample(Instant::now()).opacity,
                "age_ms": Instant::now()
                    .saturating_duration_since(row.started)
                    .as_millis(),
                "exiting": row.exiting,
            })).collect::<Vec<_>>(),
            "geometry_key": self.geometry_key.map(|key| serde_json::json!({
                "font_revision": key.font_revision,
                "font_size": key.size,
                "font_weight": key.weight,
            })),
            "hovered": self.hovered,
            "taskbar_light": self.taskbar_light,
            "painted_rows": self.painted_rows.get(),
            "row_reuses": self.row_reuses,
            "row_creations": self.row_creations,
            "geometry_resets": self.geometry_resets,
            "applied_shape": match self.applied_shape {
                Shape::Unknown => "unknown",
                Shape::Full => "full",
                Shape::Content { .. } => "content",
            },
            "cover_loaded": self.cover.is_some(),
        })
    }

    pub(crate) fn release(&mut self) {
        self.released = true;
        self.wake = None;
        self.cover_task = None;
        self.collapse_task = None;
        self._updates = Task::ready(());
    }

    fn load_cover(&mut self, cx: &mut Context<Self>) {
        if !self.show_cover || self.artwork_bytes.is_empty() {
            self.cover = None;
            self.cover_task = None;
            return;
        }
        let bytes = self.artwork_bytes.clone();
        let revision = self.artwork_revision;
        let edge = cover_decode_edge(self.cover_scale);
        self.cover_task = Some(cx.spawn(async move |this, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    crate::image_decode::decode(&bytes, edge).map(crate::image_decode::render_image)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.show_cover
                    || this.artwork_revision != revision
                    || this.artwork_bytes.is_empty()
                {
                    return;
                }
                this.cover = image.ok();
                this.cover_task = None;
                cx.notify();
            });
        }));
    }

    fn text_style(
        style: &TaskbarLyricSettings,
        taskbar_light: bool,
        font_size: f32,
        word_by_word: bool,
    ) -> LyricTextStyle {
        let light = Self::effective_light(style.color_mode, taskbar_light);
        LyricTextStyle {
            font_size,
            word_by_word: style.word_by_word && word_by_word,
            auto_timing: false,
            played: preferences::Color::new(if light { 0x1a1a1a } else { tokens::WHITE }, 1.),
            unplayed: preferences::Color::new(
                if light { tokens::BLACK } else { tokens::WHITE },
                if light { 0.62 } else { 0.5 },
            ),
            stroke: preferences::Color::new(0, 0.),
            background_mask: false,
            mask: preferences::Color::new(0, 0.),
            vertical_padding: 0.,
        }
    }

    fn update_rows(&mut self, update: RowUpdate<'_>) {
        let RowUpdate {
            desired,
            key,
            content_height,
            primary_size,
            secondary_size,
            window,
            cx,
            now,
            position,
        } = update;
        let geometry_changed = self.geometry_key != Some(key);
        #[cfg(feature = "native-probe")]
        if geometry_changed {
            self.geometry_resets = self.geometry_resets.saturating_add(1);
        }
        let primary_height = primary_size * 1.4;
        let secondary_height = secondary_size * 1.4;
        let top_offset = if key.double_line {
            ((content_height - (primary_height + secondary_height)) / 2.).max(0.)
        } else {
            ((content_height - primary_height) / 2.).max(0.)
        };
        let old = std::mem::take(&mut self.rows);
        let mut remaining = old;
        let mut rows = Vec::with_capacity(desired.len() + 2);
        for (index, item) in desired.iter().enumerate() {
            let target = Pose {
                y: if index == 0 {
                    top_offset
                } else {
                    (top_offset + primary_height).max(0.)
                },
                scale: 1.,
                opacity: 1.,
            };
            let matched = (!geometry_changed)
                .then(|| {
                    remaining.iter().position(|row| {
                        !row.exiting
                            && row.item.key == item.key
                            && row.item.line.time == item.line.time
                            && row.item.line.end_time == item.line.end_time
                            && row.item.line.text == item.line.text
                            && row.item.line.translated == item.line.translated
                            && row.item.line.words == item.line.words
                            && row.item.next == item.next
                            && row.item.alignment == item.alignment
                    })
                })
                .flatten();
            if let Some(found) = matched {
                #[cfg(feature = "native-probe")]
                {
                    self.row_reuses = self.row_reuses.saturating_add(1);
                }
                let mut row = remaining.remove(found);
                let sampled = row.sample(now);
                let target_changed = row.target.y != target.y;
                row.item = item.clone();
                row.target = target;
                if target_changed {
                    row.from = sampled;
                    row.started = now;
                }
                rows.push(row);
            } else {
                #[cfg(feature = "native-probe")]
                {
                    self.row_creations = self.row_creations.saturating_add(1);
                }
                let size = if item.next {
                    secondary_size
                } else {
                    primary_size
                };
                let text_style = Self::text_style(
                    &cx.global::<Preferences>().taskbar_lyric,
                    self.taskbar_light,
                    size,
                    item.timed_with(true, false),
                );
                let mut font = cx
                    .global::<crate::preferences::fonts::ResolvedFonts>()
                    .taskbar_lyric
                    .clone();
                font.weight = FontWeight(key.weight);
                rows.push(Row {
                    item: item.clone(),
                    geometry: Rc::new(Geometry::new(item, &font, &text_style, window)),
                    activated: position.max(item.line.time),
                    from: Pose {
                        y: target.y + 8.,
                        scale: 0.96,
                        opacity: 0.,
                    },
                    target,
                    started: now,
                    exiting: false,
                });
            }
        }
        for mut row in remaining {
            match old_row_action(row.exiting, row.complete(now)) {
                OldRowAction::BeginExit => {
                    row.begin_exit(now);
                    rows.push(row);
                }
                OldRowAction::KeepExiting => rows.push(row),
                OldRowAction::Remove => {}
            }
        }
        self.geometry_key = Some(key);
        self.rows = rows;
    }

    fn hover_progress(&self, window: &mut Window, cx: &mut App) -> f32 {
        let hovered = self.hovered;
        motion::transition(
            "taskbar-lyric-hover",
            if hovered { 1. } else { 0. },
            Transition::new(Duration::from_millis(180)).easing(Easing::CubicBezier {
                x1: 0.22,
                y1: 1.,
                x2: 0.36,
                y2: 1.,
            }),
            window,
            cx,
        )
    }

    fn apply_shape(
        &mut self,
        content_width: f32,
        settings: &TaskbarLyricSettings,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let max_width = (f32::from(viewport.width) * scale).round() as i32;
        let height = (f32::from(viewport.height) * scale).round() as i32;
        let shrink =
            settings.auto_max_width && settings.auto_adjust_occupied_space && !self.shape_expanded;
        let shape = if shrink {
            let wanted = shape_width(f32::from(viewport.width), content_width, true);
            Shape::Content {
                max_width,
                width: (wanted * scale).round() as i32,
                height,
                right: self.anchor_right,
            }
        } else {
            Shape::Full
        };
        if self.applied_shape == shape {
            return;
        }
        self.applied_shape = shape;
        let entity = cx.entity();
        let owner = window.window_handle();
        let mut app = cx.to_async();
        cx.foreground_executor()
            .spawn(async move {
                let configured = (|| -> anyhow::Result<()> {
                    let hwnd = owner.update(&mut app, |_, window, _| {
                        crate::platform::win32_window_handle(window).map(|handle| handle.hwnd.get())
                    })??;
                    match shape {
                        Shape::Unknown => Ok(()),
                        Shape::Full => native::clear_shape(hwnd),
                        Shape::Content {
                            max_width,
                            width,
                            height,
                            right,
                        } => native::set_shape(hwnd, max_width, width, height, right),
                    }
                })();
                if let Err(error) = configured {
                    log::warn!("Cannot apply taskbar lyric window region: {error:#}");
                    entity.update(&mut app, |this, cx| {
                        if this.applied_shape == shape {
                            this.applied_shape = Shape::Unknown;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
    }

    fn control_button(
        &self,
        id: &'static str,
        icon: Icon,
        action: shortcuts::Action,
        edge: f32,
        ink: u32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Button::new(id)
            .size(px(edge))
            .flex_shrink_0()
            .rounded(px(6.))
            .p_0()
            .border_1()
            .border_color(tint(ink, 0.24))
            .bg(transparent_black())
            .shadow_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |el| el.bg(tint(ink, 0.16)))
            .active(move |el| el.bg(tint(ink, 0.16)))
            .child(svg().path(icon.path()).size(px(14.)).text_color(rgb(ink)))
            .on_click(cx.listener(move |_, _, _, cx| {
                actions::dispatch(Action::Shortcut(action), cx);
            }))
    }
}

impl Render for TaskbarLyric {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.released {
            return div().id("taskbar-lyric-root").size_full();
        }
        let settings = cx.global::<Preferences>().taskbar_lyric.clone();
        let now = Instant::now();
        let playback_end = LyricClock::new(
            &self.playback,
            cx.global::<Preferences>().lyric_offsets.get(&self.playback),
        );
        let position = playback_end.at(now);
        let playback_end = playback_end.end();
        let placeholder = if self.playback.title.is_empty() {
            "Sumi".to_owned()
        } else {
            self.playback.title.clone()
        };
        let projected = self
            .projection
            .sync_with_options(
                &self.playback,
                &self.lyrics,
                position,
                ProjectionOptions {
                    translation: settings.double_line && settings.show_translation,
                    double_line: settings.double_line,
                    alignment: preferences::DesktopAlignment::Left,
                    auto_timing: false,
                    placeholder_title: placeholder,
                    fallback_artist: true,
                    keep_empty_secondary: false,
                },
            )
            .to_vec();

        let viewport = window.viewport_size();
        let height = f32::from(viewport.height).max(1.);
        let line_units = if settings.double_line { 1.82 } else { 1. };
        let inset = ((height - settings.font_size * 1.4 * line_units) / 2.).clamp(1., 4.);
        let content_height = (height - inset * 2.).max(1.);
        let primary_size = settings.font_size.min(content_height / (1.4 * line_units));
        let secondary_size = primary_size * 0.82;
        let geometry_key = GeometryKey {
            font_revision: cx
                .global::<crate::preferences::fonts::ResolvedFonts>()
                .revision,
            size: primary_size,
            weight: settings.font_weight,
            double_line: settings.double_line,
        };
        self.update_rows(RowUpdate {
            desired: &projected,
            key: geometry_key,
            content_height,
            primary_size,
            secondary_size,
            window,
            cx,
            now,
            position,
        });

        let hover = self.hover_progress(window, cx);
        let lyric_opacity = motion::transition(
            "taskbar-lyric-line-fade",
            if self.hovered { 0. } else { 1. },
            crate::controls::ease(180),
            window,
            cx,
        );
        let song_info_opacity = motion::transition(
            "taskbar-lyric-song-info",
            if self.hovered { 1. } else { 0. },
            crate::controls::ease(180).delay(if self.hovered {
                Duration::from_millis(80)
            } else {
                Duration::ZERO
            }),
            window,
            cx,
        );
        let button_edge = (content_height - 8.).max(24.);
        let controls_width_target = button_edge * 3. + 16.;
        let controls_width = motion::transition(
            "taskbar-lyric-controls-width",
            if self.hovered {
                controls_width_target
            } else {
                0.
            },
            Transition::new(Duration::from_millis(450)).easing(Easing::CubicBezier {
                x1: 0.22,
                y1: 1.,
                x2: 0.36,
                y2: 1.,
            }),
            window,
            cx,
        );
        let controls_opacity = motion::transition(
            "taskbar-lyric-controls-opacity",
            if self.hovered { 1. } else { 0. },
            Transition::new(Duration::from_millis(250)).delay(if self.hovered {
                Duration::from_millis(100)
            } else {
                Duration::ZERO
            }),
            window,
            cx,
        );
        let cover_width = if settings.show_cover {
            content_height
        } else {
            0.
        };
        let cover_gap = if settings.show_cover { 8. } else { 0. };
        let lyric_margin = 8.;
        let text_width = (f32::from(viewport.width)
            - 12.
            - cover_width
            - cover_gap
            - controls_width
            - lyric_margin)
            .max(1.);
        let advancing = self.playback.playing && position < playback_end;
        let hover_animating = self.hover_motion_until.is_some_and(|until| now < until);
        if !hover_animating {
            self.hover_motion_until = None;
        }
        let mut wake = if hover_animating || self.rows.iter().any(|row| !row.complete(now)) {
            Wake::Frame
        } else {
            Wake::Idle
        };
        wake = merge_next_change(
            wake,
            advancing,
            playback_end,
            self.projection.next_change(position),
        );
        let mut desired_content_width =
            12. + cover_width + cover_gap + controls_width + lyric_margin;
        for row in self.rows.iter() {
            let pose = row.sample(now);
            if pose.opacity <= 0.01 {
                continue;
            }
            let size = if row.item.next {
                secondary_size
            } else {
                primary_size
            };
            let style = Self::text_style(
                &settings,
                self.taskbar_light,
                size,
                row.item.timed_with(true, false),
            );
            let width = row.geometry.width * pose.scale;
            let overflow = if row.exiting {
                0.
            } else {
                (width - text_width).max(0.)
            };
            let line_end = row.item.line.end_time.unwrap_or(row.item.line.time);
            if advancing && !row.exiting {
                wake = wake.merge(row.geometry.wake(&row.item, &style, position));
                if overflow > 0.5 && !row.item.placeholder {
                    wake = wake.merge(Wake::during(
                        content::scroll_range(row.activated, row.item.line.time, line_end),
                        position,
                    ));
                }
            }
            if !row.exiting {
                desired_content_width = desired_content_width.max(
                    12. + cover_width
                        + cover_gap
                        + controls_width
                        + lyric_margin
                        + row.geometry.width,
                );
            }
        }
        if matches!(wake, Wake::Frame) {
            self.wake = None;
            window.request_animation_frame();
        } else if let Wake::At(target_position) = wake
            && target_position < playback_end
        {
            let clock = LyricClock::new(
                &self.playback,
                cx.global::<Preferences>().lyric_offsets.get(&self.playback),
            );
            if let Some(deadline) = clock.deadline(target_position) {
                if !self.wake.as_ref().is_some_and(|(old, _)| *old == deadline) {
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
            } else {
                self.wake = None;
            }
        } else {
            self.wake = None;
        }

        self.apply_shape(desired_content_width, &settings, window, cx);

        let taskbar_font = cx
            .global::<crate::preferences::fonts::ResolvedFonts>()
            .taskbar_lyric
            .clone();
        let mut root = div()
            .id("taskbar-lyric-root")
            .size_full()
            .px(px(6.))
            .flex()
            .items_center()
            .overflow_hidden()
            .relative()
            .font(taskbar_font)
            .font_weight(FontWeight(settings.font_weight))
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if this.hovered != *hovered {
                    this.hovered = *hovered;
                    this.hover_motion_until = Some(
                        Instant::now()
                            + if *hovered {
                                Duration::from_millis(450)
                            } else {
                                Duration::from_millis(490)
                            },
                    );
                    this.collapse_task = None;
                    if *hovered {
                        this.shape_expanded = true;
                    } else {
                        this.collapse_task = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(490))
                                .await;
                            let _ = this.update(cx, |this, cx| {
                                if !this.hovered {
                                    this.shape_expanded = false;
                                    this.collapse_task = None;
                                    cx.notify();
                                }
                            });
                        }));
                    }
                    cx.notify();
                }
            }))
            .on_double_click(cx.listener(|_, _, _, cx| {
                actions::dispatch(Action::ShowWindow, cx);
            }));
        if settings.show_background {
            let background_alpha = if Self::effective_light(settings.color_mode, self.taskbar_light)
            {
                0.08
            } else {
                0.12
            };
            let background = if Self::effective_light(settings.color_mode, self.taskbar_light) {
                rgb(0x000000)
            } else {
                rgb(0xffffff)
            };
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.))
                    .bg(background)
                    .opacity(hover * background_alpha),
            );
        }

        let cover_edge = (content_height - 8.).max(1.);
        let cover = self.cover.clone();
        let cover_el = if settings.show_cover {
            Some(
                div()
                    .size(px(content_height))
                    .flex_shrink_0()
                    .p(px(4.))
                    .child(cover.map_or_else(
                        || crate::theme::cover(cover_edge, 6.).into_any_element(),
                        |image| {
                            img(image)
                                .size_full()
                                .rounded(px(6.))
                                .object_fit(ObjectFit::Cover)
                                .into_any_element()
                        },
                    )),
            )
        } else {
            None
        };
        let ink = if Self::effective_light(settings.color_mode, self.taskbar_light) {
            0x1a1a1a
        } else {
            tokens::WHITE
        };
        let controls = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .w(px(controls_width))
            .overflow_hidden()
            .opacity(controls_opacity)
            .children([
                self.control_button(
                    "taskbar-previous",
                    Icon::SkipBack,
                    shortcuts::Action::Previous,
                    cover_edge.max(24.),
                    ink,
                    cx,
                )
                .into_any_element(),
                self.control_button(
                    "taskbar-toggle-play",
                    if self.playback.playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    shortcuts::Action::TogglePlay,
                    cover_edge.max(24.),
                    ink,
                    cx,
                )
                .into_any_element(),
                self.control_button(
                    "taskbar-next",
                    Icon::SkipForward,
                    shortcuts::Action::Next,
                    cover_edge.max(24.),
                    ink,
                    cx,
                )
                .into_any_element(),
            ]);
        let mut lyric_layer = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .opacity(lyric_opacity)
            .children(self.rows.iter().enumerate().filter_map(|(index, row)| {
                let now = Instant::now();
                let pose = row.sample(now);
                if pose.opacity <= 0.01 {
                    return None;
                }
                let size = if row.item.next {
                    secondary_size
                } else {
                    primary_size
                };
                let style = Self::text_style(
                    &settings,
                    self.taskbar_light,
                    size,
                    row.item.timed_with(true, false),
                );
                let text_width = (f32::from(viewport.width)
                    - 12.
                    - cover_width
                    - cover_gap
                    - controls_width
                    - lyric_margin)
                    .max(1.);
                let width = row.geometry.width * pose.scale;
                let overflow = if row.exiting {
                    0.
                } else {
                    (width - text_width).max(0.)
                };
                let end = row.item.line.end_time.unwrap_or(row.item.line.time);
                let x = if overflow > 0.5 {
                    -overflow
                        * content::scroll_progress(position, row.activated, row.item.line.time, end)
                } else if self.anchor_right {
                    (text_width - width).max(0.)
                } else {
                    0.
                };
                let geometry = row.geometry.clone();
                let item = row.item.clone();
                let row_position = position;
                let row_pose = Pose {
                    y: 0.,
                    scale: pose.scale,
                    opacity: pose.opacity,
                };
                let origin_x = x;
                let row_height = row.geometry.height;
                #[cfg(feature = "native-probe")]
                let painted_rows = self.painted_rows.clone();
                let child = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        #[cfg(feature = "native-probe")]
                        painted_rows.set(painted_rows.get().saturating_add(1));
                        let origin = bounds.origin + point(px(origin_x), px(0.));
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            geometry.paint(origin, row_pose, &item, &style, row_position, window);
                        });
                    },
                )
                .absolute()
                .left_0()
                .top(px(pose.y + (row_height - row_height * pose.scale) / 2.))
                .w(px(text_width))
                .h(px((row_height * pose.scale).max(1.)));
                let _ = index;
                Some(child)
            }));
        let title = if self.playback.title.is_empty() {
            "Sumi"
        } else {
            self.playback.title.as_str()
        };
        let artist = if self.playback.artist.is_empty() {
            crate::tr!("desktop_lyrics.unknown_artist")
        } else {
            self.playback.artist.as_str()
        };
        let mut song_info = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .justify_evenly()
            .overflow_hidden()
            .when(self.anchor_right, |element| element.items_end())
            .opacity(song_info_opacity);
        song_info = song_info.child(
            div()
                .w_full()
                .min_w_0()
                .whitespace_nowrap()
                .text_ellipsis()
                .when(self.anchor_right, |element| element.text_right())
                .text_size(px(primary_size))
                .line_height(px(primary_size * 1.4))
                .text_color(rgb(ink))
                .child(title.to_owned()),
        );
        if settings.double_line {
            song_info = song_info.child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .when(self.anchor_right, |element| element.text_right())
                    .text_size(px(secondary_size))
                    .line_height(px(secondary_size * 1.4))
                    .text_color(tint(
                        ink,
                        if Self::effective_light(settings.color_mode, self.taskbar_light) {
                            0.62
                        } else {
                            0.5
                        },
                    ))
                    .child(artist.to_owned()),
            );
        }
        lyric_layer = lyric_layer.child(song_info);
        root = root.child(
            div()
                .relative()
                .flex()
                .items_center()
                .w_full()
                .h(px(content_height))
                .when(self.anchor_right, |el| el.flex_row_reverse())
                .children(cover_el)
                .child(controls)
                .child(lyric_layer),
        );
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{OldRowAction, TaskbarLyric, cover_decode_edge, merge_next_change, old_row_action};
    use crate::lyric_timing::Wake;
    use crate::preferences::TaskbarLyricColorMode as Mode;

    #[test]
    fn forced_and_taskbar_color_modes_resolve_to_the_effective_theme() {
        assert!(TaskbarLyric::effective_light(Mode::Light, false));
        assert!(!TaskbarLyric::effective_light(Mode::Dark, true));
        assert!(TaskbarLyric::effective_light(Mode::Taskbar, true));
        assert!(!TaskbarLyric::effective_light(Mode::Taskbar, false));
        assert!(!TaskbarLyric::effective_light(Mode::TaskbarInverse, true));
        assert!(TaskbarLyric::effective_light(Mode::TaskbarInverse, false));
    }

    #[test]
    fn old_rows_enter_and_finish_the_exit_animation_at_the_right_boundaries() {
        assert_eq!(old_row_action(false, true), OldRowAction::BeginExit);
        assert_eq!(old_row_action(false, false), OldRowAction::BeginExit);
        assert_eq!(old_row_action(true, false), OldRowAction::KeepExiting);
        assert_eq!(old_row_action(true, true), OldRowAction::Remove);
    }

    #[test]
    fn next_lyric_deadline_wakes_only_while_playing_before_track_end() {
        assert_eq!(
            merge_next_change(Wake::Idle, true, 60., Some(12.)),
            Wake::At(12.)
        );
        assert_eq!(
            merge_next_change(Wake::At(20.), true, 60., Some(12.)),
            Wake::At(12.)
        );
        assert_eq!(
            merge_next_change(Wake::Idle, false, 60., Some(12.)),
            Wake::Idle
        );
        assert_eq!(
            merge_next_change(Wake::Idle, true, 60., Some(60.)),
            Wake::Idle
        );
    }

    #[test]
    fn cover_decode_uses_display_scale_with_a_bounded_edge() {
        assert_eq!(cover_decode_edge(1.), 48);
        assert_eq!(cover_decode_edge(2.), 96);
        assert_eq!(cover_decode_edge(64.), 320);
    }
}

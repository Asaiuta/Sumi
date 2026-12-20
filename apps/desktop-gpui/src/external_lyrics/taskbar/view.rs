//! Windows taskbar lyric presentation. Lyric projection and glyph painting are
//! shared with the desktop lyric window and Dynamic Island.
mod metrics;
mod render;

#[cfg(test)]
pub(super) use metrics::shape_width;

use self::metrics::{
    GeometryKey, HOVER_COLLAPSE_MOTION, HOVER_EXPAND_MOTION, OldRowAction, Shape, TaskbarPalette,
    VerticalMetrics, compute_shape, cover_decode_edge, old_row_action, row_motion_complete,
    sample_row_pose,
};
use super::super::{
    Pose,
    content::{Item, Projection},
    text::Geometry,
};
use super::native;
use crate::{
    lyric_clock::LyricClock,
    lyric_timing::Wake,
    preferences::{self, Preferences, TaskbarLyricSettings},
    service_adapter::{Client, Lyrics, state::Playback},
};
use gpui_kit::*;
#[cfg(feature = "native-probe")]
use std::cell::Cell;
use std::{rc::Rc, sync::Arc, time::Instant};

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
        sample_row_pose(self.from, self.target, self.started, now)
    }

    fn complete(&self, now: Instant) -> bool {
        row_motion_complete(self.started, now)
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

    fn matches_item(&self, item: &Item) -> bool {
        !self.exiting
            && self.item.key == item.key
            && self.item.line.time == item.line.time
            && self.item.line.end_time == item.line.end_time
            && self.item.line.text == item.line.text
            && self.item.line.translated == item.line.translated
            && self.item.line.words == item.line.words
            && self.item.next == item.next
            && self.item.alignment == item.alignment
    }
}

struct RowUpdate<'a> {
    desired: &'a [Item],
    key: GeometryKey,
    palette: TaskbarPalette,
    vertical: VerticalMetrics,
    window: &'a Window,
    cx: &'a App,
    now: Instant,
    position: f64,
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
                    crate::image_decode::playback_thumbnail(&bytes, edge)
                        .map(crate::image_decode::render_image)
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

    fn update_rows(&mut self, update: RowUpdate<'_>) {
        let RowUpdate {
            desired,
            key,
            palette,
            vertical,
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
        let mut remaining = std::mem::take(&mut self.rows);
        let mut rows = Vec::with_capacity(desired.len() + 2);
        for (index, item) in desired.iter().enumerate() {
            let target = Pose {
                y: vertical.row_target_y(index, key.double_line),
                scale: 1.,
                opacity: 1.,
            };
            let matched = (!geometry_changed)
                .then(|| remaining.iter().position(|row| row.matches_item(item)))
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
                let text_style = palette.text_style(
                    &cx.global::<Preferences>().taskbar_lyric,
                    vertical.row_font_size(item.next),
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

    fn handle_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.hovered == hovered {
            return;
        }
        self.hovered = hovered;
        self.hover_motion_until = Some(
            Instant::now()
                + if hovered {
                    HOVER_EXPAND_MOTION
                } else {
                    HOVER_COLLAPSE_MOTION
                },
        );
        self.collapse_task = None;
        if hovered {
            self.shape_expanded = true;
        } else {
            self.collapse_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOVER_COLLAPSE_MOTION).await;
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

    fn schedule_wake(
        &mut self,
        wake: Wake,
        lyric_offset_ms: i32,
        playback_end: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(wake, Wake::Frame) {
            self.wake = None;
            window.request_animation_frame();
        } else if let Wake::At(target_position) = wake
            && target_position < playback_end
        {
            let clock = LyricClock::new(&self.playback, lyric_offset_ms);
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
    }

    fn apply_shape(
        &mut self,
        content_width: f32,
        settings: &TaskbarLyricSettings,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let viewport = window.viewport_size();
        let shape = compute_shape(
            f32::from(viewport.width),
            f32::from(viewport.height),
            window.scale_factor(),
            content_width,
            settings,
            self.shape_expanded,
            self.anchor_right,
        );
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
}

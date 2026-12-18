//! GPUI `Render` implementation and visual sub-layers for `TaskbarLyric`.
use super::{
    RowUpdate, TaskbarLyric,
    metrics::{GeometryKey, HorizontalMetrics, TaskbarPalette, VerticalMetrics, merge_next_change},
};
use crate::{
    actions::{self, Action},
    assets::Icon,
    controls::tint,
    external_lyrics::{
        Pose,
        content::{self, ProjectionOptions},
    },
    lyric_clock::LyricClock,
    lyric_timing::Wake,
    preferences::{self, Preferences, TaskbarLyricSettings},
    shortcuts,
};
use gpui_kit::base::InteractiveElementExt;
use gpui_kit::{
    base::{
        Button,
        motion::{self, Easing, Transition},
    },
    prelude::FluentBuilder,
    *,
};
use std::time::{Duration, Instant};

struct FrameTransitions {
    hover: f32,
    lyric_opacity: f32,
    song_info_opacity: f32,
    controls_width: f32,
    controls_opacity: f32,
}

struct FrameContext<'a> {
    settings: &'a TaskbarLyricSettings,
    palette: TaskbarPalette,
    vertical: VerticalMetrics,
    horizontal: HorizontalMetrics,
    now: Instant,
    position: f64,
    playback_end: f64,
}

impl TaskbarLyric {
    fn sample_transitions(
        &self,
        controls_width_target: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> FrameTransitions {
        let hovered = self.hovered;
        let hover = motion::transition(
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
        );
        let lyric_opacity = motion::transition(
            "taskbar-lyric-line-fade",
            if hovered { 0. } else { 1. },
            crate::controls::ease(180),
            window,
            cx,
        );
        let song_info_opacity = motion::transition(
            "taskbar-lyric-song-info",
            if hovered { 1. } else { 0. },
            crate::controls::ease(180).delay(if hovered {
                Duration::from_millis(80)
            } else {
                Duration::ZERO
            }),
            window,
            cx,
        );
        let controls_width = motion::transition(
            "taskbar-lyric-controls-width",
            if hovered { controls_width_target } else { 0. },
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
            if hovered { 1. } else { 0. },
            Transition::new(Duration::from_millis(250)).delay(if hovered {
                Duration::from_millis(100)
            } else {
                Duration::ZERO
            }),
            window,
            cx,
        );
        FrameTransitions {
            hover,
            lyric_opacity,
            song_info_opacity,
            controls_width,
            controls_opacity,
        }
    }

    fn evaluate_rows(&mut self, frame: &FrameContext<'_>) -> (Wake, f32) {
        let advancing = self.playback.playing && frame.position < frame.playback_end;
        let hover_animating = self
            .hover_motion_until
            .is_some_and(|until| frame.now < until);
        if !hover_animating {
            self.hover_motion_until = None;
        }
        let mut wake = if hover_animating || self.rows.iter().any(|row| !row.complete(frame.now)) {
            Wake::Frame
        } else {
            Wake::Idle
        };
        wake = merge_next_change(
            wake,
            advancing,
            frame.playback_end,
            self.projection.next_change(frame.position),
        );
        let mut desired_content_width = frame.horizontal.chrome_width;
        for row in self.rows.iter() {
            let pose = row.sample(frame.now);
            if pose.opacity <= 0.01 {
                continue;
            }
            let style = frame.palette.text_style(
                frame.settings,
                frame.vertical.row_font_size(row.item.next),
                row.item.timed_with(true, false),
            );
            let overflow =
                frame
                    .horizontal
                    .row_overflow(row.geometry.width, pose.scale, row.exiting);
            let line_end = row.item.line.end_time.unwrap_or(row.item.line.time);
            if advancing && !row.exiting {
                wake = wake.merge(row.geometry.wake(&row.item, &style, frame.position));
                if overflow > 0.5 && !row.item.placeholder {
                    wake = wake.merge(Wake::during(
                        content::scroll_range(row.activated, row.item.line.time, line_end),
                        frame.position,
                    ));
                }
            }
            if !row.exiting {
                desired_content_width =
                    desired_content_width.max(frame.horizontal.desired_width(row.geometry.width));
            }
        }
        (wake, desired_content_width)
    }

    fn render_background(
        &self,
        settings: &TaskbarLyricSettings,
        palette: TaskbarPalette,
        hover: f32,
    ) -> Option<Div> {
        if !settings.show_background {
            return None;
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .rounded(px(8.))
                .bg(rgb(palette.background))
                .opacity(hover * palette.background_alpha),
        )
    }

    fn render_cover(
        &self,
        settings: &TaskbarLyricSettings,
        vertical: VerticalMetrics,
    ) -> Option<Div> {
        if !settings.show_cover {
            return None;
        }
        let cover = self.cover.clone();
        let cover_edge = vertical.cover_edge;
        Some(
            div()
                .size(px(vertical.content_height))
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

    fn render_controls(
        &self,
        vertical: VerticalMetrics,
        transitions: &FrameTransitions,
        palette: TaskbarPalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let edge = vertical.button_edge;
        let ink = palette.ink;
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .w(px(transitions.controls_width))
            .overflow_hidden()
            .opacity(transitions.controls_opacity)
            .children([
                self.control_button(
                    "taskbar-previous",
                    Icon::SkipBack,
                    shortcuts::Action::Previous,
                    edge,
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
                    edge,
                    ink,
                    cx,
                )
                .into_any_element(),
                self.control_button(
                    "taskbar-next",
                    Icon::SkipForward,
                    shortcuts::Action::Next,
                    edge,
                    ink,
                    cx,
                )
                .into_any_element(),
            ])
    }

    fn render_song_info(
        &self,
        settings: &TaskbarLyricSettings,
        palette: TaskbarPalette,
        vertical: VerticalMetrics,
        opacity: f32,
    ) -> Div {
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
            .opacity(opacity)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .when(self.anchor_right, |element| element.text_right())
                    .text_size(px(vertical.primary_size))
                    .line_height(px(vertical.primary_size * 1.4))
                    .text_color(rgb(palette.ink))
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
                    .text_size(px(vertical.secondary_size))
                    .line_height(px(vertical.secondary_size * 1.4))
                    .text_color(tint(palette.ink, palette.secondary_alpha))
                    .child(artist.to_owned()),
            );
        }
        song_info
    }

    fn render_lyric_layer(&self, frame: &FrameContext<'_>, transitions: &FrameTransitions) -> Div {
        let text_width = frame.horizontal.text_width;
        let position = frame.position;
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .opacity(transitions.lyric_opacity)
            .children(self.rows.iter().filter_map(|row| {
                let pose = row.sample(frame.now);
                if pose.opacity <= 0.01 {
                    return None;
                }
                let style = frame.palette.text_style(
                    frame.settings,
                    frame.vertical.row_font_size(row.item.next),
                    row.item.timed_with(true, false),
                );
                let end = row.item.line.end_time.unwrap_or(row.item.line.time);
                let scroll_progress =
                    content::scroll_progress(position, row.activated, row.item.line.time, end);
                let origin_x = frame.horizontal.row_origin_x(
                    row.geometry.width,
                    pose.scale,
                    row.exiting,
                    self.anchor_right,
                    scroll_progress,
                );
                let geometry = row.geometry.clone();
                let item = row.item.clone();
                let row_pose = Pose {
                    y: 0.,
                    scale: pose.scale,
                    opacity: pose.opacity,
                };
                let row_height = row.geometry.height;
                #[cfg(feature = "native-probe")]
                let painted_rows = self.painted_rows.clone();
                Some(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            #[cfg(feature = "native-probe")]
                            painted_rows.set(painted_rows.get().saturating_add(1));
                            let origin = bounds.origin + point(px(origin_x), px(0.));
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                geometry.paint(origin, row_pose, &item, &style, position, window);
                            });
                        },
                    )
                    .absolute()
                    .left_0()
                    .top(px(pose.y + (row_height - row_height * pose.scale) / 2.))
                    .w(px(text_width))
                    .h(px((row_height * pose.scale).max(1.))),
                )
            }))
            .child(self.render_song_info(
                frame.settings,
                frame.palette,
                frame.vertical,
                transitions.song_info_opacity,
            ))
    }
}

impl Render for TaskbarLyric {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.released {
            return div().id("taskbar-lyric-root").size_full();
        }
        let settings = cx.global::<Preferences>().taskbar_lyric.clone();
        let now = Instant::now();
        let lyric_offset = cx.global::<Preferences>().lyric_offsets.get(&self.playback);
        let (position, playback_end) = {
            let clock = LyricClock::new(&self.playback, lyric_offset);
            (clock.at(now), clock.end())
        };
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
        let vertical = VerticalMetrics::compute(f32::from(viewport.height), &settings);
        let palette = TaskbarPalette::resolve(settings.color_mode, self.taskbar_light);
        let geometry_key = GeometryKey {
            font_revision: cx
                .global::<crate::preferences::fonts::ResolvedFonts>()
                .revision,
            size: vertical.primary_size,
            weight: settings.font_weight,
            double_line: settings.double_line,
        };
        self.update_rows(RowUpdate {
            desired: &projected,
            key: geometry_key,
            palette,
            vertical,
            window,
            cx,
            now,
            position,
        });

        let transitions = self.sample_transitions(vertical.controls_width_target, window, cx);
        let horizontal = vertical.horizontal(
            f32::from(viewport.width),
            settings.show_cover,
            transitions.controls_width,
        );
        let frame = FrameContext {
            settings: &settings,
            palette,
            vertical,
            horizontal,
            now,
            position,
            playback_end,
        };
        let (wake, desired_content_width) = self.evaluate_rows(&frame);
        self.schedule_wake(wake, lyric_offset, playback_end, window, cx);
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
                this.handle_hover(*hovered, cx);
            }))
            .on_double_click(cx.listener(|_, _, _, cx| {
                actions::dispatch(Action::ShowWindow, cx);
            }));
        if let Some(background) = self.render_background(&settings, palette, transitions.hover) {
            root = root.child(background);
        }
        root.child(
            div()
                .relative()
                .flex()
                .items_center()
                .w_full()
                .h(px(vertical.content_height))
                .when(self.anchor_right, |el| el.flex_row_reverse())
                .children(self.render_cover(&settings, vertical))
                .child(self.render_controls(vertical, &transitions, palette, cx))
                .child(self.render_lyric_layer(&frame, &transitions)),
        )
    }
}

//! Pure geometry, palette, wake, and window-shape calculations for the taskbar
//! lyric view. Kept free of GPUI `Window`/`Context` handles so every layout and
//! timing boundary is directly unit-testable.
use super::super::super::{Pose, text::LyricTextStyle};
use crate::{
    lyric_timing::Wake,
    preferences::{self, TaskbarLyricColorMode, TaskbarLyricSettings},
    theme::tokens,
};
use std::time::{Duration, Instant};

pub(super) const LINE_MOTION: Duration = Duration::from_millis(400);
pub(super) const HOVER_EXPAND_MOTION: Duration = Duration::from_millis(450);
pub(super) const HOVER_COLLAPSE_MOTION: Duration = Duration::from_millis(490);
const MIN_CONTENT_WIDTH: f32 = 120.;
const HORIZONTAL_PADDING: f32 = 12.;
const COVER_GAP: f32 = 8.;
const LYRIC_MARGIN: f32 = 8.;
const LINE_HEIGHT_RATIO: f32 = 1.4;
const SECONDARY_SIZE_RATIO: f32 = 0.82;
const DOUBLE_LINE_UNITS: f32 = 1.82;

pub(in super::super) fn shape_width(max_width: f32, content_width: f32, shrink: bool) -> f32 {
    if shrink {
        let maximum = max_width.max(1.);
        content_width
            .ceil()
            .clamp(MIN_CONTENT_WIDTH.min(maximum), maximum)
    } else {
        max_width
    }
}

pub(super) fn effective_light(mode: TaskbarLyricColorMode, taskbar_light: bool) -> bool {
    match mode {
        TaskbarLyricColorMode::Taskbar => taskbar_light,
        TaskbarLyricColorMode::TaskbarInverse => !taskbar_light,
        TaskbarLyricColorMode::Light => true,
        TaskbarLyricColorMode::Dark => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TaskbarPalette {
    pub light: bool,
    pub ink: u32,
    pub secondary_alpha: f32,
    pub background: u32,
    pub background_alpha: f32,
}

impl TaskbarPalette {
    pub(super) fn resolve(mode: TaskbarLyricColorMode, taskbar_light: bool) -> Self {
        let light = effective_light(mode, taskbar_light);
        Self {
            light,
            ink: if light { 0x1a1a1a } else { tokens::WHITE },
            secondary_alpha: if light { 0.62 } else { 0.5 },
            background: if light { 0x000000 } else { 0xffffff },
            background_alpha: if light { 0.08 } else { 0.12 },
        }
    }

    pub(super) fn text_style(
        self,
        settings: &TaskbarLyricSettings,
        font_size: f32,
        word_by_word: bool,
    ) -> LyricTextStyle {
        LyricTextStyle {
            font_size,
            word_by_word: settings.word_by_word && word_by_word,
            auto_timing: false,
            played: preferences::Color::new(self.ink, 1.),
            unplayed: preferences::Color::new(
                if self.light {
                    tokens::BLACK
                } else {
                    tokens::WHITE
                },
                self.secondary_alpha,
            ),
            stroke: preferences::Color::new(0, 0.),
            background_mask: false,
            mask: preferences::Color::new(0, 0.),
            vertical_padding: 0.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct VerticalMetrics {
    pub content_height: f32,
    pub primary_size: f32,
    pub secondary_size: f32,
    pub button_edge: f32,
    pub controls_width_target: f32,
    pub cover_edge: f32,
}

impl VerticalMetrics {
    pub(super) fn compute(viewport_height: f32, settings: &TaskbarLyricSettings) -> Self {
        let height = viewport_height.max(1.);
        let line_units = if settings.double_line {
            DOUBLE_LINE_UNITS
        } else {
            1.
        };
        let inset =
            ((height - settings.font_size * LINE_HEIGHT_RATIO * line_units) / 2.).clamp(1., 4.);
        let content_height = (height - inset * 2.).max(1.);
        let primary_size = settings
            .font_size
            .min(content_height / (LINE_HEIGHT_RATIO * line_units));
        let secondary_size = primary_size * SECONDARY_SIZE_RATIO;
        let cover_edge = (content_height - 8.).max(1.);
        let button_edge = (content_height - 8.).max(24.);
        let controls_width_target = button_edge * 3. + 16.;
        Self {
            content_height,
            primary_size,
            secondary_size,
            button_edge,
            controls_width_target,
            cover_edge,
        }
    }

    pub(super) fn horizontal(
        self,
        viewport_width: f32,
        show_cover: bool,
        controls_width: f32,
    ) -> HorizontalMetrics {
        let cover_width = if show_cover { self.content_height } else { 0. };
        let cover_gap = if show_cover { COVER_GAP } else { 0. };
        let chrome_width =
            HORIZONTAL_PADDING + cover_width + cover_gap + controls_width + LYRIC_MARGIN;
        let text_width = (viewport_width - chrome_width).max(1.);
        HorizontalMetrics {
            chrome_width,
            text_width,
        }
    }

    pub(super) fn row_target_y(self, index: usize, double_line: bool) -> f32 {
        let primary_height = self.primary_size * LINE_HEIGHT_RATIO;
        let secondary_height = self.secondary_size * LINE_HEIGHT_RATIO;
        let top_offset = if double_line {
            ((self.content_height - (primary_height + secondary_height)) / 2.).max(0.)
        } else {
            ((self.content_height - primary_height) / 2.).max(0.)
        };
        if index == 0 {
            top_offset
        } else {
            (top_offset + primary_height).max(0.)
        }
    }

    pub(super) fn row_font_size(self, next: bool) -> f32 {
        if next {
            self.secondary_size
        } else {
            self.primary_size
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HorizontalMetrics {
    pub chrome_width: f32,
    pub text_width: f32,
}

impl HorizontalMetrics {
    pub(super) fn desired_width(self, row_width: f32) -> f32 {
        self.chrome_width + row_width
    }

    pub(super) fn row_overflow(self, row_width: f32, scale: f32, exiting: bool) -> f32 {
        if exiting {
            0.
        } else {
            (row_width * scale - self.text_width).max(0.)
        }
    }

    pub(super) fn row_origin_x(
        self,
        row_width: f32,
        scale: f32,
        exiting: bool,
        anchor_right: bool,
        scroll_progress: f32,
    ) -> f32 {
        let width = row_width * scale;
        let overflow = self.row_overflow(row_width, scale, exiting);
        if overflow > 0.5 {
            -overflow * scroll_progress
        } else if anchor_right {
            (self.text_width - width).max(0.)
        } else {
            0.
        }
    }
}

pub(super) fn sample_row_pose(from: Pose, target: Pose, started: Instant, now: Instant) -> Pose {
    let t = (now.saturating_duration_since(started).as_secs_f32() / LINE_MOTION.as_secs_f32())
        .clamp(0., 1.);
    let t = t * t * (3. - 2. * t);
    from.mix(target, t)
}

pub(super) fn row_motion_complete(started: Instant, now: Instant) -> bool {
    now.saturating_duration_since(started) >= LINE_MOTION
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OldRowAction {
    BeginExit,
    KeepExiting,
    Remove,
}

pub(super) fn old_row_action(exiting: bool, complete: bool) -> OldRowAction {
    match (exiting, complete) {
        (false, _) => OldRowAction::BeginExit,
        (true, false) => OldRowAction::KeepExiting,
        (true, true) => OldRowAction::Remove,
    }
}

pub(super) fn merge_next_change(wake: Wake, advancing: bool, end: f64, next: Option<f64>) -> Wake {
    if advancing && let Some(next) = next.filter(|time| *time < end) {
        wake.merge(Wake::At(next))
    } else {
        wake
    }
}

pub(super) fn cover_decode_edge(scale_factor: f32) -> u32 {
    (48. * scale_factor).round().clamp(1., 320.) as u32
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct GeometryKey {
    pub font_revision: u64,
    pub size: f32,
    pub weight: f32,
    pub double_line: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    Unknown,
    Full,
    Content {
        max_width: i32,
        width: i32,
        height: i32,
        right: bool,
    },
}

pub(super) fn compute_shape(
    viewport_width: f32,
    viewport_height: f32,
    scale: f32,
    content_width: f32,
    settings: &TaskbarLyricSettings,
    shape_expanded: bool,
    anchor_right: bool,
) -> Shape {
    let shrink = settings.auto_max_width && settings.auto_adjust_occupied_space && !shape_expanded;
    if shrink {
        let wanted = shape_width(viewport_width, content_width, true);
        Shape::Content {
            max_width: (viewport_width * scale).round() as i32,
            width: (wanted * scale).round() as i32,
            height: (viewport_height * scale).round() as i32,
            right: anchor_right,
        }
    } else {
        Shape::Full
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::TaskbarLyricColorMode as Mode;

    #[test]
    fn forced_and_taskbar_color_modes_resolve_to_the_effective_theme() {
        assert!(effective_light(Mode::Light, false));
        assert!(!effective_light(Mode::Dark, true));
        assert!(effective_light(Mode::Taskbar, true));
        assert!(!effective_light(Mode::Taskbar, false));
        assert!(!effective_light(Mode::TaskbarInverse, true));
        assert!(effective_light(Mode::TaskbarInverse, false));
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

    #[test]
    fn vertical_and_horizontal_metrics_keep_chrome_and_text_width_consistent() {
        let settings = TaskbarLyricSettings {
            double_line: true,
            font_size: 14.,
            show_cover: true,
            ..Default::default()
        };

        let vertical = VerticalMetrics::compute(48., &settings);
        assert!(vertical.content_height > 0. && vertical.content_height <= 46.);
        assert!(vertical.primary_size <= settings.font_size);
        assert!((vertical.secondary_size - vertical.primary_size * 0.82).abs() < 1e-5);
        assert!(vertical.button_edge >= 24.);
        assert!((vertical.controls_width_target - (vertical.button_edge * 3. + 16.)).abs() < 1e-5);
        assert!(vertical.row_target_y(1, true) > vertical.row_target_y(0, true));

        let horizontal = vertical.horizontal(300., true, 40.);
        assert!((horizontal.chrome_width + horizontal.text_width - 300.).abs() < 1e-4);
        assert!((horizontal.desired_width(120.) - (horizontal.chrome_width + 120.)).abs() < 1e-4);

        let cramped = vertical.horizontal(10., true, 80.);
        assert_eq!(cramped.text_width, 1.);
    }

    #[test]
    fn row_placement_scrolls_overflow_and_aligns_short_rows_by_anchor() {
        let horizontal = HorizontalMetrics {
            chrome_width: 60.,
            text_width: 200.,
        };
        assert_eq!(horizontal.row_origin_x(120., 1., false, false, 0.5), 0.);
        assert_eq!(horizontal.row_origin_x(120., 1., false, true, 0.5), 80.);
        assert_eq!(horizontal.row_origin_x(300., 1., false, false, 0.5), -50.);
        assert_eq!(horizontal.row_origin_x(300., 1., false, true, 0.5), -50.);
        // Exiting rows do not scroll even when wider than the viewport.
        assert_eq!(horizontal.row_overflow(300., 1., true), 0.);
        assert_eq!(horizontal.row_origin_x(300., 1., true, true, 0.5), 0.);
    }

    #[test]
    fn compute_shape_shrinks_only_when_auto_adjust_is_active_and_not_expanded() {
        let mut settings = TaskbarLyricSettings {
            auto_max_width: true,
            auto_adjust_occupied_space: true,
            ..Default::default()
        };

        assert_eq!(
            compute_shape(400., 48., 1.5, 180., &settings, false, true),
            Shape::Content {
                max_width: 600,
                width: 270,
                height: 72,
                right: true,
            }
        );
        assert_eq!(
            compute_shape(400., 48., 1.5, 180., &settings, true, true),
            Shape::Full
        );

        settings.auto_adjust_occupied_space = false;
        assert_eq!(
            compute_shape(400., 48., 1.5, 180., &settings, false, false),
            Shape::Full
        );
    }
}

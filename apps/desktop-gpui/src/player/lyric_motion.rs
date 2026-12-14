//! Per-line motion from the installed reference's lyric-dom 0.2.1 contract.
//! GPUI's analytic oscillator preserves velocity when an in-flight move reverses.
use gpui_kit::{SpringConfig, SpringState};

const INACTIVE_SCALE: f32 = 0.97;
const SCALE: SpringConfig = SpringConfig::new(100., 25., 2.);

/// All rows share these coefficients for one frame. A delayed retarget can
/// split that frame; only the row crossing its delay needs two extra steps.
pub(super) struct MotionFrame {
    dt: f32,
    position_config: SpringConfig,
    position: [[f32; 2]; 2],
    scale: [[f32; 2]; 2],
    position_velocity_limit: f32,
    scale_velocity_limit: f32,
    alpha_slow: f32,
    alpha_fast: f32,
    inactive_opacity: f32,
}

impl MotionFrame {
    pub fn new(dt: f32, style: crate::preferences::LyricStyle) -> Self {
        let position_config = SpringConfig::new(style.stiffness, style.damping, style.mass);
        Self {
            dt,
            position_config,
            position: position_config.propagator(dt),
            scale: SCALE.propagator(dt),
            position_velocity_limit: 0.01 * position_config.canonical().0,
            scale_velocity_limit: 0.0001 * SCALE.canonical().0,
            alpha_slow: 1. - (-7. * dt).exp(),
            alpha_fast: 1. - (-16. * dt).exp(),
            inactive_opacity: style.inactive_opacity,
        }
    }
}

fn step(state: SpringState, target: f32, matrix: [[f32; 2]; 2]) -> SpringState {
    let displacement = state.position - target;
    SpringState {
        position: target + matrix[0][0] * displacement + matrix[0][1] * state.velocity,
        velocity: matrix[1][0] * displacement + matrix[1][1] * state.velocity,
    }
}

/// Keep animated glyph-cache keys finite. The analytic trajectory is unchanged;
/// only its paint sample is quantized (maximum relative error 1/4096).
pub(super) fn paint_scale(scale: f32) -> f32 {
    if scale == 1. || scale == INACTIVE_SCALE {
        scale
    } else {
        (scale * 2048.).round() / 2048.
    }
}

/// Match lyric-dom's row-distance blur: 1.5 px for the nearest inactive row,
/// increasing to 6 px at three or more rows. The native pass packs half-pixel
/// increments into the monochrome glyph primitive.
pub(super) fn blur_radius_half_pixels(row_distance: usize) -> u8 {
    ((row_distance.min(3) + 1) * 3) as u8
}

#[derive(Clone, Copy, Default)]
pub(super) struct Row {
    pub top: f32,
    pub height: f32,
    pub width: f32,
    /// Main/auxiliary host bounds used to anchor the active lyric. Nested
    /// background vocals extend `height` but not the reference host anchor.
    pub anchor_top: f32,
    pub anchor_height: f32,
    pub group: usize,
}

pub(super) struct LineMotion {
    position: SpringState,
    scale: SpringState,
    target: f32,
    target_scale: f32,
    pending: Option<(f32, f32, f32)>,
    pub alpha: f32,
}

impl LineMotion {
    pub fn new(y: f32, active: bool, inactive_opacity: f32) -> Self {
        let scale = if active { 1. } else { INACTIVE_SCALE };
        Self {
            position: SpringState {
                position: y,
                velocity: 0.,
            },
            scale: SpringState {
                position: scale,
                velocity: 0.,
            },
            target: y,
            target_scale: scale,
            pending: None,
            alpha: if active { 1. } else { inactive_opacity },
        }
    }

    pub fn snap_to(&mut self, y: f32, active: bool, inactive_opacity: f32) {
        *self = Self::new(y, active, inactive_opacity);
    }

    /// Bound every future position until this motion is retargeted.
    pub fn y_bounds(&self, style: crate::preferences::LyricStyle) -> (f32, f32) {
        let velocity_scale = (style.mass / style.stiffness).sqrt();
        let radius = ((self.position.position - self.target).powi(2)
            + (velocity_scale * self.position.velocity).powi(2))
        .sqrt();
        let current = (self.target - radius, self.target + radius);
        let Some((next, _, _)) = self.pending else {
            return current;
        };
        let next_radius = (self.target - next).abs() + 2. * radius;
        (
            current.0.min(next - next_radius),
            current.1.max(next + next_radius),
        )
    }

    pub fn retarget(&mut self, y: f32, active: bool, delay: f32) {
        let scale = if active { 1. } else { INACTIVE_SCALE };
        if delay > 0. {
            self.pending = Some((y, scale, delay));
        } else {
            self.target = y;
            self.target_scale = scale;
            self.pending = None;
        }
    }

    pub fn advance(&mut self, frame: &MotionFrame, active: bool, word_timed: bool) -> bool {
        if let Some((y, scale, delay)) = self.pending {
            if frame.dt >= delay {
                self.position = frame
                    .position_config
                    .step(self.position, self.target, delay);
                self.scale = SCALE.step(self.scale, self.target_scale, delay);
                self.target = y;
                self.target_scale = scale;
                self.pending = None;
                let remaining = frame.dt - delay;
                self.position = frame
                    .position_config
                    .step(self.position, self.target, remaining);
                self.scale = SCALE.step(self.scale, self.target_scale, remaining);
            } else {
                self.position = step(self.position, self.target, frame.position);
                self.scale = step(self.scale, self.target_scale, frame.scale);
                self.pending = Some((y, scale, delay - frame.dt));
            }
        } else {
            self.position = step(self.position, self.target, frame.position);
            self.scale = step(self.scale, self.target_scale, frame.scale);
        }
        let target_alpha = if active { 1. } else { frame.inactive_opacity };
        let alpha_step = if word_timed && self.alpha < target_alpha {
            frame.alpha_fast
        } else {
            frame.alpha_slow
        };
        self.alpha += (target_alpha - self.alpha) * alpha_step;
        let moving = self.pending.is_some()
            || (self.position.position - self.target).abs() > 0.01
            || self.position.velocity.abs() > frame.position_velocity_limit
            || (self.scale.position - self.target_scale).abs() > 0.0001
            || self.scale.velocity.abs() > frame.scale_velocity_limit
            || (self.alpha - target_alpha).abs() > 0.001;
        if !moving {
            self.position = SpringState {
                position: self.target,
                velocity: 0.,
            };
            self.scale = SpringState {
                position: self.target_scale,
                velocity: 0.,
            };
            self.alpha = target_alpha;
        }
        moving
    }

    pub fn y(&self) -> f32 {
        self.position.position
    }
    pub fn scale(&self) -> f32 {
        self.scale.position
    }
}

/// Center the selected active hosts. Layout owns anchor membership; motion
/// only translates geometry and excludes nested background vocal height.
pub(super) fn row_positions(
    rows: &[Row],
    anchors: impl IntoIterator<Item = usize>,
    anchor_y: f32,
    scroll: f32,
) -> Vec<f32> {
    let bounds = anchors
        .into_iter()
        .filter_map(|i| rows.get(i))
        .map(|row| {
            if row.anchor_height > 0. {
                (row.anchor_top, row.anchor_top + row.anchor_height)
            } else {
                (row.top, row.top + row.height)
            }
        })
        .reduce(|(top, bottom), (next_top, next_bottom)| {
            (top.min(next_top), bottom.max(next_bottom))
        })
        .unwrap_or((0., 40.));
    let origin = anchor_y - (bounds.0 + bounds.1) / 2. - scroll;
    rows.iter().map(|row| origin + row.top).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_clears_delayed_target_and_velocity() {
        let style = crate::preferences::LyricStyle::default();
        let mut motion = LineMotion::new(0., false, style.inactive_opacity);
        motion.retarget(200., true, 0.);
        motion.advance(&MotionFrame::new(0.1, style), true, false);
        motion.retarget(400., true, 2.);
        motion.snap_to(-300., false, style.inactive_opacity);

        assert!(!motion.advance(&MotionFrame::new(1., style), false, false));
        assert_eq!(motion.y(), -300.);
        assert_eq!(motion.scale(), INACTIVE_SCALE);
        assert_eq!(motion.alpha, style.inactive_opacity);
    }

    #[test]
    fn y_bounds_cover_under_damped_and_delayed_targets() {
        let style = crate::preferences::LyricStyle {
            mass: 5.,
            damping: 1.,
            stiffness: 300.,
            ..Default::default()
        };
        let mut motion = LineMotion::new(0., false, style.inactive_opacity);
        motion.retarget(500., true, 0.);
        motion.advance(&MotionFrame::new(0.2, style), true, false);
        motion.retarget(-300., false, 0.15);
        let (minimum, maximum) = motion.y_bounds(style);

        for _ in 0..120 {
            motion.advance(&MotionFrame::new(1. / 60., style), false, false);
            assert!(motion.y() >= minimum && motion.y() <= maximum);
        }
    }

    #[test]
    fn paint_scale_bounds_cache_identities_and_preserves_endpoints() {
        let mut identities = std::collections::HashSet::new();
        for i in 0..100_000 {
            let scale = 0.97 + 0.03 * i as f32 / 99_999.;
            let painted = paint_scale(scale);
            assert!((painted - scale).abs() <= 1. / 4096. + f32::EPSILON);
            identities.insert(painted.to_bits());
        }
        assert!(identities.len() <= 64);
        assert_eq!(paint_scale(0.97), 0.97);
        assert_eq!(paint_scale(1.), 1.);
    }

    #[test]
    fn line_blur_matches_reference_row_steps_and_cap() {
        assert_eq!(
            (0..6).map(blur_radius_half_pixels).collect::<Vec<_>>(),
            [3, 6, 9, 12, 12, 12]
        );
    }

    #[test]
    fn active_host_anchor_excludes_nested_background_height() {
        let rows = [
            Row {
                top: 0.,
                height: 190.,
                anchor_top: 0.,
                anchor_height: 100.,
                group: 0,
                ..Default::default()
            },
            Row {
                top: 190.,
                height: 90.,
                anchor_top: 190.,
                anchor_height: 70.,
                group: 1,
                ..Default::default()
            },
        ];
        let positions = row_positions(&rows, Some(0), 210., 0.);
        assert_eq!(positions, [160., 350.]);
        assert!((positions[0] + rows[0].anchor_height / 2. - 210.).abs() < 0.001);
    }

    #[test]
    fn active_row_center_matches_reference_at_multiple_sizes() {
        let rows = [(0., 73.), (73., 73.), (146., 118.)].map(|(top, height)| Row {
            top,
            height,
            width: 0.,
            group: (top / 73.) as usize,
            ..Default::default()
        });
        for height in [504., 664., 944.] {
            let positions = row_positions(&rows, Some(2), height * 0.35, 0.);
            assert!((positions[2] + 59. - height * 0.35).abs() < 0.001);
            assert!((positions[1] - positions[0] - 73.).abs() < 0.001);
        }
    }
    #[test]
    fn overlapping_speaker_rows_keep_timeline_order_inside_centered_group() {
        let rows = [
            Row {
                top: 0.,
                height: 80.,
                width: 100.,
                group: 0,
                ..Default::default()
            },
            Row {
                top: 80.,
                height: 110.,
                width: 100.,
                group: 0,
                ..Default::default()
            },
            Row {
                top: 190.,
                height: 60.,
                width: 100.,
                group: 1,
                ..Default::default()
            },
        ];
        let positions = row_positions(&rows, [0, 1], 300., 0.);
        assert!((positions[1] - positions[0] - 80.).abs() < 0.001);
        assert!((positions[0] + 95. - 300.).abs() < 0.001);
        assert!((positions[2] - positions[0] - 190.).abs() < 0.001);
    }

    #[test]
    fn cascade_delay_and_retarget_preserve_continuity_and_settle() {
        let mut row = LineMotion::new(300., false, 0.2);
        row.retarget(200., true, 0.05);
        row.advance(&MotionFrame::new(0.025, Default::default()), true, false);
        assert_eq!(row.y(), 300.);
        row.advance(&MotionFrame::new(0.025, Default::default()), true, false);
        assert_eq!(row.y(), 300.);
        row.advance(&MotionFrame::new(0.1, Default::default()), true, false);
        assert!(row.y() < 300. && row.y() > 200.);
        let before = row.y();
        row.retarget(350., false, 0.);
        assert_eq!(row.y(), before);
        for _ in 0..300 {
            row.advance(
                &MotionFrame::new(1. / 60., Default::default()),
                false,
                false,
            );
        }
        assert!((row.y() - 350.).abs() < 0.01);
        assert!((row.scale() - 0.97).abs() < 0.0001);
        assert_eq!(row.alpha, 0.2);
    }

    // Independent pre-batching algorithm: guard delayed target changes, velocity
    // continuity and the exact frame on which animation stops.
    fn reference_advance(
        row: &mut LineMotion,
        dt: f32,
        active: bool,
        word_timed: bool,
        style: crate::preferences::LyricStyle,
    ) -> bool {
        let position = SpringConfig::new(style.stiffness, style.damping, style.mass);
        let mut remaining = dt;
        if let Some((y, scale, delay)) = row.pending {
            let before = dt.min(delay);
            row.position = position.step(row.position, row.target, before);
            row.scale = SCALE.step(row.scale, row.target_scale, before);
            remaining -= before;
            if dt >= delay {
                row.target = y;
                row.target_scale = scale;
                row.pending = None;
            } else {
                row.pending = Some((y, scale, delay - dt));
            }
        }
        row.position = position.step(row.position, row.target, remaining);
        row.scale = SCALE.step(row.scale, row.target_scale, remaining);
        let target_alpha = if active { 1. } else { style.inactive_opacity };
        let speed = if word_timed && row.alpha < target_alpha {
            16.
        } else {
            7.
        };
        row.alpha += (target_alpha - row.alpha) * (1. - (-speed * dt).exp());
        let moving = row.pending.is_some()
            || !position.is_settled(row.position, row.target, 0.01)
            || !SCALE.is_settled(row.scale, row.target_scale, 0.0001)
            || (row.alpha - target_alpha).abs() > 0.001;
        if !moving {
            row.position = SpringState {
                position: row.target,
                velocity: 0.,
            };
            row.scale = SpringState {
                position: row.target_scale,
                velocity: 0.,
            };
            row.alpha = target_alpha;
        }
        moving
    }
    #[test]
    fn batch_matches_original_across_delays_interruptions_and_spring_parameters() {
        let mut cases = 0;
        let mut max_position_error = 0_f32;
        for preset in 0..10 {
            let mut style = crate::preferences::LyricStyle::default();
            style.set_spring_preset(preset.min(5));
            match preset {
                6 => {
                    style.mass = 1.;
                    style.stiffness = 100.;
                    style.damping = 20.;
                }
                7 => {
                    style.mass = 0.1;
                    style.stiffness = 300.;
                    style.damping = 50.;
                }
                8 => {
                    style.mass = 5.;
                    style.stiffness = 10.;
                    style.damping = 1.;
                }
                9 => {
                    style.inactive_opacity = 0.95;
                }
                _ => {}
            }
            for index in 0..100 {
                let y = (index as f32 - 50.) * 83.25;
                let mut old = LineMotion::new(y, false, 0.2);
                let mut new = LineMotion::new(y, false, 0.2);
                let mut active = false;
                let word_timed = index % 2 == 0;
                for tick in 0..1200 {
                    if [0, 17, 83, 230, 590].contains(&tick) {
                        active = !active;
                        let target = y + if active { 170. } else { -63. };
                        let delay = if index % 5 == 0 {
                            0.
                        } else {
                            index as f32 * 0.005
                        };
                        old.retarget(target, active, delay);
                        new.retarget(target, active, delay);
                    }
                    let dt = [1. / 60., 1. / 165., 1. / 144., 0.016, 0.008, 0.2, 0.][tick % 7];
                    let before = reference_advance(&mut old, dt, active, word_timed, style);
                    let frame = MotionFrame::new(dt, style);
                    let after = new.advance(&frame, active, word_timed);
                    max_position_error = max_position_error.max((old.y() - new.y()).abs());
                    assert!(
                        (old.y() - new.y()).abs() <= 0.001,
                        "preset={preset} row={index} tick={tick}: {} != {}",
                        old.y(),
                        new.y()
                    );
                    assert!((old.scale() - new.scale()).abs() <= 0.00001);
                    assert!((old.alpha - new.alpha).abs() <= 0.000001);
                    assert_eq!(
                        before, after,
                        "wake mismatch preset={preset} row={index} tick={tick}"
                    );
                    cases += 1;
                }
            }
        }
        println!("trajectory_samples={cases}; max_position_error={max_position_error}");
    }
}

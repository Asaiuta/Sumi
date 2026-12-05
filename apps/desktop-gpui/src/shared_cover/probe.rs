use super::{Motion, MotionPhase};
use gpui_kit::{Bounds, Pixels};
use serde_json::{Value, json};
use std::time::Instant;

impl Motion {
    fn sample_without_start(&self) -> Option<super::MotionSample> {
        let now = Instant::now();
        let timing = self
            .timing
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if timing.animation_started.is_none()
            && now.saturating_duration_since(timing.target_wait_started)
                >= super::TARGET_WAIT_TIMEOUT
        {
            return None;
        }
        let Some(target) = self.target.snapshot() else {
            return timing
                .animation_started
                .is_none()
                .then_some(super::MotionSample {
                    bounds: self.source.bounds,
                    radius: self.source.radius,
                    progress: 0.,
                    phase: MotionPhase::WaitingForTarget,
                    elapsed: None,
                });
        };
        let Some(started) = timing.animation_started else {
            return Some(super::MotionSample {
                bounds: self.source.bounds,
                radius: self.source.radius,
                progress: 0.,
                phase: MotionPhase::Ready,
                elapsed: None,
            });
        };
        drop(timing);

        Some(super::sample_motion(
            &self.source,
            &target,
            self.duration,
            self.easing.clone(),
            now,
            started,
        ))
    }
}

pub(crate) fn state(motion: &Motion, key: Option<&str>) -> Value {
    let sample = motion.sample_without_start();
    let target = motion.target.snapshot();
    let now = Instant::now();
    let (target_wait_elapsed, timed_out) = {
        let timing = motion
            .timing
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let target_wait_elapsed = timing
            .animation_started
            .unwrap_or(now)
            .saturating_duration_since(timing.target_wait_started);
        let timed_out =
            timing.animation_started.is_none() && target_wait_elapsed >= super::TARGET_WAIT_TIMEOUT;
        (target_wait_elapsed, timed_out)
    };
    json!({
        "key": key,
        "source": cover_bounds(motion.source().bounds),
        "target": target.map(|snapshot| cover_bounds(snapshot.bounds)),
        "current": sample.map(|sample| cover_bounds(sample.bounds)),
        "phase": sample
            .map(|sample| phase_name(sample.phase))
            .or_else(|| timed_out.then_some("timed_out")),
        "moving": sample.is_some_and(|sample| sample.phase == MotionPhase::Moving),
        "waiting_for_target": sample.is_some_and(|sample| sample.phase == MotionPhase::WaitingForTarget),
        "elapsed_ms": sample.and_then(|sample| sample.elapsed).map(|elapsed| elapsed.as_secs_f64() * 1000.),
        "target_wait_elapsed_ms": target_wait_elapsed.as_secs_f64() * 1000.,
    })
}

fn phase_name(phase: MotionPhase) -> &'static str {
    match phase {
        MotionPhase::WaitingForTarget => "waiting_for_target",
        MotionPhase::Ready => "ready",
        MotionPhase::Moving => "moving",
        MotionPhase::Complete => "complete",
    }
}

fn cover_bounds(bounds: Bounds<Pixels>) -> [f32; 4] {
    [
        bounds.origin.x.into(),
        bounds.origin.y.into(),
        bounds.size.width.into(),
        bounds.size.height.into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{base::motion::Easing, point, px, size};
    use std::{sync::Arc, time::Duration};

    fn image() -> Arc<gpui_kit::RenderImage> {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
        Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(pixels)]))
    }

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    #[test]
    fn inspecting_a_ready_motion_does_not_start_its_animation_clock() {
        let source = super::super::Snapshot {
            bounds: bounds(20., 30., 80., 80.),
            radius: 12.,
            image: image(),
        };
        let target = super::super::Anchor::default();
        let motion = Motion::new(
            source,
            target.clone(),
            Duration::from_millis(260),
            Easing::Linear,
        );
        motion.timing.lock().unwrap().target_wait_started =
            Instant::now() - Duration::from_millis(400);
        target.record(bounds(220., 330., 40., 40.), 8., Some(image()));

        let inspected = state(&motion, None);

        assert_eq!(inspected["phase"], "ready");
        assert_eq!(inspected["elapsed_ms"], Value::Null);
        assert_eq!(inspected["waiting_for_target"], false);
        assert!(inspected["target_wait_elapsed_ms"].as_f64().unwrap() >= 400.);
        assert!(motion.timing.lock().unwrap().animation_started.is_none());

        let animated = motion.sample().unwrap();
        assert_eq!(animated.phase, MotionPhase::Moving);
        assert!(
            animated
                .elapsed
                .is_some_and(|elapsed| elapsed < Duration::from_millis(260))
        );
    }
}

//! Native measurement adapter. Excluded from ordinary builds.
use super::*;
use gpui_kit::base::motion::MotionStatus;

pub(crate) fn surfaces(view: &PlayerView) -> (bool, bool) {
    (view.full && view.full_visible, view.queue)
}

pub(crate) fn shared_cover_active(view: &PlayerView) -> bool {
    view.shared_cover_motion.is_some()
}

pub(crate) fn shared_cover(view: &PlayerView) -> Option<serde_json::Value> {
    view.shared_cover_motion
        .as_ref()
        .map(|motion| crate::shared_cover::probe::state(motion, None))
}

pub(crate) fn full_player_motion() -> Option<serde_json::Value> {
    crate::render_probe::full_player_motion().map(|sample| {
        serde_json::json!({
            "phase": format!("{:?}", sample.phase),
            "progress": sample.progress,
            "presentation": if sample.shared { "shared_cover" } else { "slide" },
            "status": format!("{:?}", sample.status),
            "moving": matches!(sample.status, MotionStatus::Delayed | MotionStatus::Running),
            "elapsed_ms": sample.elapsed.as_secs_f64() * 1000.,
        })
    })
}

pub(crate) fn layout_motion(view: &PlayerView) -> Option<serde_json::Value> {
    let motion = view.layout_motion.as_ref()?;
    let presentation = view.layout_presentation?;
    Some(serde_json::json!({
        "progress": motion.progress(),
        "lyrics": [f32::from(presentation.lyrics.x), f32::from(presentation.lyrics.y)],
        "cover": presentation.cover.map(|cover| serde_json::json!({
            "bounds": [
                f32::from(cover.bounds.origin.x), f32::from(cover.bounds.origin.y),
                f32::from(cover.bounds.size.width), f32::from(cover.bounds.size.height),
            ],
            "radius": cover.radius,
            "opacity": cover.opacity,
            "mask": cover.mask,
        })),
    }))
}

/// Exercise absence without changing transport's stopped-track semantics.
pub(crate) fn bar_presence(view: &mut PlayerView, present: bool, cx: &mut Context<PlayerView>) {
    view.snapshot = view.client.state.snapshot();
    if !present {
        Arc::make_mut(&mut Arc::make_mut(&mut view.snapshot).playback).file_path = None;
    }
    cx.notify();
}

pub(crate) fn volume(view: &PlayerView, cx: &App) -> (bool, bool, bool, Option<f64>) {
    volume::probe::state(view.volume.read(cx), cx)
}

pub(crate) fn speed(
    view: &mut PlayerView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<PlayerView>,
) {
    if open {
        view.toolbox.open(toolbox::Tool::Speed, window, cx);
    } else {
        view.toolbox.dismiss(window, cx);
    }
}

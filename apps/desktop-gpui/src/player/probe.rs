//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn surfaces(view: &PlayerView) -> (bool, bool) {
    (view.full && view.full_visible, view.queue)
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

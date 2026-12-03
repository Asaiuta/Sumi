//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn surfaces(view: &PlayerView) -> (bool, bool) {
    (view.full && view.full_visible, view.queue)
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

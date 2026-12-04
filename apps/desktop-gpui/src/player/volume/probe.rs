//! Native measurement adapter for volume popup and slider state.
use super::VolumeControl;
use gpui_kit::App;

pub(crate) fn state(control: &VolumeControl, cx: &App) -> (bool, bool, bool, Option<f64>) {
    let (dragging, position) =
        crate::value_slider::probe::volume_state(control.slider.read(cx), cx);
    (control.open, control.dragging, dragging, position)
}

//! Native measurement adapter for slider state.
use super::{SliderKind, ValueSlider};
use gpui_kit::App;

pub(crate) fn volume_state(slider: &ValueSlider, cx: &App) -> (bool, Option<f64>) {
    if !matches!(slider.kind, SliderKind::Volume) {
        return (false, None);
    }
    (
        slider.dragging,
        Some(f64::from(slider.state.read(cx).value().end())),
    )
}

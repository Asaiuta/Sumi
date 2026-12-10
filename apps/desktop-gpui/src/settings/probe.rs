//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn category(view: &SettingsView) -> Option<usize> {
    view.open.then(|| view.category.index())
}

pub(crate) fn cache(view: &SettingsView, cx: &App) -> serde_json::Value {
    cache::probe::state(view.usage.read(cx))
}

pub(crate) fn audio(view: &SettingsView, cx: &App) -> serde_json::Value {
    let audio = view.audio.read(cx);
    let devices = view.devices.read(cx);
    serde_json::json!({
        "busy": audio.busy(),
        "disabled": audio.disabled(),
        "error": audio.error().map(ToString::to_string),
        "revision": audio.value().map(|value| value.snapshot.revision),
        "fade_enabled": audio.value().map(|value| value.snapshot.desired.fade_enabled),
        "fade_duration_ms": audio.value().map(|value| value.snapshot.desired.fade_duration_ms),
        "transition_mode": audio.value().map(|value| value.snapshot.desired.transition_mode),
        "crossfade_duration_ms": audio.value().map(|value| value.snapshot.desired.crossfade_duration_ms),
        "devices_busy": devices.busy(),
        "devices_ready": devices.value().is_some(),
        "devices_error": devices.error().map(ToString::to_string),
    })
}

pub(crate) fn category_from_index(index: usize) -> Option<Category> {
    categories().nth(index).map(|(category, _)| category)
}

//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn category(view: &SettingsView) -> Option<usize> {
    view.open.then(|| view.category.index())
}

pub(crate) fn cache(view: &SettingsView, cx: &App) -> serde_json::Value {
    cache::probe::state(view.usage.read(cx))
}

pub(crate) fn category_from_index(index: usize) -> Option<Category> {
    categories().nth(index).map(|(category, _)| category)
}

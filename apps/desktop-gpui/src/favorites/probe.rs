//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

impl crate::native_probe::Content for FavoritesView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (view.loading, view.error.is_some(), !view.items.is_empty())
    }
}

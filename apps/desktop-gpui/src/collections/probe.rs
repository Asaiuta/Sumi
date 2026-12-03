//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

impl crate::native_probe::Content for CollectionsView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (
            view.status.loading(),
            view.status.error.is_some(),
            !view.indices.is_empty(),
        )
    }
}

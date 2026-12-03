//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

impl crate::native_probe::Content for DailyView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (
            view.loading,
            view.error.is_some(),
            view.data
                .as_ref()
                .is_some_and(|data| !data.tracks.is_empty()),
        )
    }
}

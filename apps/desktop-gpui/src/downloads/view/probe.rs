//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

impl crate::native_probe::Content for DownloadsView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (
            view.fetch.is_some(),
            view.error.is_some(),
            view.page.as_ref().is_some_and(|page| !page.jobs.is_empty()),
        )
    }
}

//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

impl crate::native_probe::Content for LibraryView {
    fn content(&self, cx: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        {
            if matches!(view.route, Route::Playlist(_)) {
                let snapshot = view.playlist_source.read(cx).snapshot();
                (
                    snapshot.loading,
                    snapshot.error.is_some(),
                    snapshot
                        .detail
                        .as_ref()
                        .is_some_and(|detail| !detail.ids.is_empty()),
                )
            } else {
                (
                    view.snapshot.catalog.status.loading(),
                    view.snapshot.catalog.status.error.is_some(),
                    !view.snapshot.catalog.library.tracks.is_empty(),
                )
            }
        }
    }
}

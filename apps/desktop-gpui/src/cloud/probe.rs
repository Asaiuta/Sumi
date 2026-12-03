//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn upload_open(view: &CloudView, cx: &App) -> bool {
    upload::probe::is_open(view.upload.read(cx))
}

pub(crate) fn upload(
    view: &mut CloudView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<CloudView>,
) {
    if open {
        view.open_upload(window, cx);
    } else {
        view.upload
            .update(cx, |upload, cx| upload.close(window, cx));
    }
}

pub(crate) fn row_menu(
    view: &mut CloudView,
    artwork_key: String,
    window: &mut Window,
    cx: &mut Context<CloudView>,
) {
    view.lane.invalidate();
    view.loading = false;
    view.error = None;
    view.more = false;
    view.user = Some(7);
    view.account_revision = view.account.read(cx).revision();
    view.tracks = vec![crate::native_probe::fixtures::track(artwork_key)];
    view.identities = view.tracks.iter().map(|t| t.id).collect();
    view.count = view.tracks.len();
    view.index = crate::native_probe::fixtures::index(&view.tracks);
    view.input
        .update(cx, |input, cx| input.set_value("", window, cx));
    view.scroll.reset();
    view.filter(cx);
    cx.notify();
}

impl crate::native_probe::Content for CloudView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (view.loading, view.error.is_some(), !view.tracks.is_empty())
    }
}

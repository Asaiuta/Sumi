//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn online(view: &LikedView) -> bool {
    view.online
}

pub(crate) fn select_online(
    view: &mut LikedView,
    window: &mut Window,
    cx: &mut Context<LikedView>,
) {
    view.select(true, window, cx);
}

pub(crate) fn row_menu(
    view: &mut LikedView,
    artwork_key: String,
    window: &mut Window,
    cx: &mut Context<LikedView>,
) {
    view.lane.invalidate();
    view.loading = false;
    view.error = None;
    view.online = true;
    view.user = Some(7);
    let track = crate::native_probe::fixtures::track(artwork_key);
    view.remote_index = crate::native_probe::fixtures::index(std::slice::from_ref(&track));
    view.remote = Arc::new(vec![Arc::new(track)]);
    view.input
        .update(cx, |input, cx| input.set_value("", window, cx));
    view.scroll.reset();
    view.filter(cx);
    cx.notify();
}

impl crate::native_probe::Content for LikedView {
    fn content(&self, _: &gpui_kit::App) -> (bool, bool, bool) {
        let view = self;
        (
            view.loading,
            view.error.is_some(),
            !if view.online {
                view.remote.is_empty()
            } else {
                view.local.is_empty()
            },
        )
    }
}

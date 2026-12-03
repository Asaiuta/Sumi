//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn surfaces(view: &AccountView) -> (bool, bool) {
    (view.open, view.popup_open)
}

pub(crate) fn open(
    view: &mut AccountView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<AccountView>,
) {
    if open && view.active_user_id().is_none() && !view.open {
        view.open(window, cx);
    } else if !open && view.open {
        view.close(window, cx);
    } else if view.active_user_id().is_some() && view.popup_open != open {
        view.toggle_popup(window, cx);
    }
}

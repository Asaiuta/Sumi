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
    let signed_in = view.primary_signed_in_platform().is_some();
    if open && !signed_in && !view.open {
        view.open(window, cx);
    } else if !open && view.open {
        view.close(window, cx);
    } else if signed_in && view.popup_open != open {
        view.toggle_popup(window, cx);
    }
}

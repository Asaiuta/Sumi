//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn window(cx: &mut App) -> Option<usize> {
    let overlay = cx.global::<Controller>().overlay?;
    overlay
        .update(cx, |_, window, _| {
            crate::platform::win32_window_handle(window)
                .ok()
                .map(|handle| handle.hwnd.get() as usize)
        })
        .ok()
        .flatten()
}

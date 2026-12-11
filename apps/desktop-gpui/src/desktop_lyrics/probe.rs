//! Native measurement adapter. Excluded from ordinary builds.
use gpui_kit::App;

pub(crate) fn window(cx: &mut App) -> Option<usize> {
    crate::external_lyrics::desktop_hwnd(cx)
}

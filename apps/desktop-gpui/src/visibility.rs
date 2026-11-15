//! Explicit main-window presentation state, independent of native visibility notifications.
use gpui_kit::*;
use std::{cell::Cell, rc::Rc};

struct Visibility {
    shown: bool,
}
impl Global for Visibility {}

pub fn init(cx: &mut App) {
    cx.set_global(Visibility { shown: true });
}

pub fn set(shown: bool, cx: &mut App) {
    if cx.global::<Visibility>().shown != shown {
        cx.update_global::<Visibility, _>(|state, _| state.shown = shown);
    }
}

pub fn is_shown(cx: &App) -> bool {
    cx.global::<Visibility>().shown
}

pub fn is_visible(window: &Window, cx: &App) -> bool {
    is_shown(cx) && window_visible(window)
}

/// Query the current native state instead of a potentially stale GPUI visibility cache.
/// Auxiliary windows use this without inheriting the main window's explicit gate.
pub(crate) fn window_visible(window: &Window) -> bool {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            // SAFETY: the native handle is borrowed from this live GPUI window.
            let hwnd = handle.hwnd.get() as _;
            return unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
        }
    }
    window.is_visible()
}

pub fn observe<T: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
    changed: impl Fn(&mut T, bool, &mut Context<T>) + 'static,
) -> Vec<Subscription> {
    let previous = Rc::new(Cell::new(is_visible(window, cx)));
    let changed = Rc::new(changed);
    let native_previous = previous.clone();
    let native_changed = changed.clone();
    vec![
        cx.observe_window_visibility(window, move |this, _, window, cx| {
            let visible = is_visible(window, cx);
            if native_previous.replace(visible) != visible {
                native_changed(this, visible, cx);
            }
        }),
        cx.observe_global_in::<Visibility>(window, move |this, window, cx| {
            let visible = is_visible(window, cx);
            if previous.replace(visible) != visible {
                changed(this, visible, cx);
            }
        }),
    ]
}

//! Native drag hitboxes must be painted outside cached view subtrees.
use gpui_kit::*;

pub fn drag_region() -> Div {
    let region = div().window_control_area(WindowControlArea::Drag);
    #[cfg(not(target_os = "windows"))]
    let region = region.on_mouse_down(MouseButton::Left, |event, window, _| {
        if event.click_count == 2 {
            #[cfg(target_os = "macos")]
            window.titlebar_double_click();
            #[cfg(not(target_os = "macos"))]
            window.zoom_window();
        } else {
            window.start_window_move();
        }
    });
    region
}

/// GPUI 0.3.11's Windows `zoom` only maximizes; restore explicitly on that platform.
pub fn toggle_maximize(window: &mut Window) {
    #[cfg(target_os = "windows")]
    if window.is_maximized() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_RESTORE, ShowWindowAsync};

        match crate::platform::win32_window_handle(window) {
            Ok(handle) => {
                // SAFETY: the borrowed GPUI window owns this live native handle.
                if unsafe { ShowWindowAsync(handle.hwnd.get() as _, SW_RESTORE) } == 0 {
                    log::error!("Cannot restore window: {}", std::io::Error::last_os_error());
                }
            }
            Err(error) => log::error!("Cannot restore window: {error:#}"),
        }
        return;
    }
    window.zoom_window();
}

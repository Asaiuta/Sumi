//! Platform behavior of the transparent overlay; all HWNDs are borrowed from GPUI.
use gpui_kit::*;

#[cfg(target_os = "windows")]
fn handle(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}

pub(super) fn configure(window: &Window, top: bool) {
    #[cfg(target_os = "windows")]
    if let Some(hwnd) = handle(window) {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        // SAFETY: GPUI owns the live HWND throughout this synchronous call.
        unsafe {
            // GPUI's PopUp uses style=0, which Windows expands to WS_CAPTION.
            // Remove that implicit nonclient border from the transparent overlay.
            let old = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let next = (old & !(WS_CAPTION as isize)) | WS_POPUP as isize;
            if old != next {
                SetWindowLongPtrW(hwnd, GWL_STYLE, next);
            }
            let border = 0xfffffffeu32;
            let corners = 1u32;
            windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                hwnd,
                34,
                &border as *const _ as _,
                4,
            );
            windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                hwnd,
                33,
                &corners as *const _ as _,
                4,
            );
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                (style | WS_EX_TOOLWINDOW as isize | WS_EX_LAYERED as isize)
                    & !(WS_EX_APPWINDOW as isize),
            );
            // WS_EX_TRANSPARENT alone changes paint ordering. Layered windows
            // also pass mouse hit testing to the window underneath when locked.
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            SetWindowPos(
                hwnd,
                if top { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (window, top);
}

/// Platform mutation must run with no active App/Window borrow: Windows delivers
/// WM_SIZE synchronously, and GPUI must be able to update its viewport in response.
#[cfg(target_os = "windows")]
fn queue_bounds(window: &Window, cx: &App, rect: windows_sys::Win32::Foundation::RECT, flags: u32) {
    let Some(hwnd) = handle(window) else {
        return;
    };
    let owner = window.window_handle();
    let mut app = cx.to_async();
    cx.foreground_executor()
        .spawn(async move {
            // Validate ownership, then release the app borrow before entering Win32.
            // The foreground executor cannot destroy the window between these steps.
            if owner.update(&mut app, |_, _, _| ()).is_ok() {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        flags,
                    );
                }
            }
        })
        .detach();
}

pub(super) fn resize(window: &mut Window, target: Size<Pixels>, cx: &App) {
    #[cfg(target_os = "windows")]
    if let Some(hwnd) = handle(window) {
        use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
        // GPUI caches the border offsets from window creation. After removing
        // the implicit caption, derive outer size from the current client rect.
        unsafe {
            let mut outer = RECT::default();
            let mut client = RECT::default();
            if GetWindowRect(hwnd, &mut outer) != 0 && GetClientRect(hwnd, &mut client) != 0 {
                let width = (f32::from(target.width) * window.scale_factor()).round() as i32
                    + outer.right
                    - outer.left
                    - client.right;
                let height = (f32::from(target.height) * window.scale_factor()).round() as i32
                    + outer.bottom
                    - outer.top
                    - client.bottom;
                queue_bounds(
                    window,
                    cx,
                    RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    },
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return;
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = cx;
    window.resize(target);
}

pub(super) fn restore_position(window: &Window, origin: Point<Pixels>, cx: &App) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
        let x = (f32::from(origin.x) * window.scale_factor()).round() as i32;
        let y = (f32::from(origin.y) * window.scale_factor()).round() as i32;
        // Creation used GPUI's caption offsets. Once that caption is removed,
        // explicitly restore the saved content origin to avoid drift on reopen.
        queue_bounds(
            window,
            cx,
            RECT {
                left: x,
                top: y,
                right: x,
                bottom: y,
            },
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (window, origin, cx);
}

#[derive(Clone, Copy)]
pub(super) enum DragKind {
    Move,
    Left,
    Right,
}

/// A client drag keeps its original physical rectangle. Never feed rounded
/// logical bounds back through DPI conversion on each pointer movement.
pub(super) struct Drag {
    #[cfg(target_os = "windows")]
    cursor: windows_sys::Win32::Foundation::POINT,
    #[cfg(target_os = "windows")]
    bounds: windows_sys::Win32::Foundation::RECT,
    #[cfg(target_os = "windows")]
    kind: DragKind,
}

pub(super) fn begin_drag(window: &Window, kind: DragKind) -> Option<Drag> {
    #[cfg(target_os = "windows")]
    if let Some(hwnd) = handle(window) {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let mut cursor = POINT::default();
        let mut bounds = RECT::default();
        // SAFETY: GPUI owns the live HWND; both output structures are initialized.
        unsafe {
            if GetCursorPos(&mut cursor) != 0 && GetWindowRect(hwnd, &mut bounds) != 0 {
                return Some(Drag {
                    cursor,
                    bounds,
                    kind,
                });
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    match kind {
        DragKind::Move => window.start_window_move(),
        DragKind::Left => window.start_window_resize(ResizeEdge::Left),
        DragKind::Right => window.start_window_resize(ResizeEdge::Right),
    }
    None
}

impl Drag {
    pub(super) fn update(&self, window: &Window, limit_bounds: bool, cx: &App) {
        #[cfg(target_os = "windows")]
        if handle(window).is_some() {
            use windows_sys::Win32::{
                Foundation::POINT,
                Graphics::Gdi::{
                    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
                },
                UI::WindowsAndMessaging::*,
            };
            let mut cursor = POINT::default();
            // SAFETY: all handles are borrowed and every Win32 output is initialized.
            unsafe {
                if GetCursorPos(&mut cursor) == 0 {
                    return;
                }
                let dx = cursor.x - self.cursor.x;
                let dy = cursor.y - self.cursor.y;
                let mut rect = self.bounds;
                let min = (400. * window.scale_factor()).round() as i32;
                let max = (10_000. * window.scale_factor()).round() as i32;
                match self.kind {
                    DragKind::Move => {
                        rect.left += dx;
                        rect.right += dx;
                        rect.top += dy;
                        rect.bottom += dy;
                        if limit_bounds {
                            let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
                            let mut info = MONITORINFO {
                                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                                ..Default::default()
                            };
                            if GetMonitorInfoW(monitor, &mut info) != 0 {
                                let width = rect.right - rect.left;
                                let height = rect.bottom - rect.top;
                                rect.left = rect
                                    .left
                                    .min(info.rcWork.right - width)
                                    .max(info.rcWork.left);
                                rect.top = rect
                                    .top
                                    .min(info.rcWork.bottom - height)
                                    .max(info.rcWork.top);
                                rect.right = rect.left + width;
                                rect.bottom = rect.top + height;
                            }
                        }
                    }
                    DragKind::Left => {
                        rect.left = (rect.left + dx).clamp(rect.right - max, rect.right - min)
                    }
                    DragKind::Right => {
                        rect.right = (rect.right + dx).clamp(rect.left + min, rect.left + max)
                    }
                }
                queue_bounds(window, cx, rect, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = (window, limit_bounds, cx);
    }
}

/// A locked window is click-through except for the unlock button. Polling the
/// native cursor lets that button recover input without relying on mouse events
/// which a transparent HWND cannot receive.
pub(super) fn cursor_inside(
    window: &Window,
    locked: bool,
    unlock_bounds: Option<Bounds<Pixels>>,
) -> bool {
    #[cfg(target_os = "windows")]
    if let Some(hwnd) = handle(window) {
        use windows_sys::Win32::{
            Foundation::{POINT, RECT},
            Graphics::Gdi::ScreenToClient,
            UI::WindowsAndMessaging::*,
        };
        // SAFETY: output structures are initialized, and the borrowed HWND is live.
        unsafe {
            let mut cursor = POINT::default();
            let mut rect = RECT::default();
            if GetCursorPos(&mut cursor) == 0
                || ScreenToClient(hwnd, &mut cursor) == 0
                || GetClientRect(hwnd, &mut rect) == 0
            {
                return false;
            }
            let scale = window.scale_factor();
            let position = point(px(cursor.x as f32 / scale), px(cursor.y as f32 / scale));
            let inside = unlock_bounds.is_some_and(|bounds| bounds.contains(&position));
            let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = if locked && !inside {
                old | WS_EX_TRANSPARENT as isize
            } else {
                old & !(WS_EX_TRANSPARENT as isize)
            };
            if old != next {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            }
            return cursor.x >= 0
                && cursor.x < rect.right
                && cursor.y >= 0
                && cursor.y < rect.bottom;
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (window, locked, unlock_bounds);
    false
}

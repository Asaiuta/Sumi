//! Platform behavior of the transparent overlay; all HWNDs are borrowed from GPUI.
use gpui_kit::*;
use std::{cell::Cell, rc::Rc};

#[cfg(target_os = "windows")]
struct ConfigurationGuard(Rc<Cell<bool>>);

#[cfg(target_os = "windows")]
impl Drop for ConfigurationGuard {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

#[cfg(target_os = "windows")]
pub(super) fn handle(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}

pub(super) fn configure(
    window: &mut Window,
    top: bool,
    initial: Option<(Size<Pixels>, Point<Pixels>)>,
    cx: &App,
) -> Rc<Cell<bool>> {
    let ready = Rc::new(Cell::new(false));
    #[cfg(target_os = "windows")]
    {
        // Dropping the queued operation also ends suppression if ownership was
        // lost before execution or a native step reports a failure.
        let completed = ConfigurationGuard(ready.clone());
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let scale = window.scale_factor();
        queue_native(window, cx, move |hwnd| {
            let _completed = completed;
            // SAFETY: ownership was validated on the foreground executor, and no
            // GPUI borrow survives into this transaction's synchronous callbacks.
            unsafe {
                // GPUI's PopUp uses style=0, which Windows expands to WS_CAPTION.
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
                // Layered windows also pass hit testing through when locked.
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                if SetWindowPos(
                    hwnd,
                    if top { HWND_TOPMOST } else { HWND_NOTOPMOST },
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                ) == 0
                {
                    log::warn!(
                        "Cannot configure desktop lyric window: {}",
                        std::io::Error::last_os_error()
                    );
                }
            }
            if let Some((target, origin)) = initial {
                // Measure residual borders only after applying the new styles.
                set_content_bounds(hwnd, target, Some(origin), scale);
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (top, cx);
        if let Some((target, _)) = initial {
            window.resize(target);
        }
        ready.set(true);
    }
    ready
}

/// Windows delivers movement/size callbacks synchronously. Validate ownership,
/// release the App borrow, then enter Win32 on the same foreground executor.
#[cfg(target_os = "windows")]
fn queue_native(
    window: &Window,
    cx: &App,
    operation: impl FnOnce(windows_sys::Win32::Foundation::HWND) + 'static,
) {
    let Some(hwnd) = handle(window) else {
        log::warn!("Cannot configure desktop lyric window: native HWND is unavailable");
        return;
    };
    let owner = window.window_handle();
    let mut app = cx.to_async();
    cx.foreground_executor()
        .spawn(async move {
            if owner.update(&mut app, |_, _, _| ()).is_err() {
                return;
            }
            // SAFETY: the foreground executor cannot destroy this owned window
            // between validation and the call. External native close may already
            // have invalidated it while the GPUI close callback is still queued.
            if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) } != 0 {
                operation(hwnd);
            } else {
                log::warn!("Cannot update desktop lyric window: native HWND was destroyed");
            }
        })
        .detach();
}

#[cfg(target_os = "windows")]
fn set_content_bounds(
    hwnd: windows_sys::Win32::Foundation::HWND,
    target: Size<Pixels>,
    origin: Option<Point<Pixels>>,
    scale: f32,
) {
    use windows_sys::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
    // SAFETY: called only inside a validated foreground native transaction.
    unsafe {
        let mut outer = RECT::default();
        let mut client = RECT::default();
        if GetWindowRect(hwnd, &mut outer) == 0 || GetClientRect(hwnd, &mut client) == 0 {
            log::warn!(
                "Cannot measure desktop lyric window: {}",
                std::io::Error::last_os_error()
            );
            return;
        }
        let width = (f32::from(target.width) * scale).round() as i32 + (outer.right - outer.left)
            - (client.right - client.left);
        let height = (f32::from(target.height) * scale).round() as i32 + (outer.bottom - outer.top)
            - (client.bottom - client.top);
        let (x, y, moving) = origin.map_or((0, 0, SWP_NOMOVE), |origin| {
            (
                (f32::from(origin.x) * scale).round() as i32,
                (f32::from(origin.y) * scale).round() as i32,
                0,
            )
        });
        if SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            width,
            height,
            moving | SWP_NOZORDER | SWP_NOACTIVATE,
        ) == 0
        {
            log::warn!(
                "Cannot size desktop lyric window: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}

/// Move/resize transactions share the same native callback borrow boundary.
#[cfg(target_os = "windows")]
fn queue_bounds(window: &Window, cx: &App, rect: windows_sys::Win32::Foundation::RECT, flags: u32) {
    queue_native(window, cx, move |hwnd| {
        // SAFETY: queue_native validates the owned HWND before entering Win32.
        if unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                flags,
            )
        } == 0
        {
            log::warn!(
                "Cannot move desktop lyric window: {}",
                std::io::Error::last_os_error()
            );
        }
    });
}

pub(super) fn resize(window: &mut Window, target: Size<Pixels>, cx: &App) {
    #[cfg(target_os = "windows")]
    {
        let scale = window.scale_factor();
        queue_native(window, cx, move |hwnd| {
            set_content_bounds(hwnd, target, None, scale);
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cx;
        window.resize(target);
    }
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

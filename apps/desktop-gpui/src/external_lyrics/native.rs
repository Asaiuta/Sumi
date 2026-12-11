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

pub(crate) fn configure(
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
        let scale = window.scale_factor();
        queue_native(window, cx, move |hwnd| {
            let _completed = completed;
            if let Err(error) =
                crate::platform::configure_borderless_popup(hwnd as isize, None, top)
            {
                log::warn!("Cannot configure desktop lyric window: {error:#}");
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
    let hwnd = match crate::platform::win32_window_handle(window) {
        Ok(handle) => handle.hwnd.get() as _,
        Err(error) => {
            log::warn!("Cannot configure desktop lyric window: {error:#}");
            return;
        }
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

pub(crate) fn resize(window: &mut Window, target: Size<Pixels>, cx: &App) {
    resize_at(window, target, None, cx);
}

pub(crate) fn resize_at(
    window: &mut Window,
    target: Size<Pixels>,
    origin: Option<Point<Pixels>>,
    cx: &App,
) {
    #[cfg(target_os = "windows")]
    {
        let scale = window.scale_factor();
        queue_native(window, cx, move |hwnd| {
            set_content_bounds(hwnd, target, origin, scale);
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (cx, origin);
        window.resize(target);
    }
}

pub(crate) fn work_area(window: &Window) -> Option<Bounds<Pixels>> {
    #[cfg(target_os = "windows")]
    if let Ok(handle) = crate::platform::win32_window_handle(window) {
        use windows_sys::Win32::{
            Foundation::RECT,
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
            },
        };
        // SAFETY: the GPUI-owned HWND is live; monitor and output structures are initialized.
        unsafe {
            let hwnd = handle.hwnd.get() as _;
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if monitor.is_null() {
                return None;
            }
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                rcMonitor: RECT::default(),
                rcWork: RECT::default(),
                dwFlags: 0,
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let scale = window.scale_factor();
            return Some(Bounds::new(
                point(
                    px(info.rcWork.left as f32 / scale),
                    px(info.rcWork.top as f32 / scale),
                ),
                size(
                    px((info.rcWork.right - info.rcWork.left) as f32 / scale),
                    px((info.rcWork.bottom - info.rcWork.top) as f32 / scale),
                ),
            ));
        }
    }
    let _ = window;
    None
}

#[derive(Clone, Copy)]
pub(crate) enum DragKind {
    Move,
    Left,
    Right,
}

/// A client drag keeps its original physical rectangle. Never feed rounded
/// logical bounds back through DPI conversion on each pointer movement.
pub(crate) struct Drag {
    #[cfg(target_os = "windows")]
    cursor: windows_sys::Win32::Foundation::POINT,
    #[cfg(target_os = "windows")]
    bounds: windows_sys::Win32::Foundation::RECT,
    #[cfg(target_os = "windows")]
    kind: DragKind,
}

pub(crate) fn begin_drag(window: &Window, kind: DragKind) -> Option<Drag> {
    #[cfg(target_os = "windows")]
    if let Ok(handle) = crate::platform::win32_window_handle(window) {
        let hwnd = handle.hwnd.get() as _;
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
    pub(crate) fn update(&self, window: &Window, limit_bounds: bool, cx: &App) {
        #[cfg(target_os = "windows")]
        if crate::platform::win32_window_handle(window).is_ok() {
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
                let min = (crate::preferences::DesktopLyricPlacement::MIN_WIDTH
                    * window.scale_factor())
                .round() as i32;
                let max = (crate::preferences::DesktopLyricPlacement::MAX_WIDTH
                    * window.scale_factor())
                .round() as i32;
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

    pub(crate) fn update_dynamic_island(&self, window: &Window, cx: &App) -> Option<Point<Pixels>> {
        #[cfg(target_os = "windows")]
        if crate::platform::win32_window_handle(window).is_ok() {
            use windows_sys::Win32::{
                Foundation::POINT,
                Graphics::Gdi::{
                    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
                },
                UI::WindowsAndMessaging::*,
            };
            let mut cursor = POINT::default();
            // SAFETY: the GPUI window and drag snapshot own the live HWND and
            // physical rectangle; all Win32 output structures are initialized.
            unsafe {
                if GetCursorPos(&mut cursor) == 0 {
                    return None;
                }
                let dx = cursor.x - self.cursor.x;
                let dy = cursor.y - self.cursor.y;
                let mut rect = self.bounds;
                rect.left += dx;
                rect.right += dx;
                rect.top += dy;
                rect.bottom += dy;
                let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
                    let width = rect.right - rect.left;
                    let height = rect.bottom - rect.top;
                    rect.left = rect
                        .left
                        .min((info.rcWork.right - width).max(info.rcWork.left))
                        .max(info.rcWork.left);
                    rect.right = rect.left + width;
                    rect.top = rect
                        .top
                        .min((info.rcWork.bottom - height).max(info.rcWork.top))
                        .max(info.rcWork.top);
                    rect.bottom = rect.top + height;
                }
                queue_bounds(window, cx, rect, SWP_NOZORDER | SWP_NOACTIVATE);
                let scale = window.scale_factor();
                return Some(point(
                    px(rect.left as f32 / scale),
                    px(rect.top as f32 / scale),
                ));
            }
        }
        let _ = cx;
        Some(window.bounds().origin)
    }
}

/// A locked window is click-through except for the unlock button. Polling the
/// native cursor lets that button recover input without relying on mouse events
/// which a transparent HWND cannot receive.
pub(crate) fn cursor_inside(
    window: &Window,
    locked: bool,
    unlock_bounds: Option<Bounds<Pixels>>,
) -> bool {
    cursor_state(window, |position| {
        locked && !unlock_bounds.is_some_and(|bounds| bounds.contains(&position))
    })
}

pub(crate) fn cursor_inside_passthrough(window: &Window, passthrough: bool) -> bool {
    cursor_state(window, |_| passthrough)
}

fn cursor_state(window: &Window, click_through: impl FnOnce(Point<Pixels>) -> bool) -> bool {
    #[cfg(target_os = "windows")]
    if let Ok(handle) = crate::platform::win32_window_handle(window) {
        let hwnd = handle.hwnd.get() as _;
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
            let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = if click_through(position) {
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
    let _ = (window, click_through);
    false
}

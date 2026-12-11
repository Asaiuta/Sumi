//! Borrowed HWND operations for the opt-in taskbar lyric feasibility window.
//! Call on its foreground thread after releasing all GPUI App/Window borrows.
use super::layout::{Layout, Rect};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use windows::Win32::{
    Foundation::{ERROR_SUCCESS, GetLastError, HWND, LPARAM, LRESULT, RECT, SetLastError, WPARAM},
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DwmSetWindowAttribute,
    },
    System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const SUBCLASS_ID: usize = 0x5355_544c;
const MAX_Z_ORDER_WINDOWS: usize = 256;

fn owned_window(hwnd: isize) -> Result<HWND> {
    let hwnd = HWND(hwnd as _);
    // SAFETY: These queries neither dispatch messages nor dereference HWNDs.
    unsafe {
        ensure!(
            IsWindow(Some(hwnd)).as_bool(),
            "Taskbar lyric HWND is invalid"
        );
        let mut process = 0;
        let thread = GetWindowThreadProcessId(hwnd, Some(&mut process));
        ensure!(
            process == GetCurrentProcessId() && thread == GetCurrentThreadId(),
            "Taskbar lyric HWND must belong to this foreground thread"
        );
    }
    Ok(hwnd)
}

fn set_window_long(hwnd: HWND, index: WINDOW_LONG_PTR_INDEX, value: isize) -> Result<()> {
    // SAFETY: Only our window's foreground thread calls this helper. A zero
    // previous value is valid, so distinguish it from an actual Win32 failure.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let previous = SetWindowLongPtrW(hwnd, index, value);
        ensure!(
            previous != 0 || GetLastError() == ERROR_SUCCESS,
            "Set taskbar lyric window value: {}",
            windows::core::Error::from_thread()
        );
    }
    Ok(())
}

pub(super) fn configure(hwnd: isize, layout: &Layout, bounds: Rect) -> Result<()> {
    let hwnd = owned_window(hwnd)?;
    let taskbar = HWND(layout.taskbar as _);
    let width = bounds.width;
    let height = bounds.height;
    ensure!(
        width > 0 && height > 0,
        "Taskbar lyric bounds must be positive"
    );
    // SAFETY: The caller has released GPUI borrows; hwnd belongs to this thread.
    // The taskbar is only an owner. No child relationship or input queue is made.
    unsafe {
        ensure!(
            taskbar != hwnd && IsWindow(Some(taskbar)).as_bool(),
            "Explorer taskbar HWND is invalid"
        );
        let mut taskbar_pid = 0;
        ensure!(
            GetWindowThreadProcessId(taskbar, Some(&mut taskbar_pid)) != 0
                && taskbar_pid == layout.explorer_pid,
            "Taskbar HWND does not belong to the discovered Explorer process"
        );
        ensure!(
            SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0).as_bool(),
            "Install taskbar lyric no-activate subclass: {}",
            windows::core::Error::from_thread()
        );
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let decorations =
            WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CHILD;
        set_window_long(
            hwnd,
            GWL_STYLE,
            (style & !(decorations.0 as isize)) | WS_POPUP.0 as isize,
        )?;
        let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        set_window_long(
            hwnd,
            GWL_EXSTYLE,
            (extended | WS_EX_TOOLWINDOW.0 as isize | WS_EX_NOACTIVATE.0 as isize)
                & !(WS_EX_APPWINDOW.0 as isize),
        )?;
        // Keep GPUI's DirectComposition styles intact: in particular, do not
        // add WS_EX_LAYERED or call SetLayeredWindowAttributes here.
        set_window_long(hwnd, GWLP_HWNDPARENT, layout.taskbar)?;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&DWMWA_COLOR_NONE as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
        .context("Remove taskbar lyric border")?;
        let corners = DWMWCP_DONOTROUND.0;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corners as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        )
        .context("Remove taskbar lyric rounded corners")?;
        SetWindowPos(
            hwnd,
            None,
            bounds.x,
            bounds.y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
        )
        .context("Place taskbar lyric window")?;
        let _previously_visible = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Showing a window can itself change z-order. Settle ordering after the
        // show rather than relying on its non-activation flag to preserve it.
        sync_z_order(hwnd.0 as isize, layout.taskbar)?;
    }
    Ok(())
}

/// Follow SPlayer's taskbar z-order behavior, with a bounded predecessor walk.
pub(super) fn sync_z_order(hwnd: isize, taskbar: isize) -> Result<()> {
    let hwnd = owned_window(hwnd)?;
    let taskbar = HWND(taskbar as _);
    // SAFETY: Every mutation targets our validated foreground-thread window.
    // Only read-only validity/style/z-order queries target Explorer.
    unsafe {
        ensure!(
            taskbar != hwnd && IsWindow(Some(taskbar)).as_bool(),
            "Explorer taskbar HWND is invalid"
        );
        ensure!(
            GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) == taskbar.0 as isize,
            "Taskbar lyric owner changed; rediscover Explorer before synchronizing"
        );
        let is_topmost =
            |window| GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        let taskbar_topmost = is_topmost(taskbar);
        let mut in_place = !taskbar_topmost && !is_topmost(hwnd);
        if taskbar_topmost && is_topmost(hwnd) {
            let mut cursor = taskbar;
            for _ in 0..MAX_Z_ORDER_WINDOWS {
                let Ok(previous) = GetWindow(cursor, GW_HWNDPREV) else {
                    break;
                };
                if previous == hwnd {
                    in_place = true;
                    break;
                }
                if previous == cursor || previous == taskbar {
                    break;
                }
                cursor = previous;
            }
        }
        if !in_place {
            SetWindowPos(
                hwnd,
                Some(if taskbar_topmost {
                    HWND_TOPMOST
                } else {
                    taskbar
                }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
            .context("Synchronize taskbar lyric z-order")?;
        }
    }
    Ok(())
}

pub(super) fn hide(hwnd: isize) {
    let Ok(hwnd) = owned_window(hwnd) else { return };
    // SAFETY: The validated HWND belongs to the calling foreground thread.
    unsafe {
        let _previously_visible = ShowWindow(hwnd, SW_HIDE);
    }
}

pub(super) fn alive(hwnd: isize) -> bool {
    owned_window(hwnd).is_ok()
}

/// Release the Explorer owner before removing the GPUI window. The subclass has
/// no allocation or borrowed callback data, including on an exceptional removal.
pub(super) fn detach(hwnd: isize) {
    let Ok(hwnd) = owned_window(hwnd) else { return };
    if let Err(error) = set_window_long(hwnd, GWLP_HWNDPARENT, 0) {
        log::warn!("Cannot detach taskbar lyric owner: {error:#}");
    }
    // SAFETY: Removal runs on the same thread that installed this stateless proc.
    unsafe {
        if GetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, None).as_bool()
            && !RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID).as_bool()
        {
            log::warn!("Cannot remove taskbar lyric no-activate subclass");
        }
    }
}

/// Native protocol evidence only. A directed WM_MOUSEACTIVATE query does not
/// prove physical click behavior or compositor visibility.
pub(super) fn inspect(hwnd: isize) -> Value {
    let hwnd = match owned_window(hwnd) {
        Ok(hwnd) => hwnd,
        Err(error) => return json!({"hwnd": hwnd, "valid": false, "error": error.to_string()}),
    };
    // SAFETY: Queries target our validated HWND. Only send the activation query
    // when our stateless subclass is installed, so it cannot enter GPUI state.
    unsafe {
        let mut rect = RECT::default();
        let rect = GetWindowRect(hwnd, &mut rect).ok().map(|()| {
            json!({"left": rect.left, "top": rect.top, "right": rect.right, "bottom": rect.bottom})
        });
        let foreground_before = GetForegroundWindow();
        let subclass_installed =
            GetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, None).as_bool();
        let mouse_activate_result = subclass_installed.then(|| {
            SendMessageW(
                hwnd,
                WM_MOUSEACTIVATE,
                Some(WPARAM(0)),
                Some(LPARAM(((WM_LBUTTONDOWN << 16) | HTCLIENT) as isize)),
            )
            .0
        });
        let foreground_after = GetForegroundWindow();
        json!({
            "hwnd": hwnd.0 as usize,
            "valid": true,
            "owner": GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) as usize,
            "style": GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
            "exstyle": GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            "visible": IsWindowVisible(hwnd).as_bool(),
            "foreground": foreground_after.0 as usize,
            "is_foreground": foreground_after == hwnd,
            "rect": rect,
            "dpi": GetDpiForWindow(hwnd),
            "subclass_installed": subclass_installed,
            "mouse_activate_result": mouse_activate_result,
            "mouse_activate_query": if subclass_installed { "synthetic WM_MOUSEACTIVATE; not a physical click" } else { "not queried" },
            "mouse_activate_foreground_before": foreground_before.0 as usize,
            "mouse_activate_foreground_after": foreground_after.0 as usize,
        })
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_MOUSEACTIVATE {
        // GPUI otherwise unconditionally returns MA_ACTIVATE even with the
        // WS_EX_NOACTIVATE style. Preserve mouse events while denying focus.
        return LRESULT(MA_NOACTIVATE as isize);
    }
    // SAFETY: This stateless subclass is installed only on our foreground HWND.
    unsafe {
        if message == WM_NCDESTROY {
            let _removed = RemoveWindowSubclass(hwnd, Some(subclass_proc), id);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

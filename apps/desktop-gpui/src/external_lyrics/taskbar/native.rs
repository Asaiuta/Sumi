//! Borrowed HWND operations for the Windows 11 taskbar lyric window.
//! Call on its foreground thread after releasing all GPUI App/Window borrows.
use super::layout::{Layout, Rect};
use anyhow::{Context, Result, ensure};
#[cfg(feature = "native-probe")]
use serde_json::{Value, json};
#[cfg(feature = "native-probe")]
use windows::Win32::Foundation::RECT;
use windows::Win32::{
    Foundation::{ERROR_SUCCESS, GetLastError, HWND, LPARAM, LRESULT, SetLastError, WPARAM},
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DwmSetWindowAttribute,
    },
    System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
    UI::{
        Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const SUBCLASS_ID: usize = 0x5355_544c;
const MAX_Z_ORDER_WINDOWS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZOrderAction {
    Keep,
    PlaceAboveTaskbar,
    Demote,
}

fn z_order_action(taskbar_topmost: bool, window_topmost: bool, in_place: bool) -> ZOrderAction {
    if taskbar_topmost {
        if in_place {
            ZOrderAction::Keep
        } else {
            ZOrderAction::PlaceAboveTaskbar
        }
    } else if window_topmost {
        ZOrderAction::Demote
    } else {
        ZOrderAction::Keep
    }
}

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

/// Keep the overlay directly above the taskbar while leaving shell flyouts in front.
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
        let window_topmost = is_topmost(hwnd);
        let mut insert_after = None;
        let mut in_place = !taskbar_topmost && !window_topmost;
        if taskbar_topmost {
            if let Ok(previous) = GetWindow(taskbar, GW_HWNDPREV)
                && !previous.0.is_null()
                && previous != hwnd
            {
                insert_after = Some(previous);
            }
            if window_topmost {
                let mut cursor = taskbar;
                for _ in 0..MAX_Z_ORDER_WINDOWS {
                    let Ok(previous) = GetWindow(cursor, GW_HWNDPREV) else {
                        break;
                    };
                    if previous.0.is_null() || previous == cursor || previous == taskbar {
                        break;
                    }
                    if previous == hwnd {
                        in_place = true;
                        break;
                    }
                    cursor = previous;
                }
            }
        }
        match z_order_action(taskbar_topmost, window_topmost, in_place) {
            ZOrderAction::Keep => {}
            ZOrderAction::PlaceAboveTaskbar => {
                // Insert below the window already immediately above Explorer's
                // taskbar. This keeps shell flyouts above the lyric overlay.
                let predecessor = insert_after
                    .filter(|window| IsWindow(Some(*window)).as_bool())
                    .unwrap_or(HWND_TOPMOST);
                SetWindowPos(
                    hwnd,
                    Some(predecessor),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                )
                .context("Synchronize taskbar lyric z-order")?;
            }
            ZOrderAction::Demote => {
                SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                )
                .context("Remove taskbar lyric from topmost band")?;
                let below = GetWindow(taskbar, GW_HWNDPREV)
                    .ok()
                    .filter(|window| {
                        !window.0.is_null() && *window != hwnd && IsWindow(Some(*window)).as_bool()
                    })
                    .unwrap_or(HWND_BOTTOM);
                let _ = SetWindowPos(
                    hwnd,
                    Some(below),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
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

#[cfg(feature = "native-probe")]
pub(super) fn inspect(hwnd: isize) -> Value {
    use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, RGN_ERROR};

    let hwnd = match owned_window(hwnd) {
        Ok(hwnd) => hwnd,
        Err(error) => return json!({"valid": false, "error": format!("{error:#}")}),
    };
    // SAFETY: Every query targets our validated foreground-thread window.
    unsafe {
        let mut rect = RECT::default();
        let rect = GetWindowRect(hwnd, &mut rect).ok().map(|()| {
            json!({"left": rect.left, "top": rect.top, "right": rect.right, "bottom": rect.bottom})
        });
        let mut region = RECT::default();
        let region_type = GetWindowRgnBox(hwnd, &mut region);
        json!({
            "valid": true,
            "owner": GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) as usize,
            "style": GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
            "exstyle": GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            "visible": IsWindowVisible(hwnd).as_bool(),
            "rect": rect,
            "window_region": (region_type != RGN_ERROR).then(|| json!({
                "kind": region_type.0,
                "left": region.left,
                "top": region.top,
                "right": region.right,
                "bottom": region.bottom,
            })),
        })
    }
}

/// Apply an HRGN so the transparent unused part of the taskbar slot remains
/// clickable. SetWindowRgn takes ownership of the region on success.
pub(super) fn set_shape(
    hwnd: isize,
    max_width: i32,
    width: i32,
    height: i32,
    right: bool,
) -> Result<()> {
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject, HGDIOBJ, SetWindowRgn};

    let hwnd = owned_window(hwnd)?;
    let width = width.clamp(1, max_width.max(1));
    let left = if right { max_width - width } else { 0 };
    // SAFETY: Dimensions are positive and relative to our validated HWND.
    let region = unsafe { CreateRectRgn(left, 0, left + width, height.max(1)) };
    ensure!(
        !region.0.is_null(),
        "Create taskbar lyric window region failed"
    );
    // SAFETY: The region is valid and SetWindowRgn takes ownership on success.
    if unsafe { SetWindowRgn(hwnd, Some(region), true) } == 0 {
        // SAFETY: Ownership remained with us because SetWindowRgn failed.
        let _ = unsafe { DeleteObject(HGDIOBJ(region.0)) };
        anyhow::bail!(
            "Set taskbar lyric window region failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

/// Restore the full HWND region when content shrinking is disabled.
pub(super) fn clear_shape(hwnd: isize) -> Result<()> {
    use windows::Win32::Graphics::Gdi::SetWindowRgn;

    let hwnd = owned_window(hwnd)?;
    // SAFETY: A null region removes the explicit region from our validated HWND.
    ensure!(
        unsafe { SetWindowRgn(hwnd, None, true) } != 0,
        "Clear taskbar lyric window region: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::{ZOrderAction, z_order_action};

    #[test]
    fn z_order_policy_preserves_shell_flyouts_and_demotes_after_fullscreen() {
        assert_eq!(
            z_order_action(true, true, true),
            ZOrderAction::Keep,
            "an overlay already adjacent to the taskbar needs no SetWindowPos"
        );
        assert_eq!(
            z_order_action(true, false, false),
            ZOrderAction::PlaceAboveTaskbar
        );
        assert_eq!(z_order_action(false, true, false), ZOrderAction::Demote);
        assert_eq!(z_order_action(false, false, true), ZOrderAction::Keep);
    }
}

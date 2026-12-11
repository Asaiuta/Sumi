//! Read-only Win11 primary-taskbar discovery. COM interfaces never leave `scan`.

use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, HWND, RECT},
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Registry::{
                HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
                RegGetValueW,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation, IUIAutomation2, TreeScope_Descendants,
                UIA_ButtonControlTypeId, UIA_HyperlinkControlTypeId,
            },
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                FindWindowExW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
                MONITORINFOF_PRIMARY,
            },
        },
    },
    core::{Interface, PCWSTR, PWSTR, w},
};

const MAX_UIA_ELEMENTS: i32 = 4096;
const BRIDGE_CLASS: PCWSTR = w!("Windows.UI.Composition.DesktopWindowContentBridge");

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Layout {
    pub taskbar: isize,
    pub explorer_pid: u32,
    pub dpi: u32,
    pub build: u32,
    pub taskbar_rect: Rect,
    pub left: Rect,
    pub right: Rect,
    pub is_centered: bool,
    pub is_light: bool,
    pub automation_ids: Vec<String>,
}

impl Layout {
    pub(super) fn same_presentation(&self, other: &Self) -> bool {
        self.taskbar == other.taskbar
            && self.explorer_pid == other.explorer_pid
            && self.dpi == other.dpi
            && self.build == other.build
            && self.taskbar_rect == other.taskbar_rect
            && self.left == other.left
            && self.right == other.right
            && self.is_centered == other.is_centered
            && self.is_light == other.is_light
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    fn from_native(rect: RECT) -> Option<Self> {
        let width = rect.right.checked_sub(rect.left)?;
        let height = rect.bottom.checked_sub(rect.top)?;
        (width > 0 && height > 0).then_some(Self {
            x: rect.left,
            y: rect.top,
            width,
            height,
        })
    }

    fn right(self) -> i32 {
        self.x.saturating_add(self.width)
    }

    fn bottom(self) -> i32 {
        self.y.saturating_add(self.height)
    }

    fn intersect(self, other: Self) -> Option<Self> {
        Self::from_native(RECT {
            left: self.x.max(other.x),
            top: self.y.max(other.y),
            right: self.right().min(other.right()),
            bottom: self.bottom().min(other.bottom()),
        })
    }

    fn union(self, other: Self) -> Self {
        Self {
            x: self.x.min(other.x),
            y: self.y.min(other.y),
            width: self.right().max(other.right()) - self.x.min(other.x),
            height: self.bottom().max(other.bottom()) - self.y.min(other.y),
        }
    }
}

#[derive(Debug)]
pub(super) enum ScanFailure {
    UnsupportedWindowsBuild(u32),
    Failed(anyhow::Error),
}

impl std::fmt::Display for ScanFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedWindowsBuild(build) => {
                write!(
                    f,
                    "taskbar lyrics require Windows 11 (build 22000 or newer; found {build})"
                )
            }
            Self::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

/// Must be called on the dedicated scan worker, never the GPUI thread.
pub(super) fn scan(cancelled: &AtomicBool) -> std::result::Result<Layout, ScanFailure> {
    let deadline = Instant::now() + Duration::from_secs(8);
    check_cancelled(cancelled, deadline).map_err(ScanFailure::Failed)?;
    let build = windows_build().map_err(ScanFailure::Failed)?;
    if build < 22000 {
        return Err(ScanFailure::UnsupportedWindowsBuild(build));
    }
    scan_impl(cancelled, deadline, build).map_err(ScanFailure::Failed)
}

fn scan_impl(cancelled: &AtomicBool, deadline: Instant, build: u32) -> Result<Layout> {
    check_cancelled(cancelled, deadline)?;
    let (taskbar, explorer_pid) = find_taskbar()?;
    ensure!(
        unsafe { IsWindowVisible(taskbar) }.as_bool(),
        "taskbar is hidden"
    );
    let taskbar_rect = window_rect(taskbar)?;
    let monitor = unsafe { MonitorFromWindow(taskbar, MONITOR_DEFAULTTONULL) };
    let mut monitor_info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    ensure!(
        unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool()
            && monitor_info.dwFlags & MONITORINFOF_PRIMARY != 0,
        "taskbar does not belong to the primary display"
    );
    let monitor_rect =
        Rect::from_native(monitor_info.rcMonitor).context("primary monitor has invalid bounds")?;
    let dpi = unsafe { GetDpiForWindow(taskbar) };
    ensure!(dpi != 0, "taskbar DPI is unavailable");
    ensure!(
        taskbar_rect.intersect(monitor_rect) == Some(taskbar_rect)
            && taskbar_rect.width > taskbar_rect.height
            && taskbar_rect.bottom() == monitor_rect.bottom()
            && i64::from(taskbar_rect.height) * 96 >= 24 * i64::from(dpi),
        "taskbar is not a visible horizontal Win11 bottom taskbar"
    );

    // The notification area is a required occupied boundary. Guessing its extent
    // from a missing HWND could place the probe over system controls.
    let tray = unsafe { FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), None) }
        .context("taskbar notification area was not found")?;
    ensure!(
        window_pid(tray) == explorer_pid,
        "notification area owner changed"
    );
    let tray_rect = window_rect(tray)?
        .intersect(taskbar_rect)
        .context("notification area is outside the taskbar")?;

    // Reverse local drop order releases every UIA interface before COM teardown.
    let _com = ComApartment::new()?;
    let automation: IUIAutomation = unsafe {
        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .context("create taskbar UI Automation client")?
    };
    // Win11 supplies IUIAutomation2. Do not silently use its unbounded defaults.
    let automation2: IUIAutomation2 = automation.cast()?;
    unsafe {
        automation2.SetConnectionTimeout(1500)?;
        automation2.SetTransactionTimeout(1500)?;
    }
    let condition = unsafe { automation.CreateTrueCondition()? };
    let mut content: Option<Rect> = None;
    let mut blockers = vec![tray_rect];
    let mut automation_ids = Vec::new();
    let mut found_start = false;
    let mut previous = None;
    let mut bridge_count = 0;
    loop {
        check_cancelled(cancelled, deadline)?;
        let Ok(bridge) = (unsafe { FindWindowExW(Some(taskbar), previous, BRIDGE_CLASS, None) })
        else {
            break;
        };
        if bridge.0.is_null() {
            break;
        }
        previous = Some(bridge);
        bridge_count += 1;
        ensure!(
            bridge_count <= 16,
            "unexpected number of taskbar XAML bridges"
        );
        ensure!(
            window_pid(bridge) == explorer_pid,
            "XAML bridge owner changed"
        );
        let element = unsafe { automation.ElementFromHandle(bridge)? };
        let elements = unsafe { element.FindAll(TreeScope_Descendants, &condition)? };
        let count = unsafe { elements.Length()? };
        ensure!(
            (0..=MAX_UIA_ELEMENTS).contains(&count),
            "unexpected taskbar UIA tree size"
        );
        for index in 0..count {
            check_cancelled(cancelled, deadline)?;
            let item = unsafe { elements.GetElement(index)? };
            let id = unsafe { item.CurrentAutomationId()? }.to_string();
            let class = unsafe { item.CurrentClassName()? }.to_string();
            if !id.is_empty() {
                automation_ids.push(id.clone());
            }
            if unsafe { item.CurrentIsOffscreen()? }.as_bool() {
                continue;
            }
            let Some(rect) = Rect::from_native(unsafe { item.CurrentBoundingRectangle()? })
                .and_then(|rect| rect.intersect(taskbar_rect))
            else {
                continue;
            };
            let recognized = class == "Taskbar.TaskListButtonAutomationPeer"
                || matches!(
                    id.as_str(),
                    "StartButton" | "SearchButton" | "SearchBoxTextBlock"
                );
            if recognized {
                found_start |= id == "StartButton";
                content = Some(content.map_or(rect, |old| old.union(rect)));
            } else {
                let control_type = unsafe { item.CurrentControlType()? };
                if id == "WidgetsButton"
                    || control_type == UIA_ButtonControlTypeId
                    || control_type == UIA_HyperlinkControlTypeId
                    || unsafe { item.CurrentIsKeyboardFocusable()? }.as_bool()
                {
                    // Unknown actionable peers are occupied too. This safely
                    // sacrifices space when a new shell control appears.
                    blockers.push(rect);
                }
            }
        }
    }
    ensure!(bridge_count > 0, "taskbar XAML bridge was not found");
    ensure!(found_start, "taskbar UIA StartButton was not found");
    let content = content.context("recognized taskbar content was not found")?;
    let (left, right) = free_space(taskbar_rect, content, &blockers);
    check_cancelled(cancelled, deadline)?;
    // Explorer may have restarted while its cross-process UIA tree was queried.
    ensure!(
        window_pid(taskbar) == explorer_pid,
        "taskbar owner changed during scan"
    );
    ensure!(
        window_rect(taskbar)? == taskbar_rect,
        "taskbar moved during scan"
    );
    check_cancelled(cancelled, deadline)?;
    automation_ids.sort_unstable();
    automation_ids.dedup();
    Ok(Layout {
        taskbar: taskbar.0 as isize,
        explorer_pid,
        dpi,
        build,
        taskbar_rect,
        left,
        right,
        is_centered: registry_dword(
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            w!("TaskbarAl"),
        )
        .map_or_else(
            || content.x > taskbar_rect.x + taskbar_rect.width / 4,
            |value| value == 1,
        ),
        is_light: registry_dword(
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
        )
        .is_some_and(|value| value != 0),
        automation_ids,
    })
}

fn check_cancelled(cancelled: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(
        !cancelled.load(Ordering::Relaxed),
        "taskbar layout scan cancelled"
    );
    ensure!(
        Instant::now() < deadline,
        "taskbar UI Automation scan exceeded 8 seconds"
    );
    Ok(())
}

/// Cheap HWND-only validation for periodic owner checks; never calls COM.
pub(super) fn still_current(layout: &Layout) -> bool {
    let hwnd = HWND(layout.taskbar as *mut _);
    if hwnd.0.is_null()
        || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        || window_pid(hwnd) != layout.explorer_pid
        || unsafe { GetDpiForWindow(hwnd) } != layout.dpi
        || !window_rect(hwnd).is_ok_and(|rect| rect == layout.taskbar_rect)
    {
        return false;
    }
    let mut previous = None;
    for _ in 0..16 {
        let Ok(candidate) = (unsafe { FindWindowExW(None, previous, w!("Shell_TrayWnd"), None) })
        else {
            return false;
        };
        if candidate.0.is_null() {
            return false;
        }
        if candidate == hwnd {
            return true;
        }
        previous = Some(candidate);
    }
    false
}

fn free_space(taskbar: Rect, content: Rect, blockers: &[Rect]) -> (Rect, Rect) {
    let mut left_start = taskbar.x;
    let left_end = content.x;
    let right_start = content.right();
    let mut right_end = taskbar.right();
    for blocker in blockers.iter().filter_map(|rect| rect.intersect(taskbar)) {
        if blocker.x < left_end {
            left_start = left_start.max(blocker.right().min(left_end));
        }
        if blocker.right() > right_start {
            right_end = right_end.min(blocker.x.max(right_start));
        }
    }
    (
        Rect {
            x: left_start,
            y: taskbar.y,
            width: (left_end - left_start).max(0),
            height: taskbar.height,
        },
        Rect {
            x: right_start,
            y: taskbar.y,
            width: (right_end - right_start).max(0),
            height: taskbar.height,
        },
    )
}

fn window_rect(hwnd: HWND) -> Result<Rect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect)? };
    Rect::from_native(rect).context("window has empty or invalid bounds")
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn find_taskbar() -> Result<(HWND, u32)> {
    let mut previous = None;
    // Bounded even if shell windows are being replaced while enumerating.
    for _ in 0..16 {
        let hwnd = unsafe { FindWindowExW(None, previous, w!("Shell_TrayWnd"), None) }
            .context("Explorer taskbar was not found")?;
        ensure!(!hwnd.0.is_null(), "Explorer taskbar was not found");
        previous = Some(hwnd);
        let pid = window_pid(hwnd);
        if pid == 0 {
            continue;
        }
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            continue;
        };
        let mut path = [0u16; 32768];
        let mut len = path.len() as u32;
        let result = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &mut len,
            )
        };
        let _ = unsafe { CloseHandle(process) };
        if result.is_ok()
            && String::from_utf16_lossy(&path[..len as usize])
                .to_ascii_lowercase()
                .ends_with("\\explorer.exe")
        {
            return Ok((hwnd, pid));
        }
    }
    bail!("no verified Explorer Shell_TrayWnd was found")
}

fn windows_build() -> Result<u32> {
    let mut buffer = [0u16; 32];
    let mut size = size_of_val(&buffer) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .context("read Windows build number")?;
    let len = buffer
        .iter()
        .position(|ch| *ch == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
        .parse()
        .context("invalid Windows build number")
}

fn registry_dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (result == ERROR_SUCCESS).then_some(value)
}

pub(super) fn taskbar_is_light() -> bool {
    registry_dword(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("SystemUsesLightTheme"),
    )
    .is_some_and(|value| value != 0)
}

struct ComApartment;

impl ComApartment {
    fn new() -> Result<Self> {
        // A changed apartment is an error: this worker owns an MTA scan rather
        // than borrowing an unrelated STA with different message-pump rules.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Rect};

    fn layout() -> Layout {
        Layout {
            taskbar: 1,
            explorer_pid: 2,
            dpi: 144,
            build: 26100,
            taskbar_rect: Rect {
                x: 0,
                y: 2088,
                width: 3840,
                height: 72,
            },
            left: Rect {
                x: 0,
                y: 2088,
                width: 900,
                height: 72,
            },
            right: Rect {
                x: 3000,
                y: 2088,
                width: 840,
                height: 72,
            },
            is_centered: true,
            is_light: true,
            automation_ids: vec!["old-icon".into()],
        }
    }

    #[test]
    fn probe_only_automation_ids_do_not_change_window_presentation() {
        let original = layout();
        let mut refreshed = original.clone();
        refreshed.automation_ids = vec!["new-icon".into()];
        assert!(original.same_presentation(&refreshed));
    }

    #[test]
    fn dpi_change_invalidates_window_presentation() {
        let original = layout();
        let mut refreshed = original.clone();
        refreshed.dpi = 192;
        assert!(!original.same_presentation(&refreshed));
    }
}

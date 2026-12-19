//! Win32 boundary for the existing GPUI main HWND. No GPUI state is borrowed here.
//! Call every method on the window thread, outside an App/Window update borrow.
use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    ptr::NonNull,
    rc::Rc,
};

use anyhow::{Context, Result, bail, ensure};
use windows::{
    Win32::{
        Foundation::{
            ERROR_SUCCESS, GetLastError, HWND, LPARAM, LRESULT, POINT, SetLastError, WPARAM,
        },
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        System::{
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
            Threading::GetCurrentThreadId,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

use super::tray;

const SUBCLASS_ID: usize = 0x5355_4d49;
const TRAY_ID: u32 = 1;
// The SDK defines this as a macro; windows 0.62 projects its component constants.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Show,
    Menu {
        x: i32,
        y: i32,
    },
    TaskbarCreated,
    TaskbarButtonCreated,
    TaskbarClick(usize),
    ThemeChanged,
    Media(super::smtc::MediaEvent),
    Hotkey {
        generation: u64,
        action: crate::shortcuts::Action,
    },
}

struct CallbackState {
    sender: async_channel::Sender<super::Message>,
    wake_message: u32,
    tray_message: u32,
    taskbar_created: u32,
    taskbar_button_created: u32,
    attached: Cell<bool>,
    owned_by_host: Cell<bool>,
    hotkey_generation: Cell<u64>,
    cover_preview: RefCell<super::taskbar_preview::Cache>,
}

pub struct NativeHost {
    hwnd: HWND,
    // Box allocation is owned through a raw pointer: &mut NativeHost must not
    // retag/borrow the callback allocation while Win32 dispatches synchronously.
    callback: NonNull<CallbackState>,
    icon: OwnedIcon,
    icon_dark: bool,
    title: String,
    tray_present: bool,
    media: Option<super::smtc::Smtc>,
    taskbar: Option<super::taskbar::Taskbar>,
    hotkeys: super::hotkeys::native::Registry,
    _main_thread: PhantomData<Rc<()>>,
}

impl NativeHost {
    pub fn install(
        hwnd: isize,
        wake_message: u32,
        sender: async_channel::Sender<super::Message>,
    ) -> Result<Self> {
        let hwnd = HWND(hwnd as _);
        // SAFETY: validation precedes any operation on the borrowed HWND.
        unsafe {
            ensure!(
                IsWindow(Some(hwnd)).as_bool(),
                "main window no longer exists"
            );
            ensure!(
                GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId(),
                "native host must be installed on the window thread"
            );
            ensure!(
                !GetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, None).as_bool(),
                "native host is already installed"
            );
        }
        ensure!(
            (0xc000..=0xffff).contains(&wake_message),
            "wake message is not a registered message"
        );
        let tray_message = unsafe { RegisterWindowMessageW(w!("Sumi.TrayCallback.v1")) };
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let taskbar_button_created = unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) };
        ensure!(
            tray_message != 0 && taskbar_created != 0 && taskbar_button_created != 0,
            "could not register tray messages"
        );
        let icon_dark = dark_menu_icons();
        let icon = OwnedIcon::load(icon_dark)?;
        let callback = NonNull::from(Box::leak(Box::new(CallbackState {
            sender,
            wake_message,
            tray_message,
            taskbar_created,
            taskbar_button_created,
            attached: Cell::new(false),
            owned_by_host: Cell::new(true),
            hotkey_generation: Cell::new(0),
            cover_preview: RefCell::new(super::taskbar_preview::Cache::default()),
        })));
        let mut host = Self {
            hwnd,
            callback,
            icon,
            icon_dark,
            title: tray::display_title(""),
            tray_present: false,
            media: None,
            taskbar: None,
            hotkeys: super::hotkeys::native::Registry::new(hwnd),
            _main_thread: PhantomData,
        };
        // SAFETY: the Box stays alive until removal or WM_NCDESTROY; installation
        // and destruction are restricted to this HWND's thread.
        unsafe {
            ensure!(
                SetWindowSubclass(
                    hwnd,
                    Some(subclass_proc),
                    SUBCLASS_ID,
                    callback.as_ptr() as usize
                )
                .as_bool(),
                "SetWindowSubclass failed"
            );
            callback.as_ref().attached.set(true);
        }
        host.recreate_tray();
        host.ensure_window()?;
        Ok(host)
    }

    fn ensure_window(&self) -> Result<()> {
        // attached also rejects a subsequently reused numeric HWND.
        unsafe {
            ensure!(
                self.callback.as_ref().attached.get() && IsWindow(Some(self.hwnd)).as_bool(),
                "main window no longer exists"
            );
        }
        Ok(())
    }

    pub fn sync_hotkeys(
        &mut self,
        config: &super::hotkeys::Config,
    ) -> Result<super::hotkeys::Effective> {
        self.ensure_window()?;
        unsafe {
            self.callback
                .as_ref()
                .hotkey_generation
                .set(config.generation);
        }
        let conflicts = self.hotkeys.sync(config);
        Ok(super::hotkeys::Effective {
            registered: self.hotkeys.active(),
            conflicts,
        })
    }
    pub fn probe_hotkey(
        &self,
        binding: &crate::shortcuts::Binding,
    ) -> Result<(), super::hotkeys::Failure> {
        self.ensure_window()
            .map_err(|_| super::hotkeys::Failure::Unavailable)?;
        self.hotkeys.probe(binding)
    }

    pub fn reset_taskbar(&mut self) {
        if let Some(taskbar) = &mut self.taskbar {
            taskbar.invalidate();
        }
    }

    pub fn sync_taskbar(&mut self, snapshot: super::taskbar::Snapshot) -> Result<()> {
        self.ensure_window()?;
        if !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            return Ok(());
        }
        if self.taskbar.is_none() {
            self.taskbar = Some(super::taskbar::Taskbar::new(self.hwnd)?);
        }
        if let Some(taskbar) = &mut self.taskbar {
            taskbar.sync(snapshot, dark_menu_icons())?;
        }
        Ok(())
    }

    pub fn set_cover_preview(&mut self, pixels: Option<image::RgbaImage>) -> Result<()> {
        self.ensure_window()?;
        let enabled = pixels.is_some();
        // Publish pixels before enabling DWM callbacks, and release the RefCell
        // borrow before entering Win32 (which can synchronously reenter us).
        unsafe {
            self.callback
                .as_ref()
                .cover_preview
                .borrow_mut()
                .set_image(pixels)?;
        }
        if let Err(error) = super::taskbar_preview::set_window_preview(self.hwnd.0.cast(), enabled)
        {
            unsafe {
                *self.callback.as_ref().cover_preview.borrow_mut() = Default::default();
            }
            if enabled
                && let Err(rollback) =
                    super::taskbar_preview::set_window_preview(self.hwnd.0.cast(), false)
            {
                log::error!("Cannot disable failed taskbar cover preview: {rollback:#}");
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn sync_media(
        &mut self,
        generation: u64,
        enabled: bool,
        playback: &crate::service_adapter::state::Playback,
        artwork: &crate::service_adapter::Artwork,
    ) -> Result<()> {
        self.ensure_window()?;
        if !enabled || playback.file_path.is_none() {
            self.media = None;
            return Ok(());
        }
        if self
            .media
            .as_ref()
            .is_some_and(|media| media.generation != generation)
        {
            self.media = None;
        }
        if self.media.is_none() {
            // SAFETY: ensure_window validated the callback allocation and HWND.
            let sender = unsafe { self.callback.as_ref().sender.clone() };
            self.media = Some(super::smtc::Smtc::new(self.hwnd, sender, generation)?);
        }
        if let Some(media) = &mut self.media {
            media.sync(playback, artwork)?;
        }
        Ok(())
    }

    pub fn show(&self) -> Result<()> {
        self.ensure_window()?;
        // SAFETY: the caller released GPUI borrows before entering this method;
        // ShowWindow may dispatch WM_SIZE and other messages synchronously.
        unsafe {
            let command = if IsIconic(self.hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            // ShowWindow returns the previous visibility state, not a status.
            let _previous_visibility = ShowWindow(self.hwnd, command);
        }
        self.ensure_window()?;
        unsafe {
            ensure!(
                IsWindowVisible(self.hwnd).as_bool(),
                "main window could not be shown"
            );
            if !SetForegroundWindow(self.hwnd).as_bool() && GetForegroundWindow() != self.hwnd {
                // Visibility succeeded. Foreground policy must not prevent the
                // facade from resuming visible-window clocks and rendering.
                log::debug!("Windows denied foreground activation of the visible main window");
            }
        }
        Ok(())
    }

    pub fn hide(&self) -> Result<()> {
        self.ensure_window()?;
        unsafe {
            SendMessageW(self.hwnd, WM_CANCELMODE, None, None);
            // ShowWindow returns the previous visibility state, not a status.
            let _previous_visibility = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.ensure_window()?;
        ensure!(
            !unsafe { IsWindowVisible(self.hwnd) }.as_bool(),
            "main window could not be hidden"
        );
        Ok(())
    }

    /// Updates the notification tooltip; the facade owns the GPUI window title.
    pub fn update_title(&mut self, title: &str) -> Result<()> {
        self.ensure_window()?;
        let title = tray::display_title(title);
        if self.title == title {
            return Ok(());
        }
        // Retain the latest title even if Explorer is restarting; recreation
        // must not restore metadata from the previous track.
        self.title = title;
        if !self.tray_present {
            return Ok(());
        }
        let mut data = self.notify_data();
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        ensure!(
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool(),
            "could not update notification icon tooltip"
        );
        Ok(())
    }

    pub fn sync_tray_theme(&mut self) -> Result<()> {
        self.ensure_window()?;
        let dark = dark_menu_icons();
        if dark == self.icon_dark {
            return Ok(());
        }
        let icon = OwnedIcon::load(dark)?;
        if self.tray_present {
            let mut data = self.notify_data();
            data.hIcon = icon.0;
            data.uFlags = NIF_ICON;
            ensure!(
                unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool(),
                "could not update notification icon theme"
            );
        }
        self.icon = icon;
        self.icon_dark = dark;
        Ok(())
    }

    pub fn recreate_tray(&mut self) -> bool {
        self.tray_present = false;
        if let Err(error) = self.register_tray() {
            log::warn!("Tray unavailable; keeping the taskbar window accessible: {error:#}");
        }
        self.tray_present
    }

    pub fn can_hide_to_tray(&mut self) -> bool {
        // Explorer can lose the icon before its TaskbarCreated message is handled.
        if self.tray_present {
            let mut data = self.notify_data();
            data.uFlags = NIF_TIP | NIF_SHOWTIP;
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
                return true;
            }
        }
        self.recreate_tray()
    }

    fn register_tray(&mut self) -> Result<()> {
        self.ensure_window()?;
        // Explorer may be absent (custom desktop or shell restart). TaskbarCreated
        // retries registration when a shell becomes available on this desktop.
        // SAFETY: GetShellWindow takes no pointers and returns a borrowed HWND.
        if unsafe { GetShellWindow() }.0.is_null() {
            return Ok(());
        }
        let mut data = self.notify_data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        unsafe {
            // NIM_MODIFY makes an explicit repeat request harmless; Explorer's
            // TaskbarCreated path normally succeeds with NIM_ADD.
            ensure!(
                Shell_NotifyIconW(NIM_ADD, &data).as_bool()
                    || Shell_NotifyIconW(NIM_MODIFY, &data).as_bool(),
                "could not add notification icon"
            );
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if !Shell_NotifyIconW(NIM_SETVERSION, &data).as_bool() {
                if !Shell_NotifyIconW(NIM_DELETE, &data).as_bool() {
                    log::debug!(
                        "Could not remove the notification icon after version setup failed"
                    );
                }
                bail!("notification icon version 4 is unavailable");
            }
        }
        self.tray_present = true;
        Ok(())
    }

    fn notify_data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uCallbackMessage: unsafe { self.callback.as_ref().tray_message },
            hIcon: self.icon.0,
            ..Default::default()
        };
        for (target, value) in data
            .szTip
            .iter_mut()
            .take(127)
            .zip(self.title.encode_utf16())
        {
            *target = if value == 0 { 0xfffd } else { value };
        }
        data
    }
}

impl Drop for NativeHost {
    fn drop(&mut self) {
        self.hotkeys.clear();
        self.media = None;
        self.taskbar = None;
        unsafe {
            if let Err(error) =
                super::taskbar_preview::set_window_preview(self.hwnd.0.cast(), false)
            {
                log::debug!("Could not disable the taskbar preview during shutdown: {error}");
            }
            *self.callback.as_ref().cover_preview.borrow_mut() = Default::default();
            // NIM_DELETE identifies a shell resource by (HWND, id); it remains
            // necessary even if the owner HWND has already been destroyed.
            if self.tray_present && !Shell_NotifyIconW(NIM_DELETE, &self.notify_data()).as_bool() {
                log::debug!("Could not remove the notification icon during shutdown");
            }
            let state = self.callback.as_ref();
            if state.attached.get()
                && IsWindow(Some(self.hwnd)).as_bool()
                && !RemoveWindowSubclass(self.hwnd, Some(subclass_proc), SUBCLASS_ID).as_bool()
            {
                // A failed removal must never leave a dangling callback pointer.
                // WM_NCDESTROY takes over the Box in this exceptional path.
                state.owned_by_host.set(false);
                log::error!("native subclass removal failed; callback retained until WM_NCDESTROY");
                return;
            }
            drop(Box::from_raw(self.callback.as_ptr()));
        }
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let pointer = data as *mut CallbackState;
    if pointer.is_null() {
        return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    }
    // SAFETY: NativeHost owns this Box until subclass removal. Only shared
    // references and Cell are used, and no reference spans DefSubclassProc.
    let state = unsafe { &*pointer };
    if message == WM_NCDESTROY {
        state.attached.set(false);
        let reclaim = !state.owned_by_host.get();
        unsafe {
            if !RemoveWindowSubclass(hwnd, Some(subclass_proc), id).as_bool() {
                log::debug!("Could not remove the native subclass during WM_NCDESTROY");
            }
            if reclaim {
                drop(Box::from_raw(pointer));
            }
            return DefSubclassProc(hwnd, message, wparam, lparam);
        }
    }
    if message == WM_COPYDATA {
        // SAFETY: WM_COPYDATA is synchronously marshalled by Windows and the
        // receiver may read the copied payload only until this procedure returns.
        let Some(intent) = (unsafe { decode_orpheus_copydata(lparam) }) else {
            return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        };
        let admitted = state
            .sender
            .try_send(super::Message::Request(super::Request::Show(
                intent.map(crate::actions::Action::Orpheus),
            )))
            .is_ok();
        // The second process requires an acknowledgement only after the bounded
        // owner queue accepted the action.
        return LRESULT(isize::from(admitted));
    }
    if matches!(
        message,
        super::taskbar_preview::WM_DWMSENDICONICTHUMBNAIL
            | super::taskbar_preview::WM_DWMSENDICONICLIVEPREVIEWBITMAP
    ) {
        let handled = super::taskbar_preview::send_iconic_message(
            hwnd.0.cast(),
            message,
            lparam.0,
            &state.cover_preview,
        );
        if handled {
            return LRESULT(0);
        }
    }
    let event = if message == WM_HOTKEY {
        super::hotkeys::native::event_action(wparam.0).map(|action| Event::Hotkey {
            generation: state.hotkey_generation.get(),
            action,
        })
    } else if message == state.wake_message {
        Some(Event::Show)
    } else if message == state.taskbar_created {
        Some(Event::TaskbarCreated)
    } else if message == state.taskbar_button_created {
        Some(Event::TaskbarButtonCreated)
    } else if message == WM_COMMAND && super::taskbar::click(wparam.0).is_some() {
        Some(Event::TaskbarClick(wparam.0))
    } else if message == WM_THEMECHANGED
        || (message == WM_SETTINGCHANGE && unsafe { theme_setting(lparam.0) })
    {
        Some(Event::ThemeChanged)
    } else if message == state.tray_message && ((lparam.0 as u32 >> 16) & 0xffff) == TRAY_ID {
        match lparam.0 as u32 & 0xffff {
            NIN_SELECT | NIN_KEYSELECT => Some(Event::Show),
            WM_CONTEXTMENU => Some(Event::Menu {
                x: wparam.0 as u16 as i16 as i32,
                y: (wparam.0 >> 16) as u16 as i16 as i32,
            }),
            _ => None,
        }
    } else {
        return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    };
    // System theme messages must still reach GPUI's original window procedure.
    let admitted =
        event.is_some_and(|event| state.sender.try_send(super::Message::Native(event)).is_ok());
    if matches!(message, WM_SETTINGCHANGE | WM_THEMECHANGED) {
        return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    }
    // Wake callers receive acknowledgement only after admission to the channel.
    LRESULT(isize::from(admitted))
}

/// Copy and validate a synchronous WM_COPYDATA Orpheus packet. `Some(None)`
/// means the protocol URL is valid but its payload is an unsupported action;
/// the receiver still wakes the app, matching SPlayer's no-op behavior.
unsafe fn decode_orpheus_copydata(
    lparam: LPARAM,
) -> Option<Option<crate::orpheus_protocol::Intent>> {
    if lparam.0 == 0 {
        return None;
    }
    // SAFETY: the caller handles WM_COPYDATA, whose sender supplies a live
    // COPYDATASTRUCT for the synchronous duration of SendMessage.
    let data = unsafe { &*(lparam.0 as *const super::instance::CopyDataStruct) };
    if data.dw_data != super::instance::ORPHEUS_COPYDATA_TAG
        || data.cb_data < 2
        || data.cb_data > 4098
        || data.cb_data % 2 != 0
        || data.lp_data.is_null()
    {
        return None;
    }
    let count = usize::try_from(data.cb_data).ok()? / size_of::<u16>();
    // SAFETY: WM_COPYDATA guarantees the target-readable byte range described
    // by cbData for the duration of the receiving window procedure.
    let utf16 = unsafe { std::slice::from_raw_parts(data.lp_data.cast::<u16>(), count) };
    let (&terminator, content) = utf16.split_last()?;
    if terminator != 0 || content.contains(&0) {
        return None;
    }
    let uri = String::from_utf16(content).ok()?;
    let request = crate::orpheus_protocol::ActivationRequest::parse(uri).ok()?;
    Some(request.intent())
}

/// WM_SETTINGCHANGE supplies a borrowed, NUL-terminated system parameter name.
/// Compare only the theme parameter's length; do not scan an unrelated string.
unsafe fn theme_setting(parameter: isize) -> bool {
    if parameter == 0 {
        return false;
    }
    let pointer = parameter as *const u16;
    for (index, expected) in "ImmersiveColorSet".encode_utf16().chain([0]).enumerate() {
        // SAFETY: called only for the documented WM_SETTINGCHANGE LPARAM. Stop
        // at the first mismatch (including an earlier NUL).
        if unsafe { *pointer.add(index) } != expected {
            return false;
        }
    }
    true
}

pub(super) struct OwnedIcon(pub(super) HICON);
impl OwnedIcon {
    pub(super) fn png(resource: &[u8], edge: i32) -> Result<Self> {
        Ok(Self(
            unsafe {
                CreateIconFromResourceEx(resource, true, 0x0003_0000, edge, edge, LR_DEFAULTCOLOR)
            }
            .context("decode embedded native icon")?,
        ))
    }

    fn load(dark: bool) -> Result<Self> {
        let edge = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let bytes: &[u8] = if dark {
            include_bytes!("../../assets/tray/sumi-dark.ico")
        } else {
            include_bytes!("../../assets/tray/sumi-light.ico")
        };
        let resource = ico_resource(bytes, edge as u32)?;
        Self::png(resource, edge)
    }
}
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if let Err(error) = unsafe { DestroyIcon(self.0) } {
            log::warn!("Could not destroy an owned tray icon: {error}");
        }
    }
}

fn ico_resource(bytes: &[u8], desired: u32) -> Result<&[u8]> {
    ensure!(
        bytes.len() >= 6 && bytes[..4] == [0, 0, 1, 0],
        "invalid embedded ICO header"
    );
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let directory = bytes
        .get(6..6 + count * 16)
        .context("truncated embedded ICO directory")?;
    let entry = directory
        .as_chunks::<16>()
        .0
        .iter()
        .min_by_key(|entry| {
            let edge = if entry[0] == 0 {
                256
            } else {
                u32::from(entry[0])
            };
            (
                edge.abs_diff(desired),
                std::cmp::Reverse(u16::from_le_bytes([entry[6], entry[7]])),
            )
        })
        .context("embedded ICO has no images")?;
    let length = u32::from_le_bytes(entry[8..12].try_into()?) as usize;
    let offset = u32::from_le_bytes(entry[12..16].try_into()?) as usize;
    let end = offset
        .checked_add(length)
        .context("embedded ICO image size overflow")?;
    ensure!(
        offset >= 6 + count * 16 && length != 0,
        "invalid embedded ICO image offset"
    );
    bytes
        .get(offset..end)
        .context("truncated embedded ICO image")
}

/// Physical monitor geometry at the notification icon. GPUI's Windows DisplayId
/// is the HMONITOR value; no logical-coordinate guessing is needed across DPI.
pub(super) struct PopupMonitor {
    pub id: u64,
    pub point: [i32; 2],
    pub bounds: [i32; 4],
    pub work: [i32; 4],
}

pub(super) fn popup_monitor(x: i32, y: i32) -> Result<PopupMonitor> {
    let mut point = POINT { x, y };
    unsafe {
        if x == -1 && y == -1 {
            GetCursorPos(&mut point).context("locate keyboard tray anchor")?;
        }
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        ensure!(
            GetMonitorInfoW(monitor, &mut info).as_bool(),
            "cannot locate tray monitor"
        );
        Ok(PopupMonitor {
            id: monitor.0 as usize as u64,
            point: [point.x, point.y],
            bounds: [
                info.rcMonitor.left,
                info.rcMonitor.top,
                info.rcMonitor.right,
                info.rcMonitor.bottom,
            ],
            work: [
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            ],
        })
    }
}

/// Read-only native truth: GPUI receives WM_ACTIVATE through a queued executor
/// task, so its cached active flag may still describe an earlier transition.
/// Neither query dispatches messages or changes focus; safe inside an App read.
pub(super) fn popup_is_foreground(hwnd: isize) -> bool {
    let hwnd = HWND(hwnd as _);
    unsafe { IsWindow(Some(hwnd)).as_bool() && GetForegroundWindow() == hwnd }
}

/// Apply the shared borderless, layered popup styles and set its z-order.
/// Call on the owning window thread after releasing every GPUI borrow.
pub(crate) fn configure_borderless_popup(
    hwnd: isize,
    bounds: Option<[i32; 4]>,
    topmost: bool,
) -> Result<()> {
    let hwnd = HWND(hwnd as _);
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let next = (style & !(WS_CAPTION.0 as isize)) | WS_POPUP.0 as isize;
        if style != next {
            SetLastError(ERROR_SUCCESS);
            let previous = SetWindowLongPtrW(hwnd, GWL_STYLE, next);
            ensure!(
                previous != 0 || GetLastError() == ERROR_SUCCESS,
                "cannot set popup style"
            );
        }

        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (style | WS_EX_TOOLWINDOW.0 as isize | WS_EX_LAYERED.0 as isize)
            & !(WS_EX_APPWINDOW.0 as isize);
        if style != next {
            SetLastError(ERROR_SUCCESS);
            let previous = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            ensure!(
                previous != 0 || GetLastError() == ERROR_SUCCESS,
                "cannot set popup extended style"
            );
        }

        SetLayeredWindowAttributes(
            hwnd,
            windows::Win32::Foundation::COLORREF(0),
            255,
            LWA_ALPHA,
        )?;

        let no_border = 0xfffffffeu32;
        let no_corners = 1u32;
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            hwnd.0,
            34,
            (&no_border as *const u32).cast(),
            4,
        );
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            hwnd.0,
            33,
            (&no_corners as *const u32).cast(),
            4,
        );

        let insert_after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let (x, y, width, height, flags) = match bounds {
            Some(rect) => {
                let width = rect[2] - rect[0];
                let height = rect[3] - rect[1];
                ensure!(width > 0 && height > 0, "invalid popup bounds");
                (
                    rect[0],
                    rect[1],
                    width,
                    height,
                    SWP_FRAMECHANGED | SWP_NOACTIVATE,
                )
            }
            None => (
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            ),
        };
        SetWindowPos(hwnd, Some(insert_after), x, y, width, height, flags)?;
    }
    Ok(())
}

/// Configure and show only the popup HWND. Must run on the foreground executor
/// after releasing every App/Window borrow; these calls dispatch synchronously.
pub(super) fn show_popup(hwnd: isize, rect: [i32; 4]) -> Result<()> {
    let hwnd = HWND(hwnd as _);
    unsafe {
        ensure!(IsWindow(Some(hwnd)).as_bool(), "tray popup was destroyed");
        ensure!(
            GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId(),
            "popup belongs to another thread"
        );
        configure_borderless_popup(hwnd.0 as isize, Some(rect), true)?;
        // Check residual non-client space after applying the popup style.
        let mut outer = windows::Win32::Foundation::RECT::default();
        let mut client = windows::Win32::Foundation::RECT::default();
        GetWindowRect(hwnd, &mut outer)?;
        GetClientRect(hwnd, &mut client)?;
        let dx = outer.right - outer.left - (client.right - client.left);
        let dy = outer.bottom - outer.top - (client.bottom - client.top);
        if dx != 0 || dy != 0 {
            let width = rect[2] - rect[0];
            let height = rect[3] - rect[1];
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                width + dx,
                height + dy,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
        }
        // ShowWindow returns the previous visibility state, not a status.
        let _previous_visibility = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        ensure!(
            SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() == hwnd,
            "Windows denied tray popup activation"
        );
        ensure!(
            GetForegroundWindow() == hwnd,
            "Windows denied tray popup activation"
        );
        ensure!(
            IsWindowVisible(hwnd).as_bool(),
            "tray popup did not become visible"
        );
    }
    Ok(())
}

pub(super) fn dark_menu_icons() -> bool {
    let mut light = 1u32;
    let mut size = size_of::<u32>() as u32;
    // Read the OS app theme on demand, like Electron nativeTheme; no polling or
    // registry watcher is needed because every popup is rebuilt from a snapshot.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut light as *mut u32).cast()),
            Some(&mut size),
        )
    };
    result == ERROR_SUCCESS && light == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copydata_routes_only_bounded_orpheus_uris() {
        let uri = "orpheus://eyJ0eXBlIjoic29uZyIsImlkIjoiNDIiLCJjbWQiOiJwbGF5In0";
        let utf16 = uri.encode_utf16().chain([0]).collect::<Vec<_>>();
        let packet = super::super::instance::CopyDataStruct {
            dw_data: super::super::instance::ORPHEUS_COPYDATA_TAG,
            cb_data: (utf16.len() * size_of::<u16>()) as u32,
            lp_data: utf16.as_ptr().cast(),
        };
        assert_eq!(
            unsafe {
                super::decode_orpheus_copydata(LPARAM(
                    (&packet as *const super::super::instance::CopyDataStruct) as isize,
                ))
            },
            Some(Some(crate::orpheus_protocol::Intent::PlaySong(42)))
        );

        let unknown = "orpheus://eyJ0eXBlIjoic29uZyIsImlkIjoiNDIiLCJjbWQiOiJwYXVzZSJ9";
        let utf16 = unknown.encode_utf16().chain([0]).collect::<Vec<_>>();
        let packet = super::super::instance::CopyDataStruct {
            dw_data: super::super::instance::ORPHEUS_COPYDATA_TAG,
            cb_data: (utf16.len() * size_of::<u16>()) as u32,
            lp_data: utf16.as_ptr().cast(),
        };
        assert_eq!(
            unsafe {
                super::decode_orpheus_copydata(LPARAM(
                    (&packet as *const super::super::instance::CopyDataStruct) as isize,
                ))
            },
            Some(None)
        );
        let mut malformed = packet;
        malformed.dw_data = 0;
        assert_eq!(
            unsafe {
                super::decode_orpheus_copydata(LPARAM(
                    (&malformed as *const super::super::instance::CopyDataStruct) as isize,
                ))
            },
            None
        );
    }

    #[test]
    fn theme_parameter_ignores_other_system_settings() {
        assert!(!unsafe { super::theme_setting(0) });
        for (name, expected) in [
            ("ImmersiveColorSet", true),
            ("", false),
            ("Environment", false),
            ("ImmersiveColorSetExtra", false),
            ("Immersive", false),
        ] {
            let parameter: Vec<u16> = name.encode_utf16().chain([0]).collect();
            assert_eq!(
                unsafe { super::theme_setting(parameter.as_ptr() as isize) },
                expected
            );
        }
    }

    #[test]
    #[ignore = "requires Windows DWM; uses a hidden owned HWND without activation"]
    fn iconic_messages_submit_cached_cover_bitmaps_to_dwm() {
        use windows::core::w;

        struct HiddenWindow(HWND);
        impl Drop for HiddenWindow {
            fn drop(&mut self) {
                // SAFETY: this test owns the hidden HWND and destroys it once in Drop.
                if let Err(error) = unsafe { DestroyWindow(self.0) } {
                    log::warn!("Could not destroy the hidden test window: {error}");
                }
            }
        }

        let window = HiddenWindow(unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("Sumi DWM preview contract"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                200,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        });
        let (sender, _) = async_channel::bounded(1);
        let mut cache = super::super::taskbar_preview::Cache::default();
        cache
            .set_image(Some(image::RgbaImage::from_pixel(
                64,
                32,
                image::Rgba([32, 160, 80, 255]),
            )))
            .unwrap();
        let state = Box::new(CallbackState {
            sender,
            wake_message: 0xc001,
            tray_message: 0xc002,
            taskbar_created: 0xc003,
            taskbar_button_created: 0xc004,
            attached: Cell::new(true),
            owned_by_host: Cell::new(true),
            hotkey_generation: Cell::new(0),
            cover_preview: RefCell::new(cache),
        });
        let pointer = (&*state as *const CallbackState) as usize;
        super::super::taskbar_preview::set_window_preview(window.0.0.cast(), true).unwrap();
        let thumb = unsafe {
            subclass_proc(
                window.0,
                super::super::taskbar_preview::WM_DWMSENDICONICTHUMBNAIL,
                WPARAM(0),
                LPARAM((120isize << 16) | 80),
                SUBCLASS_ID,
                pointer,
            )
        };
        let preview = unsafe {
            subclass_proc(
                window.0,
                super::super::taskbar_preview::WM_DWMSENDICONICLIVEPREVIEWBITMAP,
                WPARAM(0),
                LPARAM(0),
                SUBCLASS_ID,
                pointer,
            )
        };
        assert_eq!(
            state.cover_preview.borrow().cached_thumbnail_size(),
            Some((120, 80))
        );
        assert!(super::super::taskbar_preview::send_iconic_message(
            window.0.0.cast(),
            super::super::taskbar_preview::WM_DWMSENDICONICTHUMBNAIL,
            (120isize << 16) | 80,
            &state.cover_preview,
        ));
        assert!(super::super::taskbar_preview::send_iconic_message(
            window.0.0.cast(),
            super::super::taskbar_preview::WM_DWMSENDICONICLIVEPREVIEWBITMAP,
            0,
            &state.cover_preview,
        ));
        assert_eq!(thumb.0, 0);
        assert_eq!(preview.0, 0);
        super::super::taskbar_preview::set_window_preview(window.0.0.cast(), false).unwrap();
    }

    #[test]
    fn embedded_icon_directory_selects_a_bounded_image() {
        let icons = [
            include_bytes!("../../assets/tray/sumi-light.ico").as_slice(),
            include_bytes!("../../assets/tray/sumi-dark.ico").as_slice(),
        ];
        for bytes in icons {
            for edge in [16, 20, 24, 32, 48, 256] {
                assert!(!ico_resource(bytes, edge).unwrap().is_empty());
            }
        }
        assert!(ico_resource(&icons[0][..12], 16).is_err());
        assert!(ico_resource(&[0, 0, 1, 0, 0, 0], 16).is_err());
    }

    #[test]
    fn callback_decodes_tray_anchor_and_restart_without_native_mutation() {
        let (sender, receiver) = async_channel::unbounded();
        let state = Box::new(CallbackState {
            sender,
            wake_message: 0xc001,
            tray_message: 0xc002,
            taskbar_created: 0xc003,
            taskbar_button_created: 0xc004,
            attached: Cell::new(true),
            owned_by_host: Cell::new(true),
            hotkey_generation: Cell::new(0),
            cover_preview: RefCell::new(super::super::taskbar_preview::Cache::default()),
        });
        let pointer = (&*state as *const CallbackState) as usize;
        let anchor = u32::from((-1200i16) as u16) | (450u32 << 16);
        unsafe {
            subclass_proc(
                HWND::default(),
                state.tray_message,
                WPARAM(anchor as usize),
                LPARAM(((TRAY_ID << 16) | WM_CONTEXTMENU) as isize),
                SUBCLASS_ID,
                pointer,
            );
            subclass_proc(
                HWND::default(),
                state.taskbar_created,
                WPARAM(0),
                LPARAM(0),
                SUBCLASS_ID,
                pointer,
            );
        }
        assert!(matches!(
            receiver.try_recv().unwrap(),
            super::super::Message::Native(Event::Menu { x: -1200, y: 450 })
        ));
        assert!(matches!(
            receiver.try_recv().unwrap(),
            super::super::Message::Native(Event::TaskbarCreated)
        ));
        let command = ((THBN_CLICKED as usize) << 16) | 0x5201;
        unsafe {
            subclass_proc(
                HWND::default(),
                state.taskbar_button_created,
                WPARAM(0),
                LPARAM(0),
                SUBCLASS_ID,
                pointer,
            );
            subclass_proc(
                HWND::default(),
                WM_COMMAND,
                WPARAM(command),
                LPARAM(0),
                SUBCLASS_ID,
                pointer,
            );
        }
        assert!(matches!(
            receiver.try_recv().unwrap(),
            super::super::Message::Native(Event::TaskbarButtonCreated)
        ));
        assert!(matches!(
            receiver.try_recv().unwrap(),
            super::super::Message::Native(Event::TaskbarClick(value)) if value == command
        ));
    }

    #[test]
    fn callback_acknowledges_only_admitted_wake_events() {
        let (sender, receiver) = async_channel::bounded(1);
        let state = Box::new(CallbackState {
            sender,
            wake_message: 0xc001,
            tray_message: 0xc002,
            taskbar_created: 0xc003,
            taskbar_button_created: 0xc004,
            attached: Cell::new(true),
            owned_by_host: Cell::new(true),
            hotkey_generation: Cell::new(0),
            cover_preview: RefCell::new(super::super::taskbar_preview::Cache::default()),
        });
        let pointer = (&*state as *const CallbackState) as usize;
        let call = || unsafe {
            subclass_proc(
                HWND::default(),
                0xc001,
                WPARAM(0),
                LPARAM(0),
                SUBCLASS_ID,
                pointer,
            )
        };
        assert_eq!(call().0, 1);
        assert_eq!(call().0, 0);
        assert!(matches!(
            receiver.try_recv().unwrap(),
            super::super::Message::Native(Event::Show)
        ));
        drop(receiver);
        assert_eq!(call().0, 0);
    }
}

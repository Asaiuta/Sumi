use gpui_kit::*;
use std::path::PathBuf;
use sumi_application::{TrackId, application::AppServices};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Local(PathBuf),
    Downloaded(TrackId),
}

struct Owner(Entity<State>);
impl Global for Owner {}

struct State {
    work: Option<Task<()>>,
}

/// Resolve and validate the source off-thread, then transfer the file reference
/// to the native clipboard from the UI thread. A newer request supersedes the
/// pending one so only one operation owns clipboard state at a time.
pub(crate) fn copy(source: Source, services: AppServices, cx: &mut App) {
    #[cfg(windows)]
    {
        let owner = if let Some(owner) = cx.try_global::<Owner>() {
            owner.0.clone()
        } else {
            let entity = cx.new(|_| State { work: None });
            cx.set_global(Owner(entity.clone()));
            entity
        };

        let work = cx.background_executor().spawn(async move {
            match source {
                Source::Local(path) => {
                    let metadata =
                        std::fs::metadata(&path).map_err(|error| crate::i18n::error(&error))?;
                    if !metadata.is_file() {
                        return Err(crate::i18n::Message::Key("player.file_not_available"));
                    }
                    Ok(path)
                }
                Source::Downloaded(track) => {
                    let ticket = services
                        .downloads()
                        .downloaded_file(track)
                        .map_err(|error| crate::i18n::error(&error))?;
                    ticket
                        .result()
                        .await
                        .map_err(|error| crate::i18n::error(&error))?
                        .ok_or(crate::i18n::Message::Key("player.file_not_available"))
                }
            }
        });

        owner.update(cx, |state, cx| {
            state.work = Some(cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |state, cx| {
                    state.work = None;
                    let result = result.and_then(|path| {
                        native::copy(&path).map_err(|error| crate::i18n::error(&error))
                    });
                    if let Err(error) = result {
                        crate::feedback::show(error, true, cx);
                    }
                });
            }));
        });
    }

    #[cfg(not(windows))]
    let _ = (source, services, cx);
}

#[cfg(windows)]
mod native {
    use std::{io, os::windows::ffi::OsStrExt, path::Path, ptr::copy_nonoverlapping};
    use windows_sys::Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_HDROP,
        },
        UI::{Shell::DROPFILES, WindowsAndMessaging::GetForegroundWindow},
    };

    struct GlobalBuffer(HGLOBAL);

    impl Drop for GlobalBuffer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: This buffer owns the movable allocation until SetClipboardData accepts it.
                unsafe {
                    GlobalFree(self.0);
                }
            }
        }
    }

    struct ClipboardGuard;

    impl ClipboardGuard {
        fn open(owner: windows_sys::Win32::Foundation::HWND) -> io::Result<Self> {
            // SAFETY: The active window is a valid clipboard owner on this UI thread.
            let opened = unsafe { OpenClipboard(owner) };
            if opened == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self)
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: ClipboardGuard is created only after OpenClipboard succeeds.
            unsafe {
                CloseClipboard();
            }
        }
    }

    fn payload(path: &Path) -> Vec<u8> {
        let wide = path
            .as_os_str()
            .encode_wide()
            .chain([0, 0])
            .collect::<Vec<_>>();
        let header_size = std::mem::size_of::<DROPFILES>() as u32;
        let mut bytes = Vec::with_capacity(header_size as usize + wide.len() * 2);
        bytes.extend_from_slice(&header_size.to_le_bytes());
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&0_i32.to_le_bytes());
        bytes.extend_from_slice(&1_i32.to_le_bytes());
        for unit in wide {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    pub(super) fn copy(path: &Path) -> io::Result<()> {
        let bytes = payload(path);
        // SAFETY: The allocation is movable global memory and is released unless the clipboard takes ownership.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let buffer = GlobalBuffer(handle);
        // SAFETY: The handle is a live allocation returned by GlobalAlloc and is not locked elsewhere.
        let destination = unsafe { GlobalLock(handle) };
        if destination.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Both buffers are valid for bytes.len() bytes and do not overlap.
        unsafe {
            copy_nonoverlapping(bytes.as_ptr(), destination.cast(), bytes.len());
            GlobalUnlock(handle);
        }

        // SAFETY: Called from the GPUI UI thread that owns the active native window.
        let owner = unsafe { GetForegroundWindow() };
        if owner.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "No active window can own the clipboard",
            ));
        }
        let _clipboard = ClipboardGuard::open(owner)?;
        // SAFETY: The guard owns the opened clipboard for these clipboard API calls.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: The buffer remains allocated and contains a valid DROPFILES payload.
        let transferred = unsafe { SetClipboardData(CF_HDROP as u32, handle as HANDLE) };
        if transferred.is_null() {
            return Err(io::Error::last_os_error());
        }
        std::mem::forget(buffer);
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::payload;
        use std::{os::windows::ffi::OsStrExt, path::Path};

        #[test]
        fn file_clipboard_payload_is_wide_and_double_terminated() {
            let path = Path::new(r"C:\Music\歌曲.flac");
            let bytes = payload(path);
            let header_size = std::mem::size_of::<windows_sys::Win32::UI::Shell::DROPFILES>();
            let offset = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
            let wide_bytes = &bytes[offset..];
            let expected_path = path
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();

            assert_eq!(offset, header_size);
            assert_eq!(&bytes[4..12], &[0; 8]);
            assert_eq!(i32::from_le_bytes(bytes[12..16].try_into().unwrap()), 0);
            assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);
            assert_eq!(wide_bytes.last_chunk::<2>(), Some(&[0, 0]));
            assert_eq!(&wide_bytes[..expected_path.len()], expected_path);
        }
    }
}

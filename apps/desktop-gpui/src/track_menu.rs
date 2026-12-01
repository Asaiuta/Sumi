use crate::assets::Icon;
use crate::menu::{Menu, MenuItem};
use gpui_kit::*;
use std::rc::Rc;
use sumi_application::TrackId;

type ActionHandler = Rc<dyn Fn(Action, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    AddToPlaylist,
    Comments,
    CopyFile,
    CopyTitle,
    CopyId,
    SearchSame,
    Share,
    OpenLocation,
    CopyPath,
    DeleteFile,
}

#[derive(Clone)]
pub(crate) struct Context {
    pub title: String,
    pub track_id: Option<TrackId>,
    pub can_add: bool,
    pub player_actions: bool,
    pub local_actions: bool,
    pub local_path: Option<String>,
    pub media_id: Option<String>,
    pub copy_label: &'static str,
}

pub(crate) fn build(
    menu: Menu,
    context: Context,
    handler: impl Fn(Action, &mut Window, &mut App) + 'static,
) -> Menu {
    let sections = Sections::new(&context, handler);
    let menu = sections.append_primary(menu);
    sections.append_more(menu)
}

/// Shared actions are built once. Lists can place collection mutations between
/// primary file actions and the trailing information submenu.
pub(crate) struct Sections {
    primary: Vec<(Action, MenuItem)>,
    more: Option<MenuItem>,
}

impl Sections {
    pub(crate) fn new(
        context: &Context,
        handler: impl Fn(Action, &mut Window, &mut App) + 'static,
    ) -> Self {
        let handler: ActionHandler = Rc::new(handler);
        let mut primary = Vec::new();
        let mut more = Menu::default();
        let mut has_more = false;
        for action in available_actions(context) {
            let (label, icon) = action_label(action, context);
            let item = menu_item(label, icon, action, &handler);
            if matches!(action, Action::CopyTitle | Action::CopyId | Action::Share) {
                more = more.item(item);
                has_more = true;
            } else {
                primary.push((action, item));
            }
        }
        Self {
            primary,
            more: has_more.then(|| {
                MenuItem::new(crate::tr!("assets.more_77"))
                    .icon(Icon::MoreHorizontal)
                    .submenu(more)
            }),
        }
    }

    pub(crate) fn take(&mut self, action: Action) -> Option<MenuItem> {
        let index = self.primary.iter().position(|(kind, _)| *kind == action)?;
        Some(self.primary.remove(index).1)
    }

    pub(crate) fn append_primary(&self, mut menu: Menu) -> Menu {
        for (action, item) in &self.primary {
            if *action == Action::SearchSame && context_has_files(&self.primary) {
                menu = menu.separator();
            }
            menu = menu.item(item.clone());
        }
        menu
    }

    pub(crate) fn append_more(self, menu: Menu) -> Menu {
        match self.more {
            Some(item) => menu.item(item),
            None => menu,
        }
    }
}

fn context_has_files(items: &[(Action, MenuItem)]) -> bool {
    items
        .iter()
        .any(|(action, _)| matches!(action, Action::OpenLocation | Action::DeleteFile))
}

fn action_label(action: Action, context: &Context) -> (&'static str, Icon) {
    match action {
        Action::AddToPlaylist => (crate::tr!("assets.add_to_playlist"), Icon::ListPlus),
        Action::Comments => (crate::tr!("player.song_comments"), Icon::MessageCircle),
        Action::CopyFile => (crate::tr!("player.copy_song_file"), Icon::Copy),
        Action::CopyTitle => (context.copy_label, Icon::Copy),
        Action::CopyId => (crate::tr!("player.copy_song_id"), Icon::Copy),
        Action::SearchSame => (crate::tr!("player.search_by_name"), Icon::Search),
        Action::Share => (crate::tr!("player.share_song_link"), Icon::Copy),
        Action::OpenLocation => (crate::tr!("player.open_location"), Icon::FolderOpen),
        Action::CopyPath => (crate::tr!("player.copy_file_path"), Icon::Copy),
        Action::DeleteFile => (crate::tr!("assets.delete_file"), Icon::Trash),
    }
}

fn menu_item(label: &'static str, icon: Icon, action: Action, handler: &ActionHandler) -> MenuItem {
    let handler = handler.clone();
    MenuItem::new(label)
        .icon(icon)
        .on_click(move |_, window, cx| handler(action, window, cx))
}

pub(crate) fn available_actions(context: &Context) -> Vec<Action> {
    let mut actions = Vec::with_capacity(10);
    if context.can_add {
        actions.push(Action::AddToPlaylist);
    }
    if context.local_actions && context.local_path.is_some() {
        actions.push(Action::OpenLocation);
        if cfg!(windows) {
            actions.push(Action::CopyFile);
        }
        actions.push(Action::CopyPath);
        if context.media_id.is_some() {
            actions.push(Action::DeleteFile);
        }
    }
    if context.player_actions && !context.title.trim().is_empty() {
        actions.extend([Action::SearchSame, Action::Comments]);
    }
    if !context.title.trim().is_empty() {
        actions.push(Action::CopyTitle);
    }
    if context.track_id.is_some() {
        actions.push(Action::CopyId);
    }
    if matches!(context.track_id, Some(TrackId::Ncm(_))) {
        actions.push(Action::Share);
    }
    actions
}

pub(crate) fn clipboard_value(
    action: Action,
    title: &str,
    track_id: Option<TrackId>,
) -> Option<String> {
    match action {
        Action::CopyTitle => Some(title.to_owned()),
        Action::CopyId => track_id.map(|id| id.to_string()),
        Action::Share => track_id
            .and_then(TrackId::ncm)
            .map(crate::online_playback::ncm_share_url),
        _ => None,
    }
}

pub(crate) fn copy_file_to_clipboard(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    return windows_file_clipboard::copy(path);

    #[cfg(not(windows))]
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Copying files to the clipboard is not supported on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::{Action, Context, available_actions};
    use sumi_application::TrackId;

    #[test]
    fn local_and_online_tracks_expose_only_supported_actions() {
        let local = available_actions(&Context {
            title: "Local".into(),
            track_id: None,
            can_add: true,
            player_actions: true,
            local_actions: false,
            local_path: None,
            media_id: None,
            copy_label: "复制歌曲名称",
        });
        assert_eq!(
            local,
            [
                Action::AddToPlaylist,
                Action::SearchSame,
                Action::Comments,
                Action::CopyTitle,
            ]
        );

        let online = available_actions(&Context {
            title: "Online".into(),
            track_id: Some(TrackId::Ncm(42)),
            can_add: true,
            player_actions: true,
            local_actions: false,
            local_path: None,
            media_id: None,
            copy_label: "复制歌曲名称",
        });
        assert!(online.contains(&Action::CopyId));
        assert!(online.contains(&Action::Share));
    }

    #[test]
    fn local_file_actions_require_a_real_path_and_media_identity() {
        let local = available_actions(&Context {
            title: "Local".into(),
            track_id: None,
            can_add: true,
            player_actions: true,
            local_actions: true,
            local_path: Some("C:/Music/local.flac".into()),
            media_id: Some("media-1".into()),
            copy_label: "复制歌曲名称",
        });

        let mut expected = vec![Action::AddToPlaylist, Action::OpenLocation];
        if cfg!(windows) {
            expected.push(Action::CopyFile);
        }
        expected.extend([
            Action::CopyPath,
            Action::DeleteFile,
            Action::SearchSame,
            Action::Comments,
            Action::CopyTitle,
        ]);
        assert_eq!(local, expected);
    }

    #[test]
    fn empty_title_does_not_expose_noop_player_actions() {
        let actions = available_actions(&Context {
            title: "  ".into(),
            track_id: None,
            can_add: false,
            player_actions: true,
            local_actions: true,
            local_path: None,
            media_id: None,
            copy_label: "复制歌曲名称",
        });

        assert!(actions.is_empty());
    }

    #[test]
    fn clipboard_values_use_canonical_ids_and_provider_specific_share_links() {
        assert_eq!(
            super::clipboard_value(Action::CopyId, "Song", Some(TrackId::Ncm(42))),
            Some("ncm:42".into())
        );
        assert_eq!(
            super::clipboard_value(
                Action::CopyId,
                "Song",
                Some("qq:001qvvgF38HVc4".parse().unwrap())
            ),
            Some("qq:001qvvgF38HVc4".into())
        );
        assert_eq!(
            super::clipboard_value(Action::Share, "Song", Some(TrackId::Ncm(42))),
            Some("https://music.163.com/song?id=42".into())
        );
        assert_eq!(
            super::clipboard_value(
                Action::Share,
                "Song",
                Some("qq:001qvvgF38HVc4".parse().unwrap())
            ),
            None
        );
    }

    #[test]
    fn local_file_without_library_identity_can_be_copied_but_not_deleted() {
        let actions = available_actions(&Context {
            title: "Cached".into(),
            track_id: Some(TrackId::Ncm(42)),
            can_add: true,
            player_actions: true,
            local_actions: true,
            local_path: Some("C:/Cache/42.flac".into()),
            media_id: None,
            copy_label: "复制歌曲名称",
        });

        assert_eq!(actions.contains(&Action::CopyFile), cfg!(windows));
        assert!(!actions.contains(&Action::DeleteFile));
    }
}

#[cfg(windows)]
mod windows_file_clipboard {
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
        if !std::fs::metadata(path)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The selected path is not a file",
            ));
        }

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

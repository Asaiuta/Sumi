//! RAII RegisterHotKey ownership. Called only by the native foreground owner.
use super::{Config, Failure};
use crate::shortcuts::{Action, Binding};
use std::collections::BTreeMap;
use windows::Win32::{
    Foundation::HWND,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const FIRST_ID: i32 = 0x5100;
const PROBE_ID: i32 = FIRST_ID + Action::ALL.len() as i32;

fn action_id(action: Action) -> i32 {
    let index = Action::ALL
        .iter()
        .position(|candidate| *candidate == action)
        .expect("every shortcut action must have a native hotkey ID");
    FIRST_ID + index as i32
}

pub fn event_action(id: usize) -> Option<Action> {
    id.checked_sub(FIRST_ID as usize)
        .and_then(|index| Action::ALL.get(index))
        .copied()
}
pub fn virtual_key(key: &str) -> Option<u32> {
    if key.len() == 1 {
        let byte = key.as_bytes()[0];
        if byte.is_ascii_alphanumeric() {
            return Some(byte.to_ascii_uppercase() as u32);
        }
    }
    if let Some(number) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&number)
    {
        return Some(0x70 + number - 1);
    }
    Some(match key {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" => 0x0d,
        "escape" => 0x1b,
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "insert" => 0x2d,
        "delete" => 0x2e,
        ";" => 0xba,
        "=" => 0xbb,
        "," => 0xbc,
        "-" => 0xbd,
        "." => 0xbe,
        "/" => 0xbf,
        "`" => 0xc0,
        "[" => 0xdb,
        "\\" => 0xdc,
        "]" => 0xdd,
        "'" => 0xde,
        _ => return None,
    })
}
fn combination(binding: &Binding) -> Option<(u32, u32)> {
    if !binding.global_valid() {
        return None;
    }
    let modifiers = binding.modifiers();
    let bits = u32::from(modifiers.alt)
        | u32::from(modifiers.control) << 1
        | u32::from(modifiers.shift) << 2
        | u32::from(modifiers.platform) << 3;
    Some((bits, virtual_key(binding.key())?))
}
fn register(hwnd: HWND, id: i32, binding: &Binding, repeats: bool) -> Result<(), Failure> {
    let (bits, key) = combination(binding).ok_or(Failure::Invalid)?;
    let modifiers = HOT_KEY_MODIFIERS(bits)
        | if repeats {
            HOT_KEY_MODIFIERS(0)
        } else {
            MOD_NOREPEAT
        };
    // SAFETY: the foreground owner validates its HWND and thread before calling.
    unsafe { RegisterHotKey(Some(hwnd), id, modifiers, key) }.map_err(|error| {
        if error.code().0 as u32 == 0x80070581 {
            Failure::Occupied
        } else {
            Failure::Invalid
        }
    })
}

pub struct Registry {
    hwnd: HWND,
    active: BTreeMap<Action, Binding>,
}
impl Registry {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            active: BTreeMap::new(),
        }
    }
    pub fn clear(&mut self) {
        for action in self.active.keys() {
            if let Err(error) = unsafe { UnregisterHotKey(Some(self.hwnd), action_id(*action)) } {
                log::warn!("Cannot unregister shortcut {action:?}: {error}");
            }
        }
        self.active.clear();
        // UnregisterHotKey leaves already posted messages in the queue. Retire
        // them before reusing the action IDs, including off/on of the same key.
        let mut message = MSG::default();
        unsafe {
            while PeekMessageW(
                &mut message,
                Some(self.hwnd),
                WM_HOTKEY,
                WM_HOTKEY,
                PM_REMOVE,
            )
            .as_bool()
            {}
        }
    }
    pub fn sync(&mut self, config: &Config) -> BTreeMap<Action, Failure> {
        self.clear();
        let mut conflicts = BTreeMap::new();
        if config.enabled {
            for (&action, binding) in &config.bindings {
                match register(self.hwnd, action_id(action), binding, action.repeats()) {
                    Ok(()) => {
                        self.active.insert(action, binding.clone());
                    }
                    Err(error) => {
                        conflicts.insert(action, error);
                    }
                }
            }
        }
        conflicts
    }
    pub fn active(&self) -> BTreeMap<Action, Binding> {
        self.active.clone()
    }
    pub fn probe(&self, binding: &Binding) -> Result<(), Failure> {
        if self
            .active
            .values()
            .any(|registered| combination(registered) == combination(binding))
        {
            return Ok(());
        }
        register(self.hwnd, PROBE_ID, binding, false)?;
        unsafe { UnregisterHotKey(Some(self.hwnd), PROBE_ID) }.map_err(|error| {
            log::error!("Cannot release shortcut probe: {error}");
            Failure::Unavailable
        })
    }
}
impl Drop for Registry {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Keystroke;
    use windows::{
        Win32::Foundation::{LPARAM, WPARAM},
        core::w,
    };

    struct TestWindow(HWND);
    impl TestWindow {
        fn new() -> Self {
            Self(unsafe {
                CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    w!("Sumi hotkey contract"),
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
                .unwrap()
            })
        }
    }
    impl Drop for TestWindow {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0).unwrap() };
        }
    }

    #[test]
    #[ignore = "requires an isolated native desktop and global hotkey ownership"]
    fn native_registration_reports_conflicts_retires_events_and_releases_ownership() {
        let window = TestWindow::new();
        let other_window = TestWindow::new();
        let mut owner = Registry::new(window.0);
        let mut other = Registry::new(other_window.0);
        let binding = [
            "ctrl-alt-shift-f23",
            "ctrl-alt-shift-f24",
            "ctrl-alt-shift-f22",
        ]
        .into_iter()
        .map(|key| Binding::from_key(&Keystroke::parse(key).unwrap()).unwrap())
        .find(|key| owner.probe(key).is_ok())
        .expect("requires one available Ctrl+Alt+Shift+F22..F24 shortcut");
        let mut config = Config {
            generation: 1,
            enabled: true,
            bindings: BTreeMap::from([(Action::TogglePlay, binding.clone())]),
        };
        assert!(owner.sync(&config).is_empty());
        assert_eq!(owner.probe(&binding), Ok(()));
        assert_eq!(other.probe(&binding), Err(Failure::Occupied));
        assert_eq!(
            other.sync(&config),
            BTreeMap::from([(Action::TogglePlay, Failure::Occupied)])
        );
        assert!(other.active().is_empty());

        assert_eq!(owner.active().get(&Action::TogglePlay), Some(&binding));
        assert!(!owner.active().contains_key(&Action::Next));
        unsafe {
            PostMessageW(
                Some(window.0),
                WM_HOTKEY,
                WPARAM(FIRST_ID as usize),
                LPARAM(0),
            )
            .unwrap();
            PostMessageW(Some(window.0), WM_APP, WPARAM(17), LPARAM(0)).unwrap();
        }
        config.generation = 2;
        assert!(owner.sync(&config).is_empty());
        let mut message = MSG::default();
        assert!(
            !unsafe {
                PeekMessageW(
                    &mut message,
                    Some(window.0),
                    WM_HOTKEY,
                    WM_HOTKEY,
                    PM_REMOVE,
                )
            }
            .as_bool()
        );
        assert!(
            unsafe { PeekMessageW(&mut message, Some(window.0), WM_APP, WM_APP, PM_REMOVE) }
                .as_bool()
        );
        assert_eq!(message.wParam.0, 17);
        assert_eq!(owner.active().get(&Action::TogglePlay), Some(&binding));

        config.generation = 3;
        config.enabled = false;
        assert!(owner.sync(&config).is_empty());
        assert!(owner.active().is_empty());
        assert_eq!(other.probe(&binding), Ok(()));
        config.generation = 4;
        config.enabled = true;
        assert!(other.sync(&config).is_empty());
        assert_eq!(owner.probe(&binding), Err(Failure::Occupied));
        drop(other);
        assert_eq!(owner.probe(&binding), Ok(()));
        assert_eq!(owner.probe(&binding), Ok(()));
    }

    #[test]
    fn native_hotkey_ids_round_trip_through_the_action_table() {
        let expected = [
            Action::TogglePlay,
            Action::Previous,
            Action::Next,
            Action::SeekBack,
            Action::SeekForward,
            Action::VolumeUp,
            Action::VolumeDown,
            Action::Repeat,
            Action::Shuffle,
            Action::DesktopLyrics,
            Action::DynamicIsland,
            Action::TaskbarLyrics,
            Action::OpenPlayer,
            Action::ClosePlayer,
            Action::Queue,
            Action::Search,
            Action::Settings,
            Action::FindInPage,
        ];
        assert_eq!(Action::ALL, expected);

        let mut ids = std::collections::BTreeSet::new();
        for (index, action) in Action::ALL.into_iter().enumerate() {
            let id = action_id(action);
            assert_eq!(id, FIRST_ID + index as i32);
            assert_eq!(event_action(id as usize), Some(action));
            assert!(ids.insert(id), "native hotkey IDs must be unique");
        }
        assert_eq!(ids.len(), Action::ALL.len());
        assert_eq!(event_action((FIRST_ID - 1) as usize), None);
        assert_eq!(event_action(PROBE_ID as usize), None);
        assert_eq!(
            event_action((FIRST_ID + Action::ALL.len() as i32) as usize),
            None
        );
    }

    #[test]
    fn windows_key_table_covers_punctuation_arrows_and_function_boundaries() {
        assert_eq!(virtual_key(","), Some(0xbc));
        assert_eq!(virtual_key("left"), Some(0x25));
        assert_eq!(virtual_key("a"), Some(0x41));
        assert_eq!(virtual_key("f24"), Some(0x87));
        for key in ["f0", "f25", "é", "unknown"] {
            assert_eq!(virtual_key(key), None);
        }
        let key = Binding::from_key(&Keystroke::parse("ctrl-shift-space").unwrap()).unwrap();
        assert_eq!(combination(&key), Some((6, 32)));
        assert_eq!(event_action(FIRST_ID as usize), Some(Action::TogglePlay));
        assert_eq!(event_action(PROBE_ID as usize), None);
    }
}

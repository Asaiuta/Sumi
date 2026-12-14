//! State-only tray presentation and embedded artwork for one immutable popup snapshot.
use crate::service_adapter::state::{RepeatMode, ShuffleMode};

#[derive(Clone, Debug)]
pub struct TrayState {
    /// Empty when no track is loaded; title/like menu entries are then disabled.
    pub title: String,
    pub playing: bool,
    pub liked: bool,
    pub repeat: RepeatMode,
    pub shuffle: ShuffleMode,
    pub desktop_lyrics: bool,
    pub dynamic_island: bool,
    pub taskbar_lyrics: bool,
    pub fm: bool,
    pub heartbeat: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Show,
    TogglePlay,
    Previous,
    Next,
    SetRepeat(RepeatMode),
    SetShuffle(ShuffleMode),
    ToggleLike,
    DesktopLyrics,
    DynamicIsland,
    TaskbarLyrics,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Icon {
    Music,
    Like,
    Unlike,
    Previous,
    Play,
    Pause,
    Next,
    Shuffle,
    Sequential,
    Repeat,
    RepeatOnce,
    Lyric,
    Power,
}

impl Icon {
    pub(super) const ALL: [Self; 13] = [
        Self::Music,
        Self::Like,
        Self::Unlike,
        Self::Previous,
        Self::Play,
        Self::Pause,
        Self::Next,
        Self::Shuffle,
        Self::Sequential,
        Self::Repeat,
        Self::RepeatOnce,
        Self::Lyric,
        Self::Power,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MenuEntry {
    Separator,
    Item(MenuItem),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MenuItem {
    pub label: crate::i18n::Message,
    pub icon: Icon,
    pub enabled: bool,
    pub checked: bool,
    pub radio: bool,
    pub action: Option<MenuAction>,
    pub children: Vec<MenuEntry>,
}

fn item(label: impl Into<crate::i18n::Message>, icon: Icon, action: MenuAction) -> MenuItem {
    MenuItem {
        label: label.into(),
        icon,
        enabled: true,
        checked: false,
        radio: false,
        action: Some(action),
        children: Vec::new(),
    }
}

fn radio(label: crate::i18n::Message, icon: Icon, action: MenuAction, checked: bool) -> MenuEntry {
    MenuEntry::Item(MenuItem {
        radio: true,
        checked,
        ..item(label, icon, action)
    })
}

/// Matches the reference's 20-character tooltip/menu-title limit without
/// splitting UTF-8 or leaving a dangling UTF-16 surrogate.
pub(super) fn display_title(title: &str) -> String {
    if title.is_empty() {
        return "Sumi".into();
    }
    let mut chars = title.chars();
    let mut result: String = chars.by_ref().take(20).collect();
    if chars.next().is_some() {
        result.push_str("...");
    }
    result
}

pub(super) fn menu_model(state: &TrayState) -> Vec<MenuEntry> {
    use MenuEntry::{Item, Separator};
    let has_track = !state.title.is_empty();
    let title = MenuItem {
        enabled: has_track,
        ..item(display_title(&state.title), Icon::Music, MenuAction::Show)
    };
    let like = MenuItem {
        enabled: has_track,
        ..item(
            if state.liked {
                crate::tm!("platform.remove_from_liked_tracks")
            } else {
                crate::tm!("platform.add_to_liked_tracks")
            },
            if state.liked {
                Icon::Like
            } else {
                Icon::Unlike
            },
            MenuAction::ToggleLike,
        )
    };
    let (shuffle_label, shuffle_icon) = match state.shuffle {
        ShuffleMode::Off => (crate::tm!("platform.shuffle_off"), Icon::Sequential),
        ShuffleMode::On => (crate::tm!("platform.shuffle_on"), Icon::Shuffle),
    };
    let shuffle = MenuItem {
        enabled: !state.fm && !state.heartbeat,
        action: None,
        children: vec![
            radio(
                crate::tm!("platform.shuffle_on"),
                Icon::Shuffle,
                MenuAction::SetShuffle(ShuffleMode::On),
                state.shuffle == ShuffleMode::On,
            ),
            radio(
                crate::tm!("platform.shuffle_off"),
                Icon::Sequential,
                MenuAction::SetShuffle(ShuffleMode::Off),
                state.shuffle == ShuffleMode::Off,
            ),
        ],
        ..item(shuffle_label, shuffle_icon, MenuAction::Show)
    };
    let repeat_icon = match state.repeat {
        RepeatMode::Off => Icon::Sequential,
        RepeatMode::One => Icon::RepeatOnce,
        RepeatMode::All => Icon::Repeat,
    };
    let repeat = MenuItem {
        enabled: !state.fm,
        action: None,
        children: vec![
            radio(
                crate::tm!("assets.repeat_all"),
                Icon::Repeat,
                MenuAction::SetRepeat(RepeatMode::All),
                state.repeat == RepeatMode::All,
            ),
            radio(
                crate::tm!("assets.repeat_one"),
                Icon::RepeatOnce,
                MenuAction::SetRepeat(RepeatMode::One),
                state.repeat == RepeatMode::One,
            ),
            radio(
                crate::tm!("assets.repeat_off"),
                Icon::Sequential,
                MenuAction::SetRepeat(RepeatMode::Off),
                state.repeat == RepeatMode::Off,
            ),
        ],
        ..item(
            crate::i18n::Message::Key(crate::player::repeat_label_key(state.repeat)),
            repeat_icon,
            MenuAction::Show,
        )
    };
    vec![
        Item(title),
        Item(like),
        Separator,
        Item(MenuItem {
            enabled: !state.fm,
            ..item(
                crate::tm!("platform.previous_track"),
                Icon::Previous,
                MenuAction::Previous,
            )
        }),
        Item(item(
            if state.playing {
                crate::tm!("assets.pause")
            } else {
                crate::tm!("assets.play")
            },
            if state.playing {
                Icon::Pause
            } else {
                Icon::Play
            },
            MenuAction::TogglePlay,
        )),
        Item(item(
            crate::tm!("platform.next_track"),
            Icon::Next,
            MenuAction::Next,
        )),
        Separator,
        Item(shuffle),
        Item(repeat),
        Separator,
        Item(item(
            if state.desktop_lyrics {
                crate::tm!("platform.close_desktop_lyrics")
            } else {
                crate::tm!("platform.enable_desktop_lyric")
            },
            Icon::Lyric,
            MenuAction::DesktopLyrics,
        )),
        Item(item(
            if state.dynamic_island {
                crate::tm!("platform.close_dynamic_island")
            } else {
                crate::tm!("platform.enable_dynamic_island")
            },
            Icon::Lyric,
            MenuAction::DynamicIsland,
        )),
        #[cfg(windows)]
        Item(item(
            if state.taskbar_lyrics {
                crate::tm!("platform.close_taskbar_lyrics")
            } else {
                crate::tm!("platform.enable_taskbar_lyrics")
            },
            Icon::Lyric,
            MenuAction::TaskbarLyrics,
        )),
        Separator,
        Item(item(
            crate::tm!("batch_toolbar.exit"),
            Icon::Power,
            MenuAction::Quit,
        )),
    ]
}

pub(super) fn icon_bytes(icon: Icon, dark: bool) -> &'static [u8] {
    macro_rules! asset {
        ($name:literal) => {
            if dark {
                include_bytes!(concat!("../../assets/tray/", $name, "-dark.png"))
            } else {
                include_bytes!(concat!("../../assets/tray/", $name, "-light.png"))
            }
        };
    }
    match icon {
        Icon::Music => asset!("music"),
        Icon::Like => asset!("like"),
        Icon::Unlike => asset!("unlike"),
        Icon::Previous => asset!("prev"),
        Icon::Play => asset!("play"),
        Icon::Pause => asset!("pause"),
        Icon::Next => asset!("next"),
        Icon::Shuffle => asset!("shuffle"),
        Icon::Sequential => asset!("sequential"),
        Icon::Repeat => asset!("repeat"),
        Icon::RepeatOnce => asset!("repeat-once"),
        Icon::Lyric => asset!("lyric"),
        Icon::Power => asset!("power"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> TrayState {
        TrayState {
            title: String::new(),
            playing: false,
            liked: false,
            repeat: RepeatMode::Off,
            shuffle: ShuffleMode::Off,
            desktop_lyrics: false,
            dynamic_island: false,
            taskbar_lyrics: false,
            fm: false,
            heartbeat: false,
        }
    }

    fn as_item(entry: &MenuEntry) -> &MenuItem {
        match entry {
            MenuEntry::Item(item) => item,
            MenuEntry::Separator => panic!("expected a menu item"),
        }
    }

    #[test]
    fn empty_snapshot_matches_reference_order_and_availability() {
        let menu = menu_model(&state());
        let labels: Vec<String> = menu
            .iter()
            .map(|entry| match entry {
                MenuEntry::Separator => "---".to_owned(),
                MenuEntry::Item(item) => item.label.render(crate::i18n::Locale::Chinese),
            })
            .collect();
        assert_eq!(
            labels,
            [
                "Sumi",
                "添加到我喜欢",
                "---",
                "上一曲",
                "播放",
                "下一曲",
                "---",
                "顺序播放",
                "不循环",
                "---",
                "开启桌面歌词",
                "开启灵动岛",
                "开启任务栏歌词",
                "---",
                "退出"
            ]
        );
        assert!(!as_item(&menu[0]).enabled);
        assert!(!as_item(&menu[1]).enabled);
        assert_eq!(as_item(&menu[4]).icon, Icon::Play);
        assert!(as_item(&menu[4]).enabled);
        assert_eq!(as_item(&menu[14]).action, Some(MenuAction::Quit));
    }

    #[test]
    fn active_snapshot_updates_labels_icons_and_actions() {
        let menu = menu_model(&TrayState {
            title: "当前曲目".into(),
            playing: true,
            liked: true,
            repeat: RepeatMode::One,
            shuffle: ShuffleMode::On,
            desktop_lyrics: true,
            dynamic_island: true,
            taskbar_lyrics: true,
            fm: false,
            heartbeat: false,
        });
        for (index, label, icon, action) in [
            (0, "当前曲目", Icon::Music, MenuAction::Show),
            (1, "从我喜欢中移除", Icon::Like, MenuAction::ToggleLike),
            (4, "暂停", Icon::Pause, MenuAction::TogglePlay),
            (10, "关闭桌面歌词", Icon::Lyric, MenuAction::DesktopLyrics),
            (11, "关闭灵动岛", Icon::Lyric, MenuAction::DynamicIsland),
            (12, "关闭任务栏歌词", Icon::Lyric, MenuAction::TaskbarLyrics),
        ] {
            let item = as_item(&menu[index]);
            assert_eq!(
                (
                    &*item.label.render(crate::i18n::Locale::Chinese),
                    item.icon,
                    item.action,
                    item.enabled
                ),
                (label, icon, Some(action), true)
            );
        }
    }

    #[test]
    fn every_service_mode_has_its_matching_menu_selection() {
        for repeat in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
            for shuffle in [ShuffleMode::Off, ShuffleMode::On] {
                let menu = menu_model(&TrayState {
                    repeat,
                    shuffle,
                    ..state()
                });
                for (index, selected) in [
                    (7, MenuAction::SetShuffle(shuffle)),
                    (8, MenuAction::SetRepeat(repeat)),
                ] {
                    let children = &as_item(&menu[index]).children;
                    assert_eq!(children.len(), if index == 7 { 2 } else { 3 });
                    for child in children {
                        let child = as_item(child);
                        assert!(child.radio && child.enabled);
                        assert_eq!(child.checked, child.action == Some(selected));
                    }
                }
            }
        }
    }

    #[test]
    fn recommendation_modes_lock_only_their_supported_controls() {
        let fm = menu_model(&TrayState {
            fm: true,
            ..state()
        });
        for index in [3, 7, 8] {
            assert!(!as_item(&fm[index]).enabled);
        }
        assert!(as_item(&fm[5]).enabled);
        let heartbeat = menu_model(&TrayState {
            heartbeat: true,
            ..state()
        });
        assert!(!as_item(&heartbeat[7]).enabled);
        for index in [3, 5, 8] {
            assert!(as_item(&heartbeat[index]).enabled);
        }
    }

    #[test]
    fn titles_are_bounded_without_splitting_unicode() {
        assert_eq!(display_title(""), "Sumi");
        assert_eq!(
            display_title("12345678901234567890"),
            "12345678901234567890"
        );
        assert_eq!(
            display_title(&"🎵".repeat(21)),
            format!("{}...", "🎵".repeat(20))
        );
    }
}

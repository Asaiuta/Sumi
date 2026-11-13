//! Application shortcuts are typed actions with persisted, conflict-checked bindings.
use gpui_kit::{Keystroke, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Action {
    TogglePlay,
    Previous,
    Next,
    SeekBack,
    SeekForward,
    VolumeUp,
    VolumeDown,
    Repeat,
    Shuffle,
    DesktopLyrics,
    OpenPlayer,
    ClosePlayer,
    Queue,
    Search,
    Settings,
}
impl Action {
    pub const ALL: [Self; 15] = [
        Self::TogglePlay,
        Self::Previous,
        Self::Next,
        Self::SeekBack,
        Self::SeekForward,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::Repeat,
        Self::Shuffle,
        Self::DesktopLyrics,
        Self::OpenPlayer,
        Self::ClosePlayer,
        Self::Queue,
        Self::Search,
        Self::Settings,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::TogglePlay => "播放 / 暂停",
            Self::Previous => "上一首",
            Self::Next => "下一首",
            Self::SeekBack => "快退 5 秒",
            Self::SeekForward => "快进 5 秒",
            Self::VolumeUp => "音量增加",
            Self::VolumeDown => "音量减小",
            Self::Repeat => "切换循环模式",
            Self::Shuffle => "切换随机播放",
            Self::DesktopLyrics => "切换桌面歌词",
            Self::OpenPlayer => "打开播放界面",
            Self::ClosePlayer => "关闭播放界面",
            Self::Queue => "展开 / 收起播放列表",
            Self::Search => "打开搜索",
            Self::Settings => "打开设置",
        }
    }
    pub fn default_binding(self) -> Binding {
        let key = match self {
            Self::TogglePlay => "space",
            Self::Previous | Self::SeekBack => "left",
            Self::Next | Self::SeekForward => "right",
            Self::VolumeUp => "up",
            Self::VolumeDown => "down",
            Self::Repeat => "r",
            Self::Shuffle => "s",
            Self::DesktopLyrics => "l",
            Self::OpenPlayer => "enter",
            Self::ClosePlayer => "escape",
            Self::Queue => "p",
            Self::Search => "f",
            Self::Settings => ",",
        };
        Binding {
            key: key.into(),
            modifiers: Modifiers {
                control: !matches!(self, Self::TogglePlay | Self::SeekBack | Self::SeekForward),
                shift: matches!(self, Self::SeekBack | Self::SeekForward),
                ..Default::default()
            },
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    key: String,
    modifiers: Modifiers,
}
impl Binding {
    pub fn from_key(key: &Keystroke) -> Option<Self> {
        (!matches!(
            key.key.as_str(),
            "" | "shift" | "control" | "alt" | "platform" | "capslock" | "tab"
        ))
        .then(|| Self {
            key: key.key.to_lowercase(),
            modifiers: key.modifiers,
        })
    }
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.control {
            parts.push("Ctrl".into());
        }
        if self.modifiers.alt {
            parts.push("Alt".into());
        }
        if self.modifiers.shift {
            parts.push("Shift".into());
        }
        if self.modifiers.platform {
            parts.push("Win".into());
        }
        parts.push(match self.key.as_str() {
            "space" => "Space".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "enter" => "Enter".into(),
            "escape" => "Esc".into(),
            s => s.to_uppercase(),
        });
        parts.join(" + ")
    }
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Bindings(BTreeMap<Action, Option<Binding>>);
impl Bindings {
    pub fn get(&self, action: Action) -> Option<Binding> {
        self.0
            .get(&action)
            .cloned()
            .unwrap_or_else(|| Some(action.default_binding()))
    }
    pub fn matching(&self, key: &Keystroke) -> Option<Action> {
        let key = Binding::from_key(key)?;
        Action::ALL
            .into_iter()
            .find(|&action| self.get(action).as_ref() == Some(&key))
    }
    pub fn assign(&mut self, action: Action, binding: Option<Binding>) -> Result<(), Action> {
        if let Some(binding) = &binding
            && let Some(other) = Action::ALL
                .into_iter()
                .find(|&other| other != action && self.get(other).as_ref() == Some(binding))
        {
            return Err(other);
        }
        self.0.insert(action, binding);
        Ok(())
    }
    pub fn normalize(&mut self) {
        self.0.retain(|_, value| {
            value
                .as_ref()
                .is_none_or(|v| !v.key.is_empty() && v.key.len() <= 32 && !v.modifiers.function)
        });
        // Imported documents can bypass assign(). Keep dispatch unambiguous,
        // including collisions between an override and another default.
        let mut seen = Vec::new();
        for action in Action::ALL {
            if let Some(binding) = self.get(action) {
                if seen.contains(&binding) {
                    self.0.insert(action, None);
                } else {
                    seen.push(binding);
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remap_clear_conflicts_and_persistence_preserve_actions() {
        let mut bindings = Bindings::default();
        assert_eq!(
            bindings.assign(Action::Next, Some(Action::Previous.default_binding())),
            Err(Action::Previous)
        );
        bindings.assign(Action::Previous, None).unwrap();
        bindings
            .assign(Action::Next, Some(Action::Previous.default_binding()))
            .unwrap();
        let restored: Bindings =
            serde_json::from_str(&serde_json::to_string(&bindings).unwrap()).unwrap();
        assert_eq!(
            restored.matching(&Keystroke::parse("ctrl-left").unwrap()),
            Some(Action::Next)
        );
        assert_eq!(restored.matching(&Keystroke::parse("left").unwrap()), None);
    }
    #[test]
    fn imported_duplicates_cannot_dispatch_multiple_actions() {
        let mut bindings: Bindings = serde_json::from_value(serde_json::json!({
            "Next": Action::Previous.default_binding()
        }))
        .unwrap();
        bindings.normalize();
        assert!(bindings.get(Action::Next).is_none());
        assert_eq!(
            bindings.matching(&Keystroke::parse("ctrl-left").unwrap()),
            Some(Action::Previous)
        );
    }
}

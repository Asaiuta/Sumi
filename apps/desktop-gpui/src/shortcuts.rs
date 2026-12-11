//! Application shortcuts are typed actions with persisted, conflict-checked bindings.
use gpui_kit::{Keystroke, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Application,
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActionGroup {
    Playback,
    Windows,
    Views,
}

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
    DynamicIsland,
    TaskbarLyrics,
    OpenPlayer,
    ClosePlayer,
    Queue,
    Search,
    Settings,
    FindInPage,
}
impl Action {
    #[cfg(windows)]
    pub const ALL: [Self; 18] = [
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
        Self::DynamicIsland,
        Self::TaskbarLyrics,
        Self::OpenPlayer,
        Self::ClosePlayer,
        Self::Queue,
        Self::Search,
        Self::Settings,
        Self::FindInPage,
    ];
    #[cfg(not(windows))]
    pub const ALL: [Self; 17] = [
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
        Self::DynamicIsland,
        Self::OpenPlayer,
        Self::ClosePlayer,
        Self::Queue,
        Self::Search,
        Self::Settings,
        Self::FindInPage,
    ];
    pub(crate) const fn group(self) -> ActionGroup {
        match self {
            Self::TogglePlay
            | Self::Previous
            | Self::Next
            | Self::SeekBack
            | Self::SeekForward
            | Self::VolumeUp
            | Self::VolumeDown
            | Self::Repeat
            | Self::Shuffle => ActionGroup::Playback,
            Self::DesktopLyrics | Self::DynamicIsland => ActionGroup::Windows,
            Self::TaskbarLyrics => ActionGroup::Windows,
            Self::OpenPlayer
            | Self::ClosePlayer
            | Self::Queue
            | Self::Search
            | Self::Settings
            | Self::FindInPage => ActionGroup::Views,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::TogglePlay => crate::tr!("shortcuts.play_pause"),
            Self::Previous => crate::tr!("assets.previous"),
            Self::Next => crate::tr!("assets.next"),
            Self::SeekBack => crate::tr!("shortcuts.seek_back_5s"),
            Self::SeekForward => crate::tr!("shortcuts.seek_forward_5s"),
            Self::VolumeUp => crate::tr!("shortcuts.volume_up"),
            Self::VolumeDown => crate::tr!("shortcuts.volume_down"),
            Self::Repeat => crate::tr!("shortcuts.cycle_repeat_mode"),
            Self::Shuffle => crate::tr!("shortcuts.toggle_shuffle"),
            Self::DesktopLyrics => crate::tr!("shortcuts.toggle_desktop_lyric"),
            Self::DynamicIsland => crate::tr!("shortcuts.toggle_dynamic_island"),
            Self::TaskbarLyrics => crate::tr!("shortcuts.toggle_taskbar_lyric"),
            Self::OpenPlayer => crate::tr!("shortcuts.open_player_view"),
            Self::ClosePlayer => crate::tr!("shortcuts.close_player_view"),
            Self::Queue => crate::tr!("shortcuts.show_hide_playlist"),
            Self::FindInPage => crate::tr!("settings.option_search_in_page"),
            Self::Search => crate::tr!("shortcuts.open_search"),
            Self::Settings => crate::tr!("shortcuts.open_settings"),
        }
    }
    pub fn allows_global(self) -> bool {
        !matches!(
            self,
            Self::OpenPlayer
                | Self::ClosePlayer
                | Self::Queue
                | Self::Search
                | Self::Settings
                | Self::FindInPage
        )
    }
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Self::SeekBack | Self::SeekForward | Self::VolumeUp | Self::VolumeDown
        )
    }
    fn default_for(self, scope: Scope) -> Option<Binding> {
        if scope == Scope::Application {
            return Some(self.default_binding());
        }
        matches!(
            self,
            Self::TogglePlay | Self::Previous | Self::Next | Self::VolumeUp | Self::VolumeDown
        )
        .then(|| Binding {
            modifiers: Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            ..self.default_binding()
        })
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
            Self::DynamicIsland => "i",
            Self::TaskbarLyrics => "b",
            Self::OpenPlayer => "enter",
            Self::ClosePlayer => "escape",
            Self::Queue => "p",
            Self::Search => "f",
            Self::FindInPage => "/",
            Self::Settings => ",",
        };
        Binding {
            key: key.into(),
            modifiers: Modifiers {
                control: !matches!(
                    self,
                    Self::TogglePlay | Self::SeekBack | Self::SeekForward | Self::FindInPage
                ),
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
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }
    pub fn global_valid(&self) -> bool {
        (self.modifiers.control || self.modifiers.alt || self.modifiers.platform)
            && !self.modifiers.function
            && self.key != "f12"
    }
    pub fn from_key(key: &Keystroke) -> Option<Self> {
        (!matches!(
            key.key.as_str(),
            "" | "shift" | "control" | "alt" | "platform" | "capslock" | "tab"
        ))
        .then(|| Self {
            key: canonical_key(&key.key),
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
fn canonical_key(key: &str) -> String {
    match key.to_ascii_lowercase().as_str() {
        "comma" => ",".into(),
        "esc" => "escape".into(),
        other => other.into(),
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Bindings(BTreeMap<Action, Option<Binding>>);
impl Bindings {
    pub fn get(&self, action: Action) -> Option<Binding> {
        self.get_for(action, Scope::Application)
    }
    pub fn get_for(&self, action: Action, scope: Scope) -> Option<Binding> {
        if scope == Scope::Global && !action.allows_global() {
            return None;
        }
        self.0
            .get(&action)
            .cloned()
            .unwrap_or_else(|| action.default_for(scope))
    }
    pub fn duplicate(&self, action: Action, binding: &Binding, scope: Scope) -> Option<Action> {
        Action::ALL
            .into_iter()
            .find(|&other| other != action && self.get_for(other, scope).as_ref() == Some(binding))
    }
    pub fn set(&mut self, action: Action, binding: Option<Binding>) {
        self.0.insert(action, binding);
    }
    pub fn reset(&mut self, action: Action) {
        self.0.remove(&action);
    }
    pub fn matching(&self, key: &Keystroke) -> Option<Action> {
        let key = Binding::from_key(key)?;
        Action::ALL
            .into_iter()
            .find(|&action| self.get(action).as_ref() == Some(&key))
    }
    pub fn normalize(&mut self) {
        self.normalize_for(Scope::Application);
    }
    pub fn normalize_for(&mut self, scope: Scope) {
        for (action, value) in &mut self.0 {
            if let Some(binding) = value {
                binding.key = canonical_key(&binding.key);
                if binding.key.is_empty()
                    || binding.key.len() > 32
                    || binding.modifiers.function
                    || (scope == Scope::Global
                        && (!action.allows_global() || !binding.global_valid()))
                {
                    *value = None;
                }
            }
        }
        // Imported documents can bypass assign(). Keep dispatch unambiguous,
        // including collisions between an override and another default.
        let mut seen = Vec::new();
        for action in Action::ALL {
            if let Some(binding) = self.get_for(action, scope) {
                if seen.contains(&binding) {
                    self.0.insert(action, None);
                } else {
                    seen.push(binding);
                }
            }
        }
    }
}
pub fn assign(
    preferences: &mut crate::preferences::Preferences,
    scope: Scope,
    action: Action,
    binding: Option<Binding>,
) -> Result<(), String> {
    if let Some(binding) = &binding {
        if scope == Scope::Global && (!action.allows_global() || !binding.global_valid()) {
            return Err(crate::tr!(
                "shortcuts.global_shortcuts_require_ctrl_alt_or_win_and_cannot_use_f12"
            )
            .into());
        }
        let (own, other, other_scope) = match scope {
            Scope::Application => (
                &preferences.shortcuts,
                &preferences.global_shortcuts,
                Scope::Global,
            ),
            Scope::Global => (
                &preferences.global_shortcuts,
                &preferences.shortcuts,
                Scope::Application,
            ),
        };
        if let Some(other) = own.duplicate(action, binding, scope) {
            return Err(crate::tf!("shortcuts.conflicts_with", a0 = other.label()));
        }
        if let Some(other) = other.duplicate(action, binding, other_scope) {
            return Err(crate::tf!(
                "shortcuts.duplicates_the_binding_for_and_would_trigger_twice",
                a0 = other.label(),
                a1 = if other_scope == Scope::Global {
                    crate::tr!("shortcuts.global")
                } else {
                    crate::tr!("shortcuts.in_app")
                }
            ));
        }
    }
    match scope {
        Scope::Application => preferences.shortcuts.set(action, binding),
        Scope::Global => preferences.global_shortcuts.set(action, binding),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding(key: &'static str) -> Binding {
        Binding::from_key(&Keystroke::parse(key).unwrap()).unwrap()
    }
    #[test]
    fn scoped_default_bindings_are_materialized_in_preferences() {
        let preferences = crate::preferences::Preferences::default();
        assert!(preferences.global_enabled);
        assert_eq!(
            preferences.shortcuts.get(Action::TogglePlay),
            Some(binding("space"))
        );
        assert_eq!(
            preferences
                .global_shortcuts
                .get_for(Action::TogglePlay, Scope::Global),
            Some(binding("ctrl-shift-space"))
        );
        assert!(
            preferences
                .global_shortcuts
                .get_for(Action::SeekBack, Scope::Global)
                .is_none()
        );
        assert!(
            preferences
                .global_shortcuts
                .get_for(Action::Settings, Scope::Global)
                .is_none()
        );
    }
    #[test]
    fn cross_scope_conflicts_rollback_but_same_action_can_share_a_binding() {
        let mut preferences = crate::preferences::Preferences::default();
        let before = serde_json::to_value(&preferences).unwrap();
        assert!(
            assign(
                &mut preferences,
                Scope::Global,
                Action::Next,
                Some(binding("ctrl-left"))
            )
            .is_err()
        );
        assert_eq!(serde_json::to_value(&preferences).unwrap(), before);
        assign(
            &mut preferences,
            Scope::Global,
            Action::Previous,
            Some(binding("ctrl-left")),
        )
        .unwrap();
        assert!(
            assign(
                &mut preferences,
                Scope::Application,
                Action::Next,
                Some(binding("ctrl-left"))
            )
            .is_err()
        );
        assert!(
            assign(
                &mut preferences,
                Scope::Global,
                Action::Next,
                Some(binding("shift-f8"))
            )
            .is_err()
        );
        assert!(
            assign(
                &mut preferences,
                Scope::Global,
                Action::Settings,
                Some(binding("ctrl-f8"))
            )
            .is_err()
        );
        assign(&mut preferences, Scope::Global, Action::Previous, None).unwrap();
        let restored: crate::preferences::Preferences =
            serde_json::from_value(serde_json::to_value(&preferences).unwrap()).unwrap();
        assert!(
            restored
                .global_shortcuts
                .get_for(Action::Previous, Scope::Global)
                .is_none()
        );
    }
    #[test]
    fn imported_global_collisions_keep_application_bindings_and_clear_invalid_keys() {
        let mut document =
            serde_json::to_value(crate::preferences::Preferences::default()).unwrap();
        document["global_shortcuts"] = serde_json::json!({
            "Next": binding("ctrl-left"), "SeekBack": binding("shift-f8"),
            "Search": binding("ctrl-f8"), "Repeat": binding("ctrl-f12")
        });
        document["shortcuts"] = serde_json::json!({
            "Settings": binding("ctrl-comma")
        });
        let mut preferences: crate::preferences::Preferences =
            serde_json::from_value(document).unwrap();
        preferences.normalize();
        assert_eq!(
            preferences.shortcuts.get(Action::Settings),
            Some(binding("ctrl-,"))
        );
        for action in [
            Action::Next,
            Action::SeekBack,
            Action::Search,
            Action::Repeat,
        ] {
            assert!(
                preferences
                    .global_shortcuts
                    .get_for(action, Scope::Global)
                    .is_none()
            );
        }
        assert_eq!(
            preferences.shortcuts.get(Action::Previous),
            Some(binding("ctrl-left"))
        );
    }
    #[test]
    fn remap_clear_conflicts_and_persistence_preserve_actions() {
        let mut bindings = Bindings::default();
        assert_eq!(
            bindings.duplicate(
                Action::Next,
                &Action::Previous.default_binding(),
                Scope::Application,
            ),
            Some(Action::Previous)
        );
        bindings.set(Action::Previous, None);
        bindings.set(Action::Next, Some(Action::Previous.default_binding()));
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
    #[test]
    fn action_groups_keep_the_settings_categories_explicit() {
        assert_eq!(
            Action::ALL
                .into_iter()
                .filter(|action| action.group() == ActionGroup::Playback)
                .collect::<Vec<_>>(),
            vec![
                Action::TogglePlay,
                Action::Previous,
                Action::Next,
                Action::SeekBack,
                Action::SeekForward,
                Action::VolumeUp,
                Action::VolumeDown,
                Action::Repeat,
                Action::Shuffle,
            ]
        );
        assert_eq!(
            Action::ALL
                .into_iter()
                .filter(|action| action.group() == ActionGroup::Windows)
                .collect::<Vec<_>>(),
            vec![
                Action::DesktopLyrics,
                Action::DynamicIsland,
                #[cfg(windows)]
                Action::TaskbarLyrics,
            ]
        );
        assert_eq!(
            Action::ALL
                .into_iter()
                .filter(|action| action.group() == ActionGroup::Views)
                .collect::<Vec<_>>(),
            vec![
                Action::OpenPlayer,
                Action::ClosePlayer,
                Action::Queue,
                Action::Search,
                Action::Settings,
                Action::FindInPage,
            ]
        );
    }
}

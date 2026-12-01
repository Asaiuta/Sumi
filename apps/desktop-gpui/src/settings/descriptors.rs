//! Shared facts for settings pages and search, without constructing controls.
use super::{Category, Preferences, SettingsView, preferences};
use gpui_kit::{App, SharedString};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingVisibility {
    Always,
    SpectrumEnabled,
    CustomTheme,
    ProgressTooltip,
    DesktopLyricMask,
}

#[derive(Clone, Copy)]
pub(super) struct VisibilityState {
    pub(super) spectrum_enabled: bool,
    pub(super) custom_theme: bool,
    pub(super) progress_tooltip: bool,
    pub(super) desktop_lyric_mask: bool,
}

impl VisibilityState {
    pub(super) fn from_preferences(preferences: &Preferences) -> Self {
        Self {
            spectrum_enabled: preferences.spectrum_enabled,
            custom_theme: preferences.theme_source == preferences::ThemeSource::Custom,
            progress_tooltip: preferences.progress_tooltip,
            desktop_lyric_mask: preferences.desktop_lyric.background_mask,
        }
    }
}

impl SettingVisibility {
    pub(super) fn is_visible(self, state: VisibilityState) -> bool {
        match self {
            Self::Always => true,
            Self::SpectrumEnabled => state.spectrum_enabled,
            Self::CustomTheme => state.custom_theme,
            Self::ProgressTooltip => state.progress_tooltip,
            Self::DesktopLyricMask => state.desktop_lyric_mask,
        }
    }
}

#[derive(Clone, Copy)]
enum Description {
    Text(&'static str),
    Dynamic(fn(&SettingsView, &App) -> SharedString),
}

#[derive(Clone, Copy)]
pub(super) struct Setting {
    pub category: Category,
    pub key: &'static str,
    description: Description,
    pub parent: Option<&'static str>,
    pub visibility: SettingVisibility,
    available: Option<fn(&SettingsView, &App) -> bool>,
}

impl Setting {
    const fn new(category: Category, key: &'static str, description: Description) -> Self {
        Self {
            category,
            key,
            description,
            parent: None,
            visibility: SettingVisibility::Always,
            available: None,
        }
    }
    pub(super) const fn text(
        category: Category,
        key: &'static str,
        description: &'static str,
    ) -> Self {
        Self::new(category, key, Description::Text(description))
    }
    pub(super) const fn dynamic(
        category: Category,
        key: &'static str,
        description: fn(&SettingsView, &App) -> SharedString,
    ) -> Self {
        Self::new(category, key, Description::Dynamic(description))
    }
    pub(super) const fn child_of(mut self, parent: Setting, visibility: SettingVisibility) -> Self {
        self.parent = Some(parent.key);
        self.visibility = visibility;
        self
    }
    pub(super) const fn when(mut self, available: fn(&SettingsView, &App) -> bool) -> Self {
        self.available = Some(available);
        self
    }
    pub(super) fn is_available(self, view: &SettingsView, cx: &App) -> bool {
        self.category.is_available() && self.available.is_none_or(|available| available(view, cx))
    }
    pub(super) fn description(self, view: &SettingsView, cx: &App) -> SharedString {
        match self.description {
            Description::Text(key) => crate::i18n::text(key).into(),
            Description::Dynamic(read) => read(view, cx),
        }
    }
}

// Each category declares its descriptors once; this also exposes them to search.
macro_rules! describe_settings {
    ($($name:ident = $setting:expr;)*) => {
        pub(super) mod settings {
            use super::*;
            $(pub(in crate::settings) const $name: Setting = $setting;)*
            pub(in crate::settings) const ALL: &[Setting] = &[$($name),*];
        }
    };
}
pub(super) use describe_settings;

pub(super) fn all() -> impl Iterator<Item = Setting> {
    [
        super::general::settings::ALL,
        super::appearance::settings::ALL,
        super::playback::settings::ALL,
        super::local_lyrics::settings::ALL,
        super::lyrics::settings::ALL,
        super::external_lyrics::settings::ALL,
        super::hotkeys::settings::ALL,
        #[cfg(windows)]
        super::services::settings::ALL,
        super::ai::settings::ALL,
        super::media_sources::settings::ALL,
        super::download::settings::ALL,
        super::cache::settings::ALL,
        super::about::settings::ALL,
    ]
    .into_iter()
    .flatten()
    .copied()
}

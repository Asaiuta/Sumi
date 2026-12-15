//! Shared facts for settings pages and search, without constructing controls.
use super::{Category, Preferences, SettingsView, preferences};
use gpui_kit::{App, SharedString};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingVisibility {
    Always,
    SpectrumEnabled,
    CustomTheme,
    BarLyrics,
    ProgressTooltip,
    FluidBackground,
    FluidMesh,
    DesktopLyricMask,
    Wallpaper,
}

#[derive(Clone, Copy)]
pub(super) struct VisibilityState {
    pub(super) spectrum_enabled: bool,
    pub(super) custom_theme: bool,
    pub(super) bar_lyrics: bool,
    pub(super) progress_tooltip: bool,
    pub(super) fluid_background: bool,
    pub(super) fluid_mesh: bool,
    pub(super) desktop_lyric_mask: bool,
    pub(super) wallpaper: bool,
}

impl VisibilityState {
    pub(super) fn from_preferences(preferences: &Preferences) -> Self {
        let fluid_background =
            preferences.player_background == preferences::PlayerBackground::Fluid;
        Self {
            spectrum_enabled: preferences.spectrum_enabled,
            custom_theme: preferences.theme_source == preferences::ThemeSource::Custom,
            bar_lyrics: preferences.bar_lyrics,
            progress_tooltip: preferences.progress_tooltip,
            fluid_background,
            fluid_mesh: fluid_background
                && preferences.fluid_background.renderer == preferences::FluidRenderer::Mesh,
            desktop_lyric_mask: preferences.desktop_lyric.background_mask,
            wallpaper: preferences.appearance_style == preferences::AppearanceStyle::Image,
        }
    }
}

impl SettingVisibility {
    pub(super) fn is_visible(self, state: VisibilityState) -> bool {
        match self {
            Self::Always => true,
            Self::SpectrumEnabled => state.spectrum_enabled,
            Self::CustomTheme => state.custom_theme,
            Self::BarLyrics => state.bar_lyrics,
            Self::ProgressTooltip => state.progress_tooltip,
            Self::FluidBackground => state.fluid_background,
            Self::FluidMesh => state.fluid_mesh,
            Self::DesktopLyricMask => state.desktop_lyric_mask,
            Self::Wallpaper => state.wallpaper,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Available,
    Beta,
    Unavailable,
    InDevelopment,
}

impl Status {
    pub(super) fn is_read_only(self) -> bool {
        matches!(self, Self::Unavailable | Self::InDevelopment)
    }

    pub(super) fn badge(self, scale: f32, cx: &App) -> Option<gpui_kit::Div> {
        use gpui_kit::*;
        let label = self.label(crate::i18n::Locale::current())?;
        let colors = crate::theme::colors(cx);
        let ink = if self == Self::Beta {
            colors.accent
        } else {
            colors.muted
        };
        Some(
            div()
                .flex_shrink_0()
                .px(px(6. * scale))
                .rounded(px(4. * scale))
                .text_size(px(12. * scale))
                .line_height(px(18. * scale))
                .text_color(rgb(ink))
                .bg(crate::controls::tint(ink, 0.10))
                .child(label),
        )
    }

    pub fn label(self, locale: crate::i18n::Locale) -> Option<&'static str> {
        match self {
            Self::Available => None,
            Self::Beta => Some("Beta"),
            Self::Unavailable => Some(crate::i18n::text_in(
                "settings.temporarily_unavailable",
                locale,
            )),
            Self::InDevelopment => Some(crate::i18n::text_in("settings.in_development", locale)),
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
    pub anchor: &'static str,
    description: Description,
    pub status: Status,
    pub group: Option<&'static str>,
    pub parent: Option<&'static str>,
    pub visibility: SettingVisibility,
    available: Option<fn(&SettingsView, &App) -> bool>,
}

impl Setting {
    const fn new(category: Category, key: &'static str, description: Description) -> Self {
        Self {
            category,
            key,
            anchor: key,
            description,
            status: Status::Available,
            group: None,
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
    pub(super) const fn located_at(mut self, setting: Setting) -> Self {
        self.anchor = setting.key;
        self
    }
    pub(super) const fn with_status(mut self, status: Status) -> Self {
        self.status = status;
        self
    }
    pub(super) const fn in_group(mut self, group: &'static str) -> Self {
        self.group = Some(group);
        self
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
    ($($(#[$attribute:meta])* $name:ident = $setting:expr;)*) => {
        pub(super) mod settings {
            use super::*;
            $($(#[$attribute])* pub(in crate::settings) const $name: Setting = $setting;)*
            pub(in crate::settings) const ALL: &[Setting] = &[$($(#[$attribute])* $name),*];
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
        super::network::settings::ALL,
        super::services::settings::ALL,
        super::ai::settings::ALL,
        super::vcp::settings::ALL,
        super::media_sources::settings::ALL,
        super::download::settings::ALL,
        super::cache::settings::ALL,
        super::about::settings::ALL,
    ]
    .into_iter()
    .flatten()
    .copied()
    .chain(super::unavailable::settings())
}

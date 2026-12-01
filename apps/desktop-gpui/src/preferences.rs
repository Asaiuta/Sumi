//! Native presentation preferences. Audio settings remain service-owned.
use crate::json_store::JsonStore;
use crate::theme::tokens;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
pub mod backup;
mod color;
mod desktop_lyric;
pub mod maintenance;
pub use color::Color;
pub mod fonts;
mod invalidation;
pub use desktop_lyric::Placement as DesktopLyricPlacement;
pub use desktop_lyric::{DesktopAlignment, DesktopLyric};
pub use invalidation::{Scope, observe, observe_in};
mod local_lyrics;
pub use local_lyrics::LocalLyricLibrary;
mod lyric_offsets;
mod lyrics;
pub use lyric_offsets::LyricOffsets;
pub use lyrics::{LyricAlignment, LyricStyle};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Preferences {
    pub locale: crate::i18n::Locale,
    pub track_sorts: std::collections::BTreeMap<String, crate::track_sort::Sort>,
    pub color_mode: ColorMode,
    pub theme_source: ThemeSource,
    pub custom_color: u32,
    pub global_tint: bool,
    pub follow_cover_color: bool,
    pub reduce_motion: bool,
    pub route_fade: bool,
    pub collapsed_sidebar: bool,
    pub media_sources_enabled: bool,
    pub online_playlists: bool,
    pub sidebar_playlist_cover: bool,
    pub compact_tracks: bool,
    pub bar_lyrics: bool,
    pub progress_tooltip: bool,
    pub progress_lyrics: bool,
    pub snap_to_lyric: bool,
    pub time_format: TimeFormat,
    pub auto_center_cover: bool,
    pub auto_immersive: bool,
    pub spectrum_enabled: bool,
    pub spectrum_bar_width: u8,
    pub spectrum_reverse: bool,
    pub player_background: PlayerBackground,
    pub fullscreen_cover: bool,
    pub cover_ratio: f32,
    pub lyrics: LyricStyle,
    pub local_lyrics: LocalLyricLibrary,
    pub lyric_offsets: LyricOffsets,
    pub fonts: fonts::FontPreferences,
    pub desktop_lyric: DesktopLyric,
    pub shortcuts: crate::shortcuts::Bindings,
    pub global_shortcuts: crate::shortcuts::Bindings,
    pub global_enabled: bool,
    pub remember_window_state: bool,
    pub close_action: CloseAction,
    pub remember_close_choice: bool,
    pub system_media_controls: bool,
    pub taskbar_progress: bool,
    pub taskbar_cover_preview: bool,
    pub sleep_timer_minutes: u16,
    pub sleep_timer_wait_track_end: bool,
    pub fm_options: sumi_application::application::ncm::radio::FmOptions,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            locale: crate::i18n::Locale::default(),
            track_sorts: Default::default(),
            color_mode: ColorMode::System,
            theme_source: ThemeSource::Default,
            custom_color: tokens::DEFAULT_PRIMARY,
            global_tint: false,
            follow_cover_color: true,
            reduce_motion: false,
            route_fade: true,
            collapsed_sidebar: false,
            media_sources_enabled: true,
            online_playlists: false,
            sidebar_playlist_cover: false,
            compact_tracks: false,
            bar_lyrics: false,
            progress_tooltip: true,
            progress_lyrics: false,
            snap_to_lyric: false,
            time_format: TimeFormat::default(),
            auto_center_cover: true,
            auto_immersive: false,
            spectrum_enabled: false,
            spectrum_bar_width: 4,
            spectrum_reverse: false,
            player_background: PlayerBackground::default(),
            fullscreen_cover: false,
            cover_ratio: 0.45,
            lyrics: LyricStyle::default(),
            local_lyrics: LocalLyricLibrary::default(),
            lyric_offsets: LyricOffsets::default(),
            fonts: fonts::FontPreferences::default(),
            desktop_lyric: DesktopLyric::default(),
            shortcuts: crate::shortcuts::Bindings::default(),
            global_shortcuts: crate::shortcuts::Bindings::default(),
            global_enabled: true,
            remember_window_state: true,
            close_action: CloseAction::default(),
            remember_close_choice: false,
            system_media_controls: true,
            taskbar_progress: true,
            taskbar_cover_preview: true,
            sleep_timer_minutes: 30,
            sleep_timer_wait_track_end: false,
            fm_options: Default::default(),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseAction {
    Quit,
    #[default]
    Hide,
}
impl CloseAction {
    pub const ALL: [Self; 2] = [Self::Quit, Self::Hide];
    pub fn labels() -> [&'static str; 2] {
        [
            crate::tr!("preferences.quit_application"),
            crate::tr!("preferences.minimize_to_tray"),
        ]
    }

    pub fn index(self) -> usize {
        match self {
            Self::Quit => 0,
            Self::Hide => 1,
        }
    }
}
impl Global for Preferences {}
impl Preferences {
    pub fn normalize(&mut self) {
        self.sleep_timer_minutes = self.sleep_timer_minutes.clamp(1, 180);
        self.spectrum_bar_width = self.spectrum_bar_width.clamp(1, 12);
        self.cover_ratio = if self.cover_ratio.is_finite() {
            self.cover_ratio.clamp(0.3, 0.6)
        } else {
            0.45
        };
        self.lyrics.normalize();
        self.local_lyrics.normalize();
        self.lyric_offsets.normalize();
        self.desktop_lyric.normalize();
        self.shortcuts.normalize();
        self.global_shortcuts
            .normalize_for(crate::shortcuts::Scope::Global);
        for action in crate::shortcuts::Action::ALL {
            if let Some(binding) = self
                .global_shortcuts
                .get_for(action, crate::shortcuts::Scope::Global)
                && self
                    .shortcuts
                    .duplicate(action, &binding, crate::shortcuts::Scope::Application)
                    .is_some()
            {
                self.global_shortcuts.set(action, None);
            }
        }
        self.custom_color &= 0xffffff;
    }
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum PlayerBackground {
    #[default]
    Blur,
    Solid,
}
impl PlayerBackground {
    pub const ALL: [Self; 2] = [Self::Blur, Self::Solid];
    pub fn labels() -> [&'static str; 2] {
        [
            crate::tr!("preferences.blur"),
            crate::tr!("preferences.solid"),
        ]
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ThemeSource {
    #[default]
    Default,
    Custom,
    Cover,
    Neutral,
}
impl ThemeSource {
    pub const ALL: [Self; 4] = [Self::Default, Self::Custom, Self::Cover, Self::Neutral];
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ColorMode {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum TimeFormat {
    #[default]
    CurrentTotal,
    RemainingTotal,
    CurrentRemaining,
}
impl TimeFormat {
    pub const ALL: [Self; 3] = [
        Self::CurrentTotal,
        Self::RemainingTotal,
        Self::CurrentRemaining,
    ];
    pub fn labels() -> [&'static str; 3] {
        [
            crate::tr!("preferences.elapsed_total"),
            crate::tr!("preferences.remaining_total"),
            crate::tr!("preferences.elapsed_remaining"),
        ]
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }
    pub fn display(self, position: f64, duration: f64) -> [String; 2] {
        use crate::model::timestamp;
        let position = position.clamp(0., duration.max(0.));
        let remaining = || format!("-{}", timestamp((duration - position).max(0.)));
        match self {
            Self::CurrentTotal => [timestamp(position), timestamp(duration)],
            Self::RemainingTotal => [remaining(), timestamp(duration)],
            Self::CurrentRemaining => [timestamp(position), remaining()],
        }
    }
}
pub struct Store(pub JsonStore<Preferences>);
impl Global for Store {}

pub fn init(mut store: JsonStore<Preferences>, cx: &mut App) {
    let mut preferences = std::mem::take(&mut store.initial);
    preferences.normalize();
    preferences.locale.apply();
    cx.set_global(invalidation::Revisions::default());
    crate::platform::hotkeys::init(cx);
    cx.set_reduce_motion(preferences.reduce_motion);
    let mode = preferences.color_mode;
    fonts::apply(&preferences.fonts, cx);
    cx.set_global(preferences);
    crate::theme::apply(mode, cx);
    cx.set_global(Store(store));
}
pub fn change(cx: &mut App, edit: impl FnOnce(&mut Preferences)) {
    preview(cx, edit);
    // Release must persist even when the last preview already published this value.
    cx.global::<Store>()
        .0
        .save(cx.global::<Preferences>().clone());
}

pub fn preview(cx: &mut App, edit: impl FnOnce(&mut Preferences)) {
    let previous = cx.global::<Preferences>().clone();
    let mut values = previous.clone();
    edit(&mut values);
    if previous == values {
        return;
    }
    let changes = invalidation::Changes::between(&previous, &values);
    if previous.locale != values.locale {
        values.locale.apply();
    }
    let changed_fonts = (previous.fonts != values.fonts).then(|| values.fonts.clone());
    let changed_reduce_motion = previous.reduce_motion != values.reduce_motion;
    let reduce_motion = values.reduce_motion;
    let color_mode = values.color_mode;
    cx.set_global(values);
    if let Some(fonts) = changed_fonts {
        fonts::apply(&fonts, cx);
    }
    if changed_reduce_motion {
        cx.set_reduce_motion(reduce_motion);
    }
    if changes.theme {
        crate::theme::apply(color_mode, cx);
    }
    changes.publish(cx);
    if changes.refresh {
        cx.refresh_windows();
    }
}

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
mod player_layout;
pub use desktop_lyric::Placement as DesktopLyricPlacement;
pub use desktop_lyric::{DesktopAlignment, DesktopLyric};
pub use invalidation::{Scope, observe, observe_in};
pub use player_layout::PlayerLayout;
pub use sumi_application::application::assets::motion::MotionCoverSource;
mod fluid;
mod local_lyrics;
pub use fluid::{FluidBackground, FluidRenderer};
pub use local_lyrics::LocalLyricLibrary;
mod lyric_offsets;
mod lyrics;
pub use lyric_offsets::LyricOffsets;
pub use lyrics::{LyricAlignment, LyricBlendMode, LyricExclusion, LyricStyle};
pub use sumi_application::application::assets::LyricResolutionOptions;

// Each persisted field declares its default and its consumer notification in one place.
// Passive fields are observed globally or read when their action is invoked.
macro_rules! preferences {
    ($( $(#[$attr:meta])* $field:ident: $ty:ty = $default:expr => $impact:ident; )*) => {
        #[derive(Clone, Serialize, Deserialize, PartialEq)]
        pub struct Preferences { $( $(#[$attr])* pub $field: $ty,)* }
        impl Default for Preferences {
            fn default() -> Self { Self { $($field: $default,)* } }
        }
        impl Preferences {
            fn changes(&self, next: &Self) -> invalidation::Changes {
                let mut changes = invalidation::Changes::default();
                $(if self.$field != next.$field {
                    changes.include(invalidation::Impact::$impact, self, next);
                })*
                changes
            }
        }
    }
}

preferences! {
    locale: crate::i18n::Locale = crate::i18n::Locale::default() => Locale;
    track_sorts: std::collections::BTreeMap<String, crate::track_sort::Sort> = Default::default() => Passive;
    color_mode: ColorMode = ColorMode::System => Theme;
    theme_source: ThemeSource = ThemeSource::Default => Theme;
    custom_color: u32 = tokens::DEFAULT_PRIMARY => Theme;
    global_tint: bool = false => Theme;
    follow_cover_color: bool = true => FollowCover;
    reduce_motion: bool = false => Motion;
    route_transition: RouteTransition = RouteTransition::Fade => RouteMotion;
    seamless_transition: bool = false => SharedElements;
    collapsed_sidebar: bool = false => Shell;
    #[serde(flatten)]
    sidebar: crate::sidebar_preferences::SidebarPreferences = Default::default() => Shell;
    media_sources_enabled: bool = true => Shell;
    online_playlists: bool = false => Shell;
    sidebar_playlist_cover: bool = false => Shell;
    compact_tracks: bool = false => RouteContent;
    #[serde(default)]
    search_play_scope: PlayScope = PlayScope::Track => Passive;
    #[serde(default)]
    song_list_play_scope: PlayScope = PlayScope::Track => Passive;
    bar_lyrics: bool = false => Player;
    #[serde(default)]
    bar_lyric_mode: BarLyricMode = BarLyricMode::Original => Player;
    #[serde(default)]
    show_bar_quality_switch: bool = false => Player;
    #[serde(default = "show_source_by_default")]
    show_playback_source: bool = show_source_by_default() => Player;
    #[serde(default)]
    keep_screen_awake: bool = false => Passive;
    progress_tooltip: bool = true => Player;
    progress_lyrics: bool = false => Player;
    snap_to_lyric: bool = false => Player;
    time_format: TimeFormat = TimeFormat::default() => Player;
    auto_center_cover: bool = true => Player;
    auto_immersive: bool = true => Player;
    spectrum_enabled: bool = false => Player;
    spectrum_bar_width: u8 = 4 => Player;
    spectrum_reverse: bool = false => Player;
    #[serde(default)]
    motion_cover_source: MotionCoverSource = MotionCoverSource::Off => Player;
    player_background: PlayerBackground = PlayerBackground::default() => Player;
    #[serde(default)]
    fluid_background: FluidBackground = FluidBackground::default() => Player;
    #[serde(default)]
    player_layout: PlayerLayout = PlayerLayout::Classic => Player;
    cover_ratio: f32 = 0.45 => Player;
    lyrics: LyricStyle = LyricStyle::default() => Player;
    #[serde(default)]
    lyric_exclusion: LyricExclusion = LyricExclusion::default() => LyricExclusion;
    #[serde(default)]
    lyric_resolution: LyricResolutionOptions = LyricResolutionOptions::default() => LyricResolution;
    local_lyrics: LocalLyricLibrary = LocalLyricLibrary::default() => LyricLibrary;
    lyric_offsets: LyricOffsets = LyricOffsets::default() => Lyrics;
    fonts: fonts::FontPreferences = fonts::FontPreferences::default() => Fonts;
    desktop_lyric: DesktopLyric = DesktopLyric::default() => DesktopLyrics;
    shortcuts: crate::shortcuts::Bindings = crate::shortcuts::Bindings::default() => Shortcuts;
    global_shortcuts: crate::shortcuts::Bindings = crate::shortcuts::Bindings::default() => Shortcuts;
    global_enabled: bool = true => Shortcuts;
    #[serde(default)]
    show_performance_monitor: bool = false => Passive;
    #[serde(default)]
    auto_play_on_startup: bool = false => Passive;
    #[serde(default)]
    remember_playback_progress: bool = false => Passive;
    remember_window_state: bool = true => Passive;
    close_action: CloseAction = CloseAction::default() => Passive;
    remember_close_choice: bool = false => Passive;
    system_media_controls: bool = true => Passive;
    taskbar_progress: bool = true => Passive;
    taskbar_cover_preview: bool = true => Passive;
    sleep_timer_minutes: u16 = 30 => Passive;
    sleep_timer_wait_track_end: bool = false => Passive;
    fm_options: sumi_application::application::ncm::radio::FmOptions = Default::default() => Passive;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteTransition {
    None,
    #[default]
    Fade,
    Slide,
    Zoom,
}

impl RouteTransition {
    pub const ALL: [Self; 4] = [Self::None, Self::Fade, Self::Slide, Self::Zoom];
}
fn show_source_by_default() -> bool {
    true
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayScope {
    #[default]
    Track,
    List,
}

impl PlayScope {
    pub fn select<T>(self, row: usize, len: usize, track: impl FnMut(usize) -> T) -> Vec<T> {
        match self {
            Self::Track => (row..row + 1).map(track).collect(),
            Self::List => (0..len).map(track).collect(),
        }
    }

    pub fn action(self, row: usize) -> sumi_application::application::queue::QueueAction {
        use sumi_application::application::queue::QueueAction;
        match self {
            Self::Track => QueueAction::PlayNow,
            Self::List => QueueAction::Play(row),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarLyricMode {
    #[default]
    Original,
    Translation,
    Word,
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
        self.fluid_background.normalize();
        self.local_lyrics.normalize();
        self.lyric_resolution.normalize();
        self.lyric_offsets.normalize();
        self.desktop_lyric.normalize();
        self.sidebar.normalize();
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
    Fluid,
}
impl PlayerBackground {
    pub const ALL: [Self; 3] = [Self::Blur, Self::Solid, Self::Fluid];
    pub fn labels() -> [&'static str; 3] {
        [
            crate::tr!("preferences.blur"),
            crate::tr!("preferences.solid"),
            crate::tr!("settings.fluid_background"),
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
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }
    pub fn display(self, position: f64, duration: f64) -> [String; 2] {
        use crate::formatting::timestamp;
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
    values.sidebar.normalize();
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

#[cfg(test)]
mod preference_compatibility_tests {
    use super::{BarLyricMode, Preferences};

    #[test]
    fn older_documents_keep_the_original_playback_presentation() {
        let mut document = serde_json::to_value(Preferences::default()).unwrap();
        let fields = document.as_object_mut().unwrap();
        for key in [
            "bar_lyric_mode",
            "show_bar_quality_switch",
            "show_playback_source",
            "keep_screen_awake",
        ] {
            fields.remove(key);
        }
        fields
            .get_mut("lyrics")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("auto_timing");
        let loaded: Preferences = serde_json::from_value(document).unwrap();
        assert!(loaded.bar_lyric_mode == BarLyricMode::Original);
        assert!(loaded.show_playback_source);
        assert!(!loaded.show_bar_quality_switch);
        assert!(!loaded.keep_screen_awake);
        assert!(!loaded.lyrics.auto_timing);
    }

    #[test]
    fn legacy_sidebar_json_flattens_into_one_sidebar_state() {
        let mut document = serde_json::to_value(Preferences::default()).unwrap();
        let fields = document.as_object_mut().unwrap();
        fields.insert(
            "sidebar_hidden_keys".into(),
            serde_json::json!(["/history", "group-my-playlists"]),
        );
        for key in [
            "sidebar_nav_groups",
            "sidebar_keep_empty_divider",
            "sidebar_name_with_divider",
            "sidebar_playlist_order",
        ] {
            fields.remove(key);
        }

        let mut loaded: Preferences = serde_json::from_value(document).unwrap();
        loaded.normalize();
        assert!(loaded.sidebar.hidden_keys.contains("/history"));
        assert!(loaded.sidebar.hidden_keys.contains("group-my-playlists"));
        assert_eq!(
            loaded.sidebar.nav_groups,
            crate::sidebar_preferences::default_navigation_groups()
        );

        let serialized = serde_json::to_value(loaded).unwrap();
        let fields = serialized.as_object().unwrap();
        assert!(fields.contains_key("sidebar_hidden_keys"));
        assert!(fields.contains_key("sidebar_nav_groups"));
        assert!(!fields.contains_key("sidebar"));
    }
}

#[cfg(test)]
mod motion_preference_tests {
    use super::{Preferences, RouteTransition};

    #[test]
    fn motion_preferences_use_reference_defaults_and_round_trip() {
        let defaults = Preferences::default();
        assert!(defaults.auto_immersive);
        assert_eq!(defaults.route_transition, RouteTransition::Fade);
        assert!(!defaults.seamless_transition);
        assert!(!defaults.reduce_motion);

        for (transition, serialized) in RouteTransition::ALL
            .into_iter()
            .zip(["none", "fade", "slide", "zoom"])
        {
            let preferences = Preferences {
                route_transition: transition,
                seamless_transition: true,
                reduce_motion: true,
                ..defaults.clone()
            };
            let document = serde_json::to_value(&preferences).unwrap();
            assert_eq!(document["route_transition"], serialized);
            let restored: Preferences = serde_json::from_value(document).unwrap();
            assert_eq!(restored.route_transition, transition);
            assert!(restored.seamless_transition);
            assert!(restored.reduce_motion);
        }
    }

    #[test]
    fn motion_preferences_require_current_schema_fields() {
        for field in ["route_transition", "seamless_transition"] {
            let mut document = serde_json::to_value(Preferences::default()).unwrap();
            document.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Preferences>(document).is_err());
        }
    }
}

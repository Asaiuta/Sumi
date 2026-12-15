//! Preference consumers have independent revisions so coalesced edits cannot lose a wake.
use super::*;

#[derive(Clone, Copy)]
pub enum Scope {
    Sidebar,
    Player,
    DesktopLyrics,
    DynamicIsland,
    TaskbarLyrics,
    Shortcuts,
    LyricLibrary,
    LyricExclusion,
    LyricResolution,
    LyricProcessing,
    RouteMotion,
    TrackLayout,
    WindowHeader,
    PlayerLyrics,
    TimedText,
    Spectrum,
    SeekTooltip,
    Wallpaper,
}

impl Scope {
    const ALL: [Self; 18] = [
        Self::Sidebar,
        Self::Player,
        Self::DesktopLyrics,
        Self::DynamicIsland,
        Self::TaskbarLyrics,
        Self::Shortcuts,
        Self::LyricLibrary,
        Self::LyricExclusion,
        Self::LyricResolution,
        Self::LyricProcessing,
        Self::RouteMotion,
        Self::TrackLayout,
        Self::WindowHeader,
        Self::PlayerLyrics,
        Self::TimedText,
        Self::Spectrum,
        Self::SeekTooltip,
        Self::Wallpaper,
    ];
}

#[derive(Default)]
pub(super) struct Revisions([u64; Scope::ALL.len()]);
impl Global for Revisions {}

#[derive(Default)]
pub(super) struct Changes {
    pub refresh: bool,
    pub theme: bool,
    scopes: [bool; Scope::ALL.len()],
}

pub(super) enum Impact {
    Passive,
    Locale,
    Fonts,
    Theme,
    Wallpaper,
    FollowCover,
    Motion,
    SharedElements,
    Sidebar,
    Player,
    Lyrics,
    DesktopLyrics,
    DynamicIsland,
    TaskbarLyrics,
    Shortcuts,
    LyricLibrary,
    LyricExclusion,
    LyricResolution,
    LyricProcessing,
    RouteMotion,
    TrackLayout,
    SidebarLayout,
    PlayerLyrics,
    TimedText,
    Spectrum,
    SeekTooltip,
    PlayerSpectrum,
}

impl Changes {
    pub fn between(a: &Preferences, b: &Preferences) -> Self {
        a.changes(b)
    }

    pub(super) fn include(&mut self, impact: Impact, a: &Preferences, b: &Preferences) {
        let scopes: &[Scope] = match impact {
            Impact::Passive => &[],
            Impact::Locale => {
                self.refresh = true;
                &[
                    Scope::Sidebar,
                    Scope::Player,
                    Scope::DesktopLyrics,
                    Scope::DynamicIsland,
                    Scope::TaskbarLyrics,
                    Scope::Shortcuts,
                    Scope::WindowHeader,
                    Scope::TimedText,
                ]
            }
            Impact::Fonts => {
                self.theme = true;
                self.refresh = true;
                &[
                    Scope::Player,
                    Scope::DesktopLyrics,
                    Scope::DynamicIsland,
                    Scope::TaskbarLyrics,
                    Scope::PlayerLyrics,
                    Scope::TimedText,
                ]
            }
            Impact::Theme => {
                self.theme = true;
                self.refresh = true;
                &[Scope::Player]
            }
            Impact::Wallpaper => {
                if a.appearance_style != b.appearance_style {
                    self.theme = true;
                    self.refresh = true;
                }
                &[Scope::Wallpaper]
            }
            Impact::FollowCover => {
                if b.theme_source == ThemeSource::Cover {
                    self.theme = true;
                    self.refresh = true;
                }
                &[Scope::Player]
            }
            Impact::Motion => {
                self.refresh = true;
                &[
                    Scope::Sidebar,
                    Scope::Player,
                    Scope::DesktopLyrics,
                    Scope::DynamicIsland,
                    Scope::TaskbarLyrics,
                    Scope::RouteMotion,
                    Scope::WindowHeader,
                    Scope::PlayerLyrics,
                    Scope::TimedText,
                    Scope::Spectrum,
                ]
            }
            Impact::SharedElements => &[Scope::RouteMotion, Scope::Player],
            Impact::Sidebar => &[Scope::Sidebar],
            Impact::RouteMotion => &[Scope::RouteMotion],
            Impact::TrackLayout => &[Scope::TrackLayout],
            Impact::SidebarLayout => &[Scope::Sidebar, Scope::WindowHeader],
            Impact::PlayerLyrics => &[Scope::Player, Scope::PlayerLyrics],
            Impact::TimedText => &[Scope::TimedText],
            Impact::Spectrum => &[Scope::Spectrum],
            Impact::PlayerSpectrum => &[Scope::Player, Scope::Spectrum],
            Impact::SeekTooltip => &[Scope::SeekTooltip],
            Impact::Player => &[Scope::Player],
            Impact::Lyrics => &[
                Scope::Player,
                Scope::DesktopLyrics,
                Scope::DynamicIsland,
                Scope::TaskbarLyrics,
                Scope::PlayerLyrics,
                Scope::TimedText,
            ],
            Impact::DesktopLyrics => {
                if a.desktop_lyric.enabled != b.desktop_lyric.enabled {
                    self.scopes[Scope::Player as usize] = true;
                }
                &[Scope::DesktopLyrics]
            }
            Impact::DynamicIsland => {
                if a.dynamic_island.enabled != b.dynamic_island.enabled {
                    self.scopes[Scope::Player as usize] = true;
                }
                &[Scope::DynamicIsland]
            }
            Impact::TaskbarLyrics => {
                if a.taskbar_lyric.enabled != b.taskbar_lyric.enabled {
                    self.scopes[Scope::Player as usize] = true;
                }
                &[Scope::TaskbarLyrics]
            }
            Impact::Shortcuts => &[Scope::Shortcuts],
            Impact::LyricLibrary => &[Scope::LyricLibrary],
            Impact::LyricExclusion => &[Scope::LyricExclusion],
            Impact::LyricResolution => &[Scope::LyricResolution],
            Impact::LyricProcessing => &[Scope::LyricProcessing],
        };
        for scope in scopes {
            self.scopes[*scope as usize] = true;
        }
    }

    pub fn publish(&self, cx: &mut App) {
        if self.scopes.iter().any(|changed| *changed) {
            cx.update_global::<Revisions, _>(|revisions, _| {
                for (scope, changed) in Scope::ALL.into_iter().zip(self.scopes) {
                    let revision = &mut revisions.0[scope as usize];
                    *revision = revision.wrapping_add(u64::from(changed));
                }
            });
        }
    }
}

pub fn observe<T: 'static>(
    scope: Scope,
    cx: &mut Context<T>,
    mut changed: impl FnMut(&mut T, &mut Context<T>) + 'static,
) -> Subscription {
    let mut revision = cx.global::<Revisions>().0[scope as usize];
    cx.observe_global::<Revisions>(move |this, cx| {
        let next = cx.global::<Revisions>().0[scope as usize];
        if next != revision {
            revision = next;
            changed(this, cx);
        }
    })
}

pub fn observe_in<T: 'static>(
    scope: Scope,
    window: &mut Window,
    cx: &mut Context<T>,
    mut changed: impl FnMut(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Subscription {
    let mut revision = cx.global::<Revisions>().0[scope as usize];
    cx.observe_global_in::<Revisions>(window, move |this, window, cx| {
        let next = cx.global::<Revisions>().0[scope as usize];
        if next != revision {
            revision = next;
            changed(this, window, cx);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Changes, ColorMode, Preferences, Scope, ThemeSource};

    fn assert_scopes(actual: [bool; Scope::ALL.len()], scopes: &[Scope]) {
        let mut expected = [false; Scope::ALL.len()];
        for scope in scopes {
            expected[*scope as usize] = true;
        }
        assert_eq!(actual, expected);
    }

    #[test]
    fn language_invalidates_all_text_scopes_without_changing_theme() {
        let before = Preferences::default();
        let after = Preferences {
            locale: crate::i18n::Locale::English,
            ..before.clone()
        };
        let changes = Changes::between(&before, &after);
        assert_scopes(
            changes.scopes,
            &[
                Scope::Sidebar,
                Scope::Player,
                Scope::DesktopLyrics,
                Scope::DynamicIsland,
                Scope::TaskbarLyrics,
                Scope::Shortcuts,
                Scope::WindowHeader,
                Scope::TimedText,
            ],
        );
        assert!(changes.refresh);
        assert!(!changes.theme);
        let unchanged = Changes::between(&after, &after);
        assert_eq!(unchanged.scopes, [false; Scope::ALL.len()]);
        assert!(!unchanged.refresh);
    }

    #[test]
    fn repository_changes_only_wake_the_lyric_owner() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.local_lyrics.enabled = true;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::LyricLibrary]);
        assert!(!changes.theme && !changes.refresh);

        let mut next = original.clone();
        next.lyric_exclusion.enabled = false;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::LyricExclusion]);
        assert!(!changes.theme && !changes.refresh);

        let mut next = original.clone();
        next.lyric_resolution.prefer_online = !original.lyric_resolution.prefer_online;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::LyricResolution]);
        assert!(!changes.theme && !changes.refresh);

        let mut next = original.clone();
        next.lyric_resolution.source_preference =
            sumi_application::application::assets::LyricSourcePreference::Qq;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::LyricResolution]);
        assert!(!changes.theme && !changes.refresh);

        let mut next = original.clone();
        next.lyric_processing.detect_background = false;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::LyricProcessing]);
        assert!(!changes.theme && !changes.refresh);
    }

    #[test]
    fn taskbar_settings_wake_the_surface_and_enabled_state_wakes_the_player() {
        let before = Preferences::default();
        let mut after = before.clone();
        after.taskbar_lyric.font_size = 17.;
        let changes = Changes::between(&before, &after);
        assert_scopes(changes.scopes, &[Scope::TaskbarLyrics]);

        after = before.clone();
        after.taskbar_lyric.enabled = true;
        let changes = Changes::between(&before, &after);
        assert_scopes(changes.scopes, &[Scope::Player, Scope::TaskbarLyrics]);
    }

    #[test]
    fn local_preview_and_track_layout_invalidate_only_their_owners() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.cover_ratio = 0.6;
        let changes = Changes::between(&original, &next);
        assert!(!changes.refresh);
        assert_scopes(changes.scopes, &[Scope::Player]);
        next = original.clone();
        next.desktop_lyric.weight = 900.;
        let changes = Changes::between(&original, &next);
        assert!(!changes.refresh);
        assert_scopes(changes.scopes, &[Scope::DesktopLyrics]);
        next = original.clone();
        next.dynamic_island.weight = 700.;
        let changes = Changes::between(&original, &next);
        assert!(!changes.refresh);
        assert_scopes(changes.scopes, &[Scope::DynamicIsland]);
        next = original.clone();
        next.compact_tracks = !next.compact_tracks;
        assert_scopes(
            Changes::between(&original, &next).scopes,
            &[Scope::TrackLayout],
        );
        next = original.clone();
        next.follow_cover_color = !next.follow_cover_color;
        assert!(!Changes::between(&original, &next).refresh);
        next.theme_source = ThemeSource::Cover;
        assert!(Changes::between(&original, &next).refresh);
    }

    #[test]
    fn player_subviews_receive_only_their_preference_domains() {
        let original = Preferences::default();
        type ChangeCase = (fn(&mut Preferences), &'static [Scope]);
        let cases: &[ChangeCase] = &[
            (
                |p| p.spectrum_enabled = !p.spectrum_enabled,
                &[Scope::Spectrum],
            ),
            (|p| p.spectrum_bar_width += 1, &[Scope::Spectrum]),
            (
                |p| p.spectrum_reverse = !p.spectrum_reverse,
                &[Scope::Spectrum],
            ),
            (
                |p| p.player_background = super::PlayerBackground::Fluid,
                &[Scope::Player, Scope::Spectrum],
            ),
            (
                |p| p.fluid_background.beat = !p.fluid_background.beat,
                &[Scope::Player, Scope::Spectrum],
            ),
            (|p| p.bar_lyrics = !p.bar_lyrics, &[Scope::TimedText]),
            (
                |p| p.bar_lyric_mode = super::BarLyricMode::Translation,
                &[Scope::TimedText],
            ),
            (
                |p| p.time_format = p.time_format.next(),
                &[Scope::TimedText],
            ),
            (
                |p| p.lyrics.translation = !p.lyrics.translation,
                &[Scope::Player, Scope::PlayerLyrics],
            ),
            (
                |p| p.lyrics.balanced_wrap = !p.lyrics.balanced_wrap,
                &[Scope::Player, Scope::PlayerLyrics],
            ),
            (
                |p| p.lyrics.float_animation = !p.lyrics.float_animation,
                &[Scope::Player, Scope::PlayerLyrics],
            ),
            (
                |p| p.lyrics.emphasize_effect = !p.lyrics.emphasize_effect,
                &[Scope::Player, Scope::PlayerLyrics],
            ),
            (
                |p| p.progress_tooltip = !p.progress_tooltip,
                &[Scope::SeekTooltip],
            ),
            (
                |p| p.progress_lyrics = !p.progress_lyrics,
                &[Scope::SeekTooltip],
            ),
        ];
        for (edit, scopes) in cases {
            let mut next = original.clone();
            edit(&mut next);
            let changes = Changes::between(&original, &next);
            assert_scopes(changes.scopes, scopes);
            assert!(!changes.refresh && !changes.theme);
        }
        let mut next = original.clone();
        next.snap_to_lyric = !next.snap_to_lyric;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[]);
        assert!(!changes.refresh && !changes.theme);
    }

    #[test]
    fn shared_player_dependencies_keep_all_affected_consumers() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.fonts.global = "Arial".into();
        assert_scopes(
            Changes::between(&original, &next).scopes,
            &[
                Scope::Player,
                Scope::DesktopLyrics,
                Scope::DynamicIsland,
                Scope::TaskbarLyrics,
                Scope::PlayerLyrics,
                Scope::TimedText,
            ],
        );

        let mut next = original.clone();
        next.lyric_offsets.set(
            &crate::service_adapter::state::Playback {
                media_id: Some("test-track".into()),
                ..Default::default()
            },
            100,
        );
        assert_scopes(
            Changes::between(&original, &next).scopes,
            &[
                Scope::Player,
                Scope::DesktopLyrics,
                Scope::DynamicIsland,
                Scope::TaskbarLyrics,
                Scope::PlayerLyrics,
                Scope::TimedText,
            ],
        );
    }

    #[test]
    fn combined_player_edits_preserve_each_consumer() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.spectrum_reverse = !next.spectrum_reverse;
        next.lyrics.translation = !next.lyrics.translation;
        next.time_format = next.time_format.next();
        assert_scopes(
            Changes::between(&original, &next).scopes,
            &[
                Scope::Player,
                Scope::Spectrum,
                Scope::PlayerLyrics,
                Scope::TimedText,
            ],
        );
    }

    #[test]
    fn sidebar_settings_do_not_wake_header_but_layout_changes_do() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.sidebar.hidden_keys.insert("/history".into());
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::Sidebar]);
        assert!(!changes.refresh && !changes.theme);

        next = original.clone();
        next.collapsed_sidebar = true;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::Sidebar, Scope::WindowHeader]);
    }

    #[test]
    fn motion_preferences_wake_only_their_declared_consumers() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.route_transition = super::RouteTransition::Zoom;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::RouteMotion]);
        assert!(!changes.refresh && !changes.theme);

        next = original.clone();
        next.seamless_transition = true;
        let changes = Changes::between(&original, &next);
        assert_scopes(changes.scopes, &[Scope::Player, Scope::RouteMotion]);
        assert!(!changes.refresh && !changes.theme);

        next = original.clone();
        next.reduce_motion = true;
        let changes = Changes::between(&original, &next);
        assert_scopes(
            changes.scopes,
            &[
                Scope::Sidebar,
                Scope::Player,
                Scope::DesktopLyrics,
                Scope::DynamicIsland,
                Scope::TaskbarLyrics,
                Scope::RouteMotion,
                Scope::WindowHeader,
                Scope::PlayerLyrics,
                Scope::TimedText,
                Scope::Spectrum,
            ],
        );
        assert!(changes.refresh);
        assert!(!changes.theme);
    }

    #[test]
    fn theme_motion_and_noop_keep_distinct_invalidation_contracts() {
        let original = Preferences::default();
        let unchanged = Changes::between(&original, &original);
        assert!(!unchanged.refresh);
        assert_eq!(unchanged.scopes, [false; Scope::ALL.len()]);
        let mut next = original.clone();
        next.color_mode = ColorMode::Dark;
        assert!(Changes::between(&original, &next).theme);
        next = original.clone();
        next.reduce_motion = true;
        let changed = Changes::between(&original, &next);
        assert!(changed.refresh);
        assert!(!changed.theme);
        next = original.clone();
        next.fonts.global = "Arial".into();
        let changed = Changes::between(&original, &next);
        assert!(changed.theme && changed.refresh);
        assert!(changed.scopes[Scope::DesktopLyrics as usize]);
    }

    #[test]
    fn wallpaper_parameters_wake_wallpaper_only_but_style_refreshes_theme() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.image_background.blur = 20.;
        let changed = Changes::between(&original, &next);
        assert_scopes(changed.scopes, &[Scope::Wallpaper]);
        assert!(!changed.theme && !changed.refresh);

        next = original.clone();
        next.appearance_style = super::AppearanceStyle::Image;
        let changed = Changes::between(&original, &next);
        assert_scopes(changed.scopes, &[Scope::Wallpaper]);
        assert!(changed.theme && changed.refresh);
    }
}

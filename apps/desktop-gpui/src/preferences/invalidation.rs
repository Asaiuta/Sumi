//! Preference consumers have independent revisions so coalesced edits cannot lose a wake.
use super::*;

#[derive(Clone, Copy)]
pub enum Scope {
    Shell,
    Player,
    DesktopLyrics,
    Shortcuts,
    LyricLibrary,
}

impl Scope {
    const ALL: [Self; 5] = [
        Self::Shell,
        Self::Player,
        Self::DesktopLyrics,
        Self::Shortcuts,
        Self::LyricLibrary,
    ];
}

#[derive(Default)]
pub(super) struct Revisions([u64; Scope::ALL.len()]);
impl Global for Revisions {}

pub(super) struct Changes {
    pub refresh: bool,
    pub theme: bool,
    scopes: [bool; Scope::ALL.len()],
}

impl Changes {
    pub fn between(a: &Preferences, b: &Preferences) -> Self {
        let fonts = a.fonts != b.fonts;
        let locale = a.locale != b.locale;
        let motion = a.reduce_motion != b.reduce_motion;
        let theme = fonts
            || a.color_mode != b.color_mode
            || a.theme_source != b.theme_source
            || a.custom_color != b.custom_color
            || a.global_tint != b.global_tint
            || (a.follow_cover_color != b.follow_cover_color
                && b.theme_source == ThemeSource::Cover);
        Self {
            refresh: theme || fonts || motion || locale,
            theme,
            scopes: Scope::ALL.map(|scope| match scope {
                Scope::Shell => {
                    locale
                        || a.route_fade != b.route_fade
                        || a.collapsed_sidebar != b.collapsed_sidebar
                        || a.media_sources_enabled != b.media_sources_enabled
                        || a.online_playlists != b.online_playlists
                        || a.sidebar_playlist_cover != b.sidebar_playlist_cover
                        || a.compact_tracks != b.compact_tracks
                }
                Scope::Player => {
                    locale
                        || fonts
                        || motion
                        || theme
                        || a.follow_cover_color != b.follow_cover_color
                        || a.bar_lyrics != b.bar_lyrics
                        || a.progress_tooltip != b.progress_tooltip
                        || a.progress_lyrics != b.progress_lyrics
                        || a.snap_to_lyric != b.snap_to_lyric
                        || a.time_format != b.time_format
                        || a.auto_center_cover != b.auto_center_cover
                        || a.auto_immersive != b.auto_immersive
                        || a.spectrum_enabled != b.spectrum_enabled
                        || a.spectrum_bar_width != b.spectrum_bar_width
                        || a.spectrum_reverse != b.spectrum_reverse
                        || a.player_background != b.player_background
                        || a.fullscreen_cover != b.fullscreen_cover
                        || a.cover_ratio != b.cover_ratio
                        || a.lyrics != b.lyrics
                        || a.lyric_offsets != b.lyric_offsets
                        || a.desktop_lyric.enabled != b.desktop_lyric.enabled
                }
                Scope::DesktopLyrics => {
                    locale
                        || fonts
                        || motion
                        || a.desktop_lyric != b.desktop_lyric
                        || a.lyric_offsets != b.lyric_offsets
                }
                Scope::Shortcuts => {
                    locale
                        || a.shortcuts != b.shortcuts
                        || a.global_shortcuts != b.global_shortcuts
                        || a.global_enabled != b.global_enabled
                }
                Scope::LyricLibrary => a.local_lyrics != b.local_lyrics,
            }),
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

    #[test]
    fn language_invalidates_all_text_scopes_without_changing_theme() {
        let before = Preferences::default();
        let after = Preferences {
            locale: crate::i18n::Locale::English,
            ..before.clone()
        };
        let changes = Changes::between(&before, &after);
        assert_eq!(changes.scopes, [true, true, true, true, false]);
        assert!(changes.refresh);
        assert!(!changes.theme);
        let unchanged = Changes::between(&after, &after);
        assert_eq!(unchanged.scopes, [false; 5]);
        assert!(!unchanged.refresh);
    }

    #[test]
    fn repository_changes_only_wake_the_lyric_owner() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.local_lyrics.enabled = true;
        let changes = Changes::between(&original, &next);
        assert_eq!(changes.scopes, [false, false, false, false, true]);
        assert!(!changes.theme && !changes.refresh);
    }

    #[test]
    fn local_preview_does_not_refresh_unrelated_surfaces() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.cover_ratio = 0.6;
        let changes = Changes::between(&original, &next);
        assert!(!changes.refresh);
        assert_eq!(changes.scopes, [false, true, false, false, false]);
        next = original.clone();
        next.desktop_lyric.weight = 900.;
        let changes = Changes::between(&original, &next);
        assert!(!changes.refresh);
        assert_eq!(changes.scopes, [false, false, true, false, false]);
        next = original.clone();
        next.compact_tracks = !next.compact_tracks;
        assert_eq!(
            Changes::between(&original, &next).scopes,
            [true, false, false, false, false]
        );
        next = original.clone();
        next.follow_cover_color = !next.follow_cover_color;
        assert!(!Changes::between(&original, &next).refresh);
        next.theme_source = ThemeSource::Cover;
        assert!(Changes::between(&original, &next).refresh);
    }

    #[test]
    fn theme_motion_and_noop_keep_distinct_invalidation_contracts() {
        let original = Preferences::default();
        let unchanged = Changes::between(&original, &original);
        assert!(!unchanged.refresh);
        assert_eq!(unchanged.scopes, [false; 5]);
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
}

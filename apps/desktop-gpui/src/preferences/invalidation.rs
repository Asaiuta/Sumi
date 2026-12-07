//! Preference consumers have independent revisions so coalesced edits cannot lose a wake.
use super::*;

#[derive(Clone, Copy)]
pub enum Scope {
    Shell,
    Player,
    DesktopLyrics,
    Shortcuts,
    LyricLibrary,
    LyricExclusion,
    LyricResolution,
    RouteMotion,
    RouteContent,
}

impl Scope {
    const ALL: [Self; 9] = [
        Self::Shell,
        Self::Player,
        Self::DesktopLyrics,
        Self::Shortcuts,
        Self::LyricLibrary,
        Self::LyricExclusion,
        Self::LyricResolution,
        Self::RouteMotion,
        Self::RouteContent,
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
    FollowCover,
    Motion,
    SharedElements,
    Shell,
    Player,
    Lyrics,
    DesktopLyrics,
    Shortcuts,
    LyricLibrary,
    LyricExclusion,
    LyricResolution,
    RouteMotion,
    RouteContent,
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
                    Scope::Shell,
                    Scope::Player,
                    Scope::DesktopLyrics,
                    Scope::Shortcuts,
                ]
            }
            Impact::Fonts => {
                self.theme = true;
                self.refresh = true;
                &[Scope::Player, Scope::DesktopLyrics]
            }
            Impact::Theme => {
                self.theme = true;
                self.refresh = true;
                &[Scope::Player]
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
                    Scope::Shell,
                    Scope::Player,
                    Scope::DesktopLyrics,
                    Scope::RouteMotion,
                ]
            }
            Impact::SharedElements => &[Scope::RouteMotion, Scope::Player],
            Impact::Shell => &[Scope::Shell],
            Impact::RouteMotion => &[Scope::RouteMotion],
            Impact::RouteContent => &[Scope::RouteContent],
            Impact::Player => &[Scope::Player],
            Impact::Lyrics => &[Scope::Player, Scope::DesktopLyrics],
            Impact::DesktopLyrics => {
                if a.desktop_lyric.enabled != b.desktop_lyric.enabled {
                    self.scopes[Scope::Player as usize] = true;
                }
                &[Scope::DesktopLyrics]
            }
            Impact::Shortcuts => &[Scope::Shortcuts],
            Impact::LyricLibrary => &[Scope::LyricLibrary],
            Impact::LyricExclusion => &[Scope::LyricExclusion],
            Impact::LyricResolution => &[Scope::LyricResolution],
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

    #[test]
    fn language_invalidates_all_text_scopes_without_changing_theme() {
        let before = Preferences::default();
        let after = Preferences {
            locale: crate::i18n::Locale::English,
            ..before.clone()
        };
        let changes = Changes::between(&before, &after);
        assert_eq!(
            changes.scopes,
            [true, true, true, true, false, false, false, false, false]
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
        assert_eq!(
            changes.scopes,
            [false, false, false, false, true, false, false, false, false]
        );
        assert!(!changes.theme && !changes.refresh);

        let mut next = original.clone();
        next.lyric_exclusion.enabled = false;
        let changes = Changes::between(&original, &next);
        assert_eq!(
            changes.scopes,
            [false, false, false, false, false, true, false, false, false]
        );
        assert!(!changes.theme && !changes.refresh);

        let mut next = original.clone();
        next.lyric_resolution.prefer_online = !original.lyric_resolution.prefer_online;
        let changes = Changes::between(&original, &next);
        assert_eq!(
            changes.scopes,
            [false, false, false, false, false, false, true, false, false]
        );
        assert!(!changes.theme && !changes.refresh);
    }

    #[test]
    fn local_preview_does_not_refresh_unrelated_surfaces() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.cover_ratio = 0.6;
        let changes = Changes::between(&original, &next);
        assert!(!changes.refresh);
        assert_eq!(
            changes.scopes,
            [false, true, false, false, false, false, false, false, false]
        );
        next = original.clone();
        next.desktop_lyric.weight = 900.;
        let changes = Changes::between(&original, &next);
        assert!(!changes.refresh);
        assert_eq!(
            changes.scopes,
            [false, false, true, false, false, false, false, false, false]
        );
        next = original.clone();
        next.compact_tracks = !next.compact_tracks;
        assert_eq!(
            Changes::between(&original, &next).scopes,
            [false, false, false, false, false, false, false, false, true]
        );
        next = original.clone();
        next.follow_cover_color = !next.follow_cover_color;
        assert!(!Changes::between(&original, &next).refresh);
        next.theme_source = ThemeSource::Cover;
        assert!(Changes::between(&original, &next).refresh);
    }

    #[test]
    fn sidebar_layout_changes_wake_shell_consumers_only() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.sidebar.hidden_keys.insert("/history".into());
        let changes = Changes::between(&original, &next);
        assert_eq!(
            changes.scopes,
            [true, false, false, false, false, false, false, false, false]
        );
        assert!(!changes.refresh && !changes.theme);
    }

    #[test]
    fn motion_preferences_wake_only_their_declared_consumers() {
        let original = Preferences::default();
        let mut next = original.clone();
        next.route_transition = super::RouteTransition::Zoom;
        let changes = Changes::between(&original, &next);
        assert_eq!(
            changes.scopes,
            [false, false, false, false, false, false, false, true, false]
        );
        assert!(!changes.refresh && !changes.theme);

        next = original.clone();
        next.seamless_transition = true;
        let changes = Changes::between(&original, &next);
        assert_eq!(
            changes.scopes,
            [false, true, false, false, false, false, false, true, false]
        );
        assert!(!changes.refresh && !changes.theme);

        next = original.clone();
        next.reduce_motion = true;
        let changes = Changes::between(&original, &next);
        assert_eq!(
            changes.scopes,
            [true, true, true, false, false, false, false, true, false]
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
}

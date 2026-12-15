use gpui_kit::component::{ActiveTheme, ThemeMode};
use gpui_kit::*;

pub mod tokens;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub page: u32,
    pub ink: u32,
    pub muted: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub border: u32,
    pub panel: u32,
    pub surface: u32,
    pub bright: u32,
}
impl Global for Colors {}
#[derive(Default)]
struct CoverColor(Option<u32>);
impl Global for CoverColor {}
#[derive(Default)]
struct WallpaperColor(Option<u32>);
impl Global for WallpaperColor {}

pub fn colors(cx: &App) -> Colors {
    cx.try_global::<Colors>()
        .copied()
        .unwrap_or_else(|| neutral(cx.theme().mode == ThemeMode::Dark))
}

pub fn update_cover(color: Option<u32>, cx: &mut App) {
    if cx.try_global::<CoverColor>().and_then(|v| v.0) == color {
        return;
    }
    cx.set_global(CoverColor(color));
    let preferences = cx.global::<crate::preferences::Preferences>();
    if wallpaper_active(cx) {
        return;
    }
    if preferences.theme_source == crate::preferences::ThemeSource::Cover
        && preferences.follow_cover_color
    {
        let dark = cx.theme().mode == ThemeMode::Dark;
        let palette = generate(dark, color, preferences.global_tint);
        if palette != colors(cx) {
            apply_palette(dark, palette, cx);
            cx.refresh_windows();
        }
    }
}

/// Records the color extracted from the loaded main-window wallpaper.
///
/// A missing color means the image is not currently usable. The wallpaper
/// owner calls this after each load/clear result; an active image forces the
/// effective theme to dark and tinted while leaving saved preferences intact.
pub fn update_wallpaper(color: Option<u32>, cx: &mut App) {
    let was_active = wallpaper_active(cx);
    let changed = cx.try_global::<WallpaperColor>().and_then(|value| value.0) != color;
    if !changed {
        return;
    }
    cx.set_global(WallpaperColor(color));
    let Some((mode, is_image)) =
        cx.try_global::<crate::preferences::Preferences>()
            .map(|preferences| {
                (
                    preferences.color_mode,
                    preferences.appearance_style == crate::preferences::AppearanceStyle::Image,
                )
            })
    else {
        return;
    };
    if was_active || (is_image && color.is_some()) {
        apply(mode, cx);
        cx.refresh_windows();
    }
}

/// Returns whether a successfully loaded wallpaper is the current appearance.
pub fn wallpaper_active(cx: &App) -> bool {
    cx.try_global::<crate::preferences::Preferences>()
        .is_some_and(|preferences| {
            preferences.appearance_style == crate::preferences::AppearanceStyle::Image
                && cx
                    .try_global::<WallpaperColor>()
                    .and_then(|value| value.0)
                    .is_some()
        })
}

fn generate(dark: bool, source: Option<u32>, tint: bool) -> Colors {
    use material_colors::{color::Argb, palette::CorePalette};
    let mut colors = neutral(dark);
    let Some(source) = source else {
        return colors;
    };
    let palette = CorePalette::of(Argb::new(
        255,
        (source >> 16) as u8,
        (source >> 8) as u8,
        source as u8,
    ));
    let tone = |level| {
        let c = palette.secondary.tone(level);
        (u32::from(c.red) << 16) | (u32::from(c.green) << 8) | u32::from(c.blue)
    };
    colors.accent = tone(if dark { 90 } else { 10 });
    colors.on_accent = tone(if dark { 10 } else { 100 });
    if tint {
        colors.page = tone(if dark { 20 } else { 94 });
        colors.surface = tone(if dark { 25 } else { 86 });
        colors.panel = tone(if dark { 16 } else { 92 });
        colors.bright = tone(if dark { 40 } else { 95 });
        colors.ink = colors.accent;
        colors.muted = tone(if dark { 70 } else { 30 });
        colors.border = tone(if dark { 25 } else { 80 });
    }
    colors
}

fn neutral(dark: bool) -> Colors {
    if dark {
        Colors {
            page: 0x101014,
            ink: 0xe4e4e7,
            muted: 0xa1a1aa,
            accent: 0xf4f4f5,
            on_accent: 0x18181b,
            border: 0x2e2e33,
            panel: 0x18181c,
            surface: 0x27272a,
            bright: 0x48484e,
        }
    } else {
        Colors {
            page: 0xf6f6f6,
            ink: 0x18181b,
            muted: 0x71717a,
            accent: 0x18181b,
            on_accent: tokens::WHITE,
            border: 0xe4e4e7,
            panel: tokens::WHITE,
            surface: 0xfafafb,
            bright: tokens::WHITE,
        }
    }
}

fn effective_dark(
    mode: crate::preferences::ColorMode,
    system_dark: bool,
    wallpaper_active: bool,
) -> bool {
    wallpaper_active
        || match mode {
            crate::preferences::ColorMode::Light => false,
            crate::preferences::ColorMode::Dark => true,
            crate::preferences::ColorMode::System => system_dark,
        }
}

fn effective_tint(global_tint: bool, wallpaper_active: bool) -> bool {
    wallpaper_active || global_tint
}

fn cover_source_color(
    wallpaper_active: bool,
    follow_cover_color: bool,
    wallpaper_color: Option<u32>,
    cover_color: Option<u32>,
) -> Option<u32> {
    if wallpaper_active {
        wallpaper_color
    } else if follow_cover_color {
        cover_color
    } else {
        None
    }
}

pub fn apply(mode: crate::preferences::ColorMode, cx: &mut App) {
    let wallpaper_active = wallpaper_active(cx);
    let dark = effective_dark(
        mode,
        matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
        wallpaper_active,
    );
    let preferences = cx.global::<crate::preferences::Preferences>();
    use crate::preferences::ThemeSource;
    let source = match preferences.theme_source {
        ThemeSource::Default => Some(tokens::DEFAULT_PRIMARY),
        ThemeSource::Custom => Some(preferences.custom_color),
        ThemeSource::Cover => cover_source_color(
            wallpaper_active,
            preferences.follow_cover_color,
            cx.try_global::<WallpaperColor>().and_then(|value| value.0),
            cx.try_global::<CoverColor>().and_then(|value| value.0),
        ),
        ThemeSource::Neutral => None,
    };
    let tint = effective_tint(preferences.global_tint, wallpaper_active);
    apply_palette(dark, generate(dark, source, tint), cx);
}

pub fn window_panel(cx: &App) -> Hsla {
    let colors = colors(cx);
    if wallpaper_active(cx) {
        let mut color: Hsla = rgb(colors.bright).into();
        color.a = 0.22;
        color
    } else {
        rgb(colors.panel).into()
    }
}

pub fn window_footer(cx: &App) -> Hsla {
    let colors = colors(cx);
    if wallpaper_active(cx) {
        let mut color: Hsla = rgb(colors.bright).into();
        color.a = 0.7;
        color
    } else {
        rgb(colors.panel).into()
    }
}

fn apply_palette(dark: bool, palette: Colors, cx: &mut App) {
    use gpui_kit::component::Theme;

    cx.set_global(palette);
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let colors = colors(cx);
    let family = app_font(cx).family;
    Theme::update(cx, |theme| {
        theme.font_family = family;
        theme.font_size = px(16.);
        theme.background = rgb(colors.page).into();
        theme.foreground = rgb(colors.ink).into();
        theme.primary = rgb(colors.accent).into();
        theme.primary_foreground = rgb(colors.on_accent).into();
        theme.popover = rgb(colors.surface).into();
        theme.popover_foreground = rgb(colors.ink).into();
        theme.muted_foreground = rgb(colors.muted).into();
    });
}

pub fn compact_layout(width: f32) -> bool {
    width <= 1023.98
}

pub fn narrow_sidebar(width: f32) -> bool {
    width <= 1199.98
}

pub fn sidebar_width(width: f32, collapsed: bool) -> f32 {
    if narrow_sidebar(width) || collapsed {
        64.
    } else {
        240.
    }
}

pub fn app_font(cx: &App) -> Font {
    cx.global::<crate::preferences::fonts::ResolvedFonts>()
        .app
        .clone()
}

pub fn circle(
    id: impl Into<ElementId>,
    label: &str,
    icon: crate::assets::Icon,
    diameter: f32,
    color: u32,
) -> crate::controls::ActionButton {
    crate::controls::ActionButton::new(id, label, icon, diameter, color)
}
pub fn cover(edge: f32, radius: f32) -> Div {
    div()
        .size(px(edge))
        .flex_shrink_0()
        .rounded(px(radius))
        .overflow_hidden()
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(tokens::player::COVER_TOP), 0.),
            linear_color_stop(rgb(tokens::player::COVER_BOTTOM), 1.),
        ))
        .flex()
        .items_center()
        .justify_center()
        .child(img("song.jpg").size(px(edge)).rounded(px(radius)))
}

#[cfg(test)]
mod tests {
    use super::{cover_source_color, effective_dark, effective_tint, generate, neutral};
    use crate::preferences::ColorMode;
    #[test]
    fn palette_matches_installed_next_in_both_modes() {
        for (dark, expected) in [
            (
                true,
                [
                    0xdbe2f9, 0x141b2c, 0x293041, 0x202839, 0x343b4d, 0x575e71, 0xa4abc0, 0x343b4d,
                ],
            ),
            (
                false,
                [
                    0x141b2c, 0xffffff, 0xe9edff, 0xe1e8ff, 0xd0d7ed, 0xedf0ff, 0x3f4759, 0xbfc6dc,
                ],
            ),
        ] {
            let c = generate(dark, Some(0x5b8def), true);
            assert_eq!(
                [
                    c.accent,
                    c.on_accent,
                    c.page,
                    c.panel,
                    c.surface,
                    c.bright,
                    c.muted,
                    c.border
                ],
                expected
            );
            assert_eq!(generate(dark, None, true).page, neutral(dark).page);
        }
        assert_eq!(generate(true, Some(0xfe7971), false).accent, 0xffdad6);
        assert_eq!(generate(false, Some(0xfe7971), false).accent, 0x2c1513);
    }

    #[test]
    fn loaded_wallpaper_overrides_saved_mode_and_tint_only_effectively() {
        assert!(effective_dark(ColorMode::Light, false, true));
        assert!(effective_dark(ColorMode::System, false, true));
        assert!(!effective_dark(ColorMode::Light, true, false));
        assert!(effective_tint(false, true));
        assert!(!effective_tint(false, false));
        assert!(effective_tint(true, false));
        assert_eq!(
            cover_source_color(true, true, Some(0x123456), Some(0xabcdef)),
            Some(0x123456)
        );
        assert_eq!(
            cover_source_color(false, true, Some(0x123456), Some(0xabcdef)),
            Some(0xabcdef)
        );
        assert_eq!(
            cover_source_color(false, false, Some(0x123456), Some(0xabcdef)),
            None
        );
    }
}

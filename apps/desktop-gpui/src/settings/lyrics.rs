use super::*;
use crate::preferences::LyricStyle;

#[derive(Clone, Copy)]
enum Range {
    Size,
    Secondary,
    Weight,
    Position,
    Opacity,
    Mass,
    Damping,
    Stiffness,
    FadeWidth,
}
impl Range {
    const ALL: [Self; 9] = [
        Self::Size,
        Self::Secondary,
        Self::Weight,
        Self::Position,
        Self::Opacity,
        Self::Mass,
        Self::Damping,
        Self::Stiffness,
        Self::FadeWidth,
    ];
    fn spec(self) -> (&'static str, &'static str, f32, f32, f32) {
        match self {
            Self::Size => (
                "settings.font_size_924",
                "settings.main_lyric_text_size",
                12.,
                80.,
                1.,
            ),
            Self::Secondary => (
                "settings.translation_font_size",
                "settings.used_when_following_main_size_is_off",
                12.,
                48.,
                1.,
            ),
            Self::Weight => (
                "settings.font_weight_928",
                "settings.lyric_text_weight",
                100.,
                900.,
                100.,
            ),
            Self::Position => (
                "settings.align_position",
                "settings.vertical_position_of_active_line_0_top_1_bottom",
                0.1,
                0.9,
                0.01,
            ),
            Self::Opacity => (
                "settings.inactive_opacity",
                "settings.base_opacity_for_non_active_lines_also_applied_to_translations",
                0.,
                1.,
                0.01,
            ),
            Self::Mass => (
                "settings.mass",
                "settings.higher_values_make_motion_sluggish_with_more_inertia",
                0.1,
                5.,
                0.1,
            ),
            Self::Damping => (
                "settings.damping",
                "settings.higher_values_decay_oscillation_faster_smoother_motion",
                1.,
                50.,
                0.5,
            ),
            Self::FadeWidth => (
                "settings.fade_width",
                "settings.gradient_width_ratio_for_word_highlight_mask",
                0.1,
                1.,
                0.1,
            ),
            Self::Stiffness => (
                "settings.stiffness",
                "settings.higher_values_make_spring_snap_back_faster",
                10.,
                300.,
                5.,
            ),
        }
    }
    fn value(self, p: &LyricStyle) -> f32 {
        match self {
            Self::Size => p.font_size,
            Self::Secondary => p.secondary_size,
            Self::Weight => p.weight,
            Self::Position => p.align_position,
            Self::Opacity => p.inactive_opacity,
            Self::Mass => p.mass,
            Self::Damping => p.damping,
            Self::Stiffness => p.stiffness,
            Self::FadeWidth => p.word_fade_width,
        }
    }
    fn set(self, p: &mut LyricStyle, value: f32) {
        if matches!(self, Self::Mass | Self::Damping | Self::Stiffness) {
            p.spring_preset = crate::preferences::LyricStyle::CUSTOM_SPRING;
        }
        match self {
            Self::Size => p.font_size = value,
            Self::Secondary => p.secondary_size = value,
            Self::Weight => p.weight = value,
            Self::Position => p.align_position = value,
            Self::Opacity => p.inactive_opacity = value,
            Self::Mass => p.mass = value,
            Self::Damping => p.damping = value,
            Self::Stiffness => p.stiffness = value,
            Self::FadeWidth => p.word_fade_width = value,
        }
    }
}
pub(super) struct Ranges {
    sliders: Vec<super::slider::PreferenceSlider>,
}
impl Ranges {
    pub fn sync(&self, window: &mut Window, cx: &mut App) {
        let style = cx.global::<Preferences>().lyrics;
        for field in Range::ALL {
            let state = &self.sliders[field as usize].state;
            let value = field.value(&style);
            super::slider::sync(state, value, window, cx);
        }
    }
    pub fn new(cx: &mut Context<SettingsView>) -> Self {
        let mut sliders = Vec::new();
        for field in Range::ALL {
            let (_, _, min, max, step) = field.spec();
            let spring = matches!(field, Range::Mass | Range::Damping | Range::Stiffness);
            sliders.push(super::slider::PreferenceSlider::new(
                cx,
                [min, max, step],
                move |p| (field.value(&p.lyrics), p.lyrics.spring_preset),
                |(value, _)| value,
                move |p, edit| match edit {
                    super::slider::PreferenceSliderEdit::Preview(value)
                    | super::slider::PreferenceSliderEdit::Commit(value) => {
                        field.set(&mut p.lyrics, value)
                    }
                    super::slider::PreferenceSliderEdit::Cancel((value, preset)) => {
                        field.set(&mut p.lyrics, value);
                        if spring {
                            p.lyrics.spring_preset = preset;
                        }
                    }
                },
            ));
        }
        Self { sliders }
    }
}
impl SettingsView {
    fn lyric_range(&self, field: Range, window: &mut Window, cx: &mut App) -> SettingRow {
        let (label, description, _, _, _) = field.spec();
        let state = &self.lyric_ranges.sliders[field as usize].state;
        let marks: &[f32] = match field {
            Range::Size => &[12., 48., 80.],
            Range::Secondary => &[12., 24., 48.],
            Range::Weight => &[100., 400., 700., 900.],
            Range::Position => &[0.1, 0.35, 0.9],
            Range::Opacity => &[0., 0.2, 1.],
            Range::Mass => &[0.1, 0.9, 5.],
            Range::Damping => &[1., 15., 50.],
            Range::Stiffness => &[10., 90., 300.],
            Range::FadeWidth => &[0.1, 0.5, 1.],
        };
        let style = cx.global::<Preferences>().lyrics;
        let preset_parameter = matches!(field, Range::Mass | Range::Damping | Range::Stiffness);
        let preset_disabled = preset_parameter
            && style.spring_preset != crate::preferences::LyricStyle::CUSTOM_SPRING;
        let disabled =
            preset_disabled || (matches!(field, Range::Secondary) && style.secondary_follows);
        self.lazy_row(
            label,
            crate::i18n::text(description),
            |_window, _cx| {
                super::slider::SettingSlider::new(state, crate::i18n::text(label), marks)
                    .scaled(self.scale)
                    .disabled(disabled)
                    .disabled_opacity(if preset_parameter { 1. } else { 0.4 })
            },
            cx,
            window,
        )
        .dimmed(preset_disabled)
    }
    pub(super) fn lyrics(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let content = self.section(
            "settings.content_style",
            [
                self.toggle(
                    "lyric-adaptive",
                    (
                        "settings.adaptive_font_size",
                        crate::tr!("settings.adjust_lyric_size_with_window_height"),
                    ),
                    |p| p.lyrics.adaptive_size,
                    |p, v| p.lyrics.adaptive_size = v,
                    window,
                    cx,
                ),
                self.lyric_range(Range::Size, window, cx),
                self.toggle(
                    "lyric-follow",
                    (
                        "settings.follow_main_lyric_font_size",
                        crate::tr!("settings.use_half_the_main_lyric_font_size"),
                    ),
                    |p| p.lyrics.secondary_follows,
                    |p, v| p.lyrics.secondary_follows = v,
                    window,
                    cx,
                ),
                self.lyric_range(Range::Secondary, window, cx),
                self.lyric_range(Range::Weight, window, cx),
                self.toggle(
                    "lyric-translation",
                    (
                        "settings.show_translation",
                        crate::tr!("settings.display_translated_lyrics"),
                    ),
                    |p| p.lyrics.translation,
                    |p, v| p.lyrics.translation = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-romanization",
                    (
                        "settings.show_line_romanization",
                        crate::tr!("settings.display_romanized_lyrics_for_each_line"),
                    ),
                    |p| p.lyrics.romanization,
                    |p, v| p.lyrics.romanization = v,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        let alignment = self.lazy_row(
            "settings.lyric_alignment",
            crate::tr!("settings.horizontal_alignment_for_fullscreen_lyrics"),
            |_window, cx| {
                crate::select_field::SelectField::new(
                    "lyric-align",
                    crate::tr!("settings.lyric_alignment"),
                    &[
                        crate::tr!("settings.left_aligned"),
                        crate::tr!("settings.center"),
                        crate::tr!("settings.right_aligned"),
                    ],
                    cx.global::<Preferences>().lyrics.alignment.index(),
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| {
                    if let Some(alignment) = crate::preferences::LyricAlignment::from_index(index) {
                        preferences::change(cx, |p| p.lyrics.alignment = alignment);
                    }
                })
            },
            cx,
            window,
        );
        let effects = self.section(
            "settings.display_effects",
            [
                alignment,
                self.toggle(
                    "lyric-scale",
                    (
                        "settings.lyric_scale",
                        crate::tr!(
                            "settings.scale_down_inactive_lines_slightly_to_highlight_current_line"
                        ),
                    ),
                    |p| p.lyrics.scale,
                    |p, v| p.lyrics.scale = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-word",
                    (
                        "settings.word_highlight",
                        crate::tr!("settings.show_word_by_word_lyric_highlight_progress"),
                    ),
                    |p| p.lyrics.word_highlight,
                    |p, v| p.lyrics.word_highlight = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-hide",
                    (
                        "settings.hide_passed_lines",
                        crate::tr!("settings.auto_hide_lyrics_lines_that_have_been_played"),
                    ),
                    |p| p.lyrics.hide_played,
                    |p, v| p.lyrics.hide_played = v,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        let spring = self.section(
            "settings.spring_animation",
            [
                self.lazy_row(
                    "settings.spring_preset",
                    crate::tr!("settings.physics_preset_for_lyric_scroll_spring_animation"),
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "lyric-spring",
                            crate::tr!("settings.spring_preset"),
                            &[
                                crate::tr!("collections.default"),
                                crate::tr!("settings.smoother"),
                                crate::tr!("settings.fast_responsive"),
                                crate::tr!("settings.jello"),
                                crate::tr!("settings.heavy_slow"),
                                crate::tr!("settings.no_bounce"),
                                crate::tr!("player.custom"),
                            ],
                            cx.global::<Preferences>().lyrics.spring_preset,
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            preferences::change(cx, |p| p.lyrics.set_spring_preset(index))
                        })
                    },
                    cx,
                    window,
                ),
                self.lyric_range(Range::Mass, window, cx),
                self.lyric_range(Range::Damping, window, cx),
                self.lyric_range(Range::Stiffness, window, cx),
            ],
            cx,
        );
        let layout = self.section(
            "settings.layout_opacity",
            [
                self.lyric_range(Range::Position, window, cx),
                self.lyric_range(Range::FadeWidth, window, cx),
                self.lyric_range(Range::Opacity, window, cx),
            ],
            cx,
        );
        vec![
            self.lyric_repository(window, cx),
            content,
            effects,
            spring,
            layout,
        ]
    }
}

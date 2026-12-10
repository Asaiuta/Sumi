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
    fn spec(self) -> (Setting, f32, f32, f32) {
        match self {
            Self::Size => (settings::FONT_SIZE, 12., 80., 1.),
            Self::Secondary => (settings::TRANSLATION_FONT_SIZE, 12., 48., 1.),
            Self::Weight => (settings::FONT_WEIGHT, 100., 900., 100.),
            Self::Position => (settings::ALIGN_POSITION, 0.1, 0.9, 0.01),
            Self::Opacity => (settings::INACTIVE_OPACITY, 0., 1., 0.01),
            Self::Mass => (settings::MASS, 0.1, 5., 0.1),
            Self::Damping => (settings::DAMPING, 1., 50., 0.5),
            Self::FadeWidth => (settings::FADE_WIDTH, 0.1, 1., 0.1),
            Self::Stiffness => (settings::STIFFNESS, 10., 300., 5.),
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
            let (_, min, max, step) = field.spec();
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
        let (setting, _, _, _) = field.spec();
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
        self.row(
            setting,
            |_window, _cx| {
                super::slider::SettingSlider::new(state, crate::i18n::text(setting.key), marks)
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
        self.lyric_ranges.sync(window, cx);
        let content = self.section(
            "settings.content_style",
            [
                self.toggle(
                    "lyric-adaptive",
                    settings::ADAPTIVE_FONT_SIZE,
                    |p| p.lyrics.adaptive_size,
                    |p, v| p.lyrics.adaptive_size = v,
                    window,
                    cx,
                ),
                self.lyric_range(Range::Size, window, cx),
                self.toggle(
                    "lyric-follow",
                    settings::FOLLOW_MAIN_LYRIC_FONT_SIZE,
                    |p| p.lyrics.secondary_follows,
                    |p, v| p.lyrics.secondary_follows = v,
                    window,
                    cx,
                ),
                self.lyric_range(Range::Secondary, window, cx),
                self.lyric_range(Range::Weight, window, cx),
                self.row(
                    settings::LYRIC_BLEND_MODE,
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "lyric-blend-mode",
                            crate::i18n::text(settings::LYRIC_BLEND_MODE.key),
                            &[
                                crate::tr!("settings.lyric_blend_normal"),
                                crate::tr!("settings.lyric_blend_screen"),
                                crate::tr!("settings.lyric_blend_plus_lighter"),
                            ],
                            cx.global::<Preferences>().lyrics.blend_mode.index(),
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            if let Some(mode) =
                                crate::preferences::LyricBlendMode::from_index(index)
                            {
                                preferences::change(cx, |p| p.lyrics.blend_mode = mode);
                            }
                        })
                    },
                    cx,
                    window,
                ),
                self.toggle(
                    "lyric-translation",
                    settings::SHOW_TRANSLATION,
                    |p| p.lyrics.translation,
                    |p, v| p.lyrics.translation = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-show-ruby",
                    settings::SHOW_RUBY,
                    |p| p.lyrics.show_ruby,
                    |p, visible| p.lyrics.show_ruby = visible,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-romanization",
                    settings::SHOW_LINE_ROMANIZATION,
                    |p| p.lyrics.romanization,
                    |p, v| p.lyrics.romanization = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-word-romanization",
                    settings::SHOW_WORD_ROMANIZATION,
                    |p| p.lyrics.show_word_romanization,
                    |p, visible| p.lyrics.show_word_romanization = visible,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        let alignment = self.row(
            settings::LYRIC_ALIGNMENT,
            |_window, cx| {
                crate::select_field::SelectField::new(
                    "lyric-align",
                    crate::i18n::text(settings::LYRIC_ALIGNMENT.key),
                    &[
                        crate::tr!("settings.auto"),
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
                    settings::LYRIC_SCALE,
                    |p| p.lyrics.scale,
                    |p, v| p.lyrics.scale = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-background-always-below",
                    settings::BACKGROUND_ALWAYS_BELOW,
                    |p| p.lyrics.background_always_below,
                    |p, enabled| p.lyrics.background_always_below = enabled,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-balanced-wrap",
                    settings::BALANCED_WRAP,
                    |p| p.lyrics.balanced_wrap,
                    |p, enabled| p.lyrics.balanced_wrap = enabled,
                    window,
                    cx,
                ),
                self.toggle(
                    "main-auto-timing",
                    settings::MAIN_AUTO_TIMING,
                    |p| p.lyrics.auto_timing,
                    |p, v| p.lyrics.auto_timing = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-word",
                    settings::WORD_HIGHLIGHT,
                    |p| p.lyrics.word_highlight,
                    |p, v| p.lyrics.word_highlight = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-float-animation",
                    settings::FLOAT_ANIMATION,
                    |p| p.lyrics.float_animation,
                    |p, enabled| p.lyrics.float_animation = enabled,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-emphasize-effect",
                    settings::EMPHASIZE_EFFECT,
                    |p| p.lyrics.emphasize_effect,
                    |p, enabled| p.lyrics.emphasize_effect = enabled,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-blur",
                    settings::ENABLE_BLUR,
                    |p| p.lyrics.blur,
                    |p, enabled| p.lyrics.blur = enabled,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-hide",
                    settings::HIDE_PASSED_LINES,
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
                self.row(
                    settings::SPRING_PRESET,
                    |_window, cx| {
                        crate::select_field::SelectField::new(
                            "lyric-spring",
                            crate::i18n::text(settings::SPRING_PRESET.key),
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
        let resolution_dialog = self.lyric_resolution.clone();
        let preference = cx
            .global::<Preferences>()
            .lyric_resolution
            .source_preference;
        let source_options =
            sumi_application::application::assets::LyricSourcePreference::ALL.map(|mode| {
                let key = match mode {
                    sumi_application::application::assets::LyricSourcePreference::Auto => {
                        "settings.lyric_source_preference_auto"
                    }
                    sumi_application::application::assets::LyricSourcePreference::Qq => {
                        "settings.lyric_source_preference_qq"
                    }
                    sumi_application::application::assets::LyricSourcePreference::Kugou => {
                        "settings.lyric_source_preference_kugou"
                    }
                    sumi_application::application::assets::LyricSourcePreference::Ncm => {
                        "settings.lyric_source_preference_ncm"
                    }
                    sumi_application::application::assets::LyricSourcePreference::Track => {
                        "settings.lyric_source_preference_track"
                    }
                };
                crate::i18n::text(key).to_owned()
            });
        let lyric_source_preference = self.row(
            settings::LYRIC_SOURCE_PREFERENCE,
            move |_window, _cx| {
                crate::select_field::SelectField::new(
                    "lyric-source-preference",
                    crate::i18n::text(settings::LYRIC_SOURCE_PREFERENCE.key),
                    &source_options,
                    preference.index(),
                )
                .scaled(self.scale)
                .on_change(|index, _, cx| {
                    if let Some(mode) =
                        sumi_application::application::assets::LyricSourcePreference::from_index(
                            index,
                        )
                    {
                        preferences::change(cx, |p| p.lyric_resolution.source_preference = mode);
                    }
                })
            },
            cx,
            window,
        );
        let lyric_sources = self.section(
            "settings.group_sources",
            [
                lyric_source_preference,
                self.toggle(
                    "lyric-prefer-online",
                    settings::LYRIC_PREFER_ONLINE,
                    |p| p.lyric_resolution.prefer_online,
                    |p, enabled| p.lyric_resolution.prefer_online = enabled,
                    window,
                    cx,
                ),
                self.row(
                    settings::LYRIC_SOURCE_ORDER,
                    |_window, _cx| {
                        crate::controls::ActionButton::labeled(
                            "configure-lyric-source-order",
                            crate::tr!("settings.configure"),
                            32.,
                        )
                        .scaled(self.scale)
                        .on_click({
                            let dialog = resolution_dialog.clone();
                            move |_, window, cx| {
                                dialog.update(cx, |dialog, cx| {
                                    dialog.open(lyric_resolution::Page::Sources, window, cx)
                                });
                            }
                        })
                    },
                    cx,
                    window,
                ),
                self.row(
                    settings::LYRIC_FORMAT_ORDER,
                    |_window, _cx| {
                        crate::controls::ActionButton::labeled(
                            "configure-lyric-format-order",
                            crate::tr!("settings.configure"),
                            32.,
                        )
                        .scaled(self.scale)
                        .on_click({
                            let dialog = resolution_dialog.clone();
                            move |_, window, cx| {
                                dialog.update(cx, |dialog, cx| {
                                    dialog.open(lyric_resolution::Page::Formats, window, cx)
                                });
                            }
                        })
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        );
        let cjk_transform = cx.global::<Preferences>().lyric_processing.cjk_transform;
        let cjk_options = crate::preferences::LyricCjkTransform::ALL
            .map(|mode| crate::i18n::text(mode.label_key()).to_owned());
        let lyric_content = self.section(
            "settings.group_lyric_content",
            [
                self.toggle(
                    "detect-background-lyrics",
                    settings::DETECT_BACKGROUND_LYRICS,
                    |p| p.lyric_processing.detect_background,
                    |p, enabled| p.lyric_processing.detect_background = enabled,
                    window,
                    cx,
                ),
                self.row(
                    settings::CJK_TRANSFORM,
                    move |_window, _cx| {
                        crate::select_field::SelectField::new(
                            "lyric-cjk-transform",
                            crate::i18n::text(settings::CJK_TRANSFORM.key),
                            &cjk_options,
                            cjk_transform.index(),
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            if let Some(mode) =
                                crate::preferences::LyricCjkTransform::from_index(index)
                            {
                                preferences::change(cx, |p| {
                                    p.lyric_processing.cjk_transform = mode
                                });
                            }
                        })
                    },
                    cx,
                    window,
                ),
                unavailable::row("settings.option_prefer_plugin_lyric"),
            ],
            cx,
        );
        let lyric_exclude = self.section(
            "settings.lyric_exclude",
            [
                self.toggle(
                    "lyric-exclusion",
                    settings::ENABLE_EXCLUSION,
                    |prefs| prefs.lyric_exclusion.enabled,
                    |prefs, enabled| prefs.lyric_exclusion.enabled = enabled,
                    window,
                    cx,
                ),
                self.row(
                    settings::EXCLUSION_RULES,
                    |_, cx| {
                        let editor = self.lyric_rules.clone();
                        crate::controls::ActionButton::labeled(
                            "manage-lyric-exclusion",
                            crate::tr!("settings.lyric_exclusion_manage"),
                            32.,
                        )
                        .scaled(self.scale)
                        .disabled(!cx.global::<Preferences>().lyric_exclusion.enabled)
                        .on_click(move |_, window, cx| {
                            editor.update(cx, |editor, cx| editor.open(window, cx))
                        })
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        );
        vec![
            lyric_sources,
            lyric_content,
            self.lyric_repository(window, cx),
            lyric_exclude,
            content,
            effects,
            spring,
            layout,
        ]
    }
}

describe_settings! {
    LYRIC_SOURCE_PREFERENCE = Setting::text(
        Category::Lyrics,
        "settings.option_lyric_source_preference",
        "settings.lyric_source_preference_help",
    );
    LYRIC_PREFER_ONLINE = Setting::text(
        Category::Lyrics,
        "settings.option_smart_prefer_online",
        "settings.lyric_prefer_online_help",
    );
    LYRIC_SOURCE_ORDER = Setting::text(
        Category::Lyrics,
        "settings.option_lyric_source_order",
        "settings.lyric_source_order_help",
    );
    LYRIC_FORMAT_ORDER = Setting::text(
        Category::Lyrics,
        "settings.option_lyric_format_order",
        "settings.lyric_format_order_help",
    );
    DETECT_BACKGROUND_LYRICS = Setting::text(
        Category::Lyrics,
        "settings.option_detect_background_lyrics",
        "settings.detect_background_lyrics_help",
    );
    CJK_TRANSFORM = Setting::text(
        Category::Lyrics,
        "settings.option_cjk_transform",
        "settings.cjk_transform_help",
    );
    ENABLE_EXCLUSION = Setting::text(Category::Lyrics, "settings.option_enable_exclude_lyrics", "settings.lyric_exclusion_help");
    EXCLUSION_RULES = Setting::text(Category::Lyrics, "settings.option_exclude_lyrics_rules", "settings.lyric_exclusion_rules_help");
    MAIN_AUTO_TIMING = Setting::text(Category::Lyrics, "settings.main_auto_timing", "settings.main_auto_timing_help").with_status(Status::Beta);

    ADAPTIVE_FONT_SIZE = Setting::text(
        Category::Lyrics,
        "settings.adaptive_font_size",
        "settings.adjust_lyric_size_with_window_height",
    );
    FONT_SIZE = Setting::text(
        Category::Lyrics,
        "settings.font_size_924",
        "settings.main_lyric_text_size",
    );
    FOLLOW_MAIN_LYRIC_FONT_SIZE = Setting::text(
        Category::Lyrics,
        "settings.follow_main_lyric_font_size",
        "settings.use_half_the_main_lyric_font_size",
    );
    TRANSLATION_FONT_SIZE = Setting::text(
        Category::Lyrics,
        "settings.translation_font_size",
        "settings.used_when_following_main_size_is_off",
    );
    FONT_WEIGHT = Setting::text(
        Category::Lyrics,
        "settings.font_weight_928",
        "settings.lyric_text_weight",
    );
    LYRIC_BLEND_MODE = Setting::text(Category::Lyrics, "settings.option_lyric_blend_mode", "settings.lyric_blend_help");
    ENABLE_BLUR = Setting::text(Category::Lyrics, "settings.option_enable_blur", "settings.lyric_blur_help");
    BALANCED_WRAP = Setting::text(
        Category::Lyrics,
        "settings.option_enable_balanced_wrap",
        "settings.lyric_balanced_wrap_help",
    );
    FLOAT_ANIMATION = Setting::text(
        Category::Lyrics,
        "settings.option_enable_float_animation",
        "settings.lyric_float_animation_help",
    );
    EMPHASIZE_EFFECT = Setting::text(
        Category::Lyrics,
        "settings.option_enable_emphasize_effect",
        "settings.lyric_emphasize_effect_help",
    );
    SHOW_TRANSLATION = Setting::text(
        Category::Lyrics,
        "settings.show_translation",
        "settings.display_translated_lyrics",
    );
    SHOW_LINE_ROMANIZATION = Setting::text(
        Category::Lyrics,
        "settings.show_line_romanization",
        "settings.display_romanized_lyrics_for_each_line",
    );
    SHOW_RUBY = Setting::text(
        Category::Lyrics,
        "settings.option_show_ruby",
        "settings.lyric_show_ruby_help",
    );
    SHOW_WORD_ROMANIZATION = Setting::text(
        Category::Lyrics,
        "settings.option_show_word_romanization",
        "settings.lyric_word_romanization_help",
    );
    BACKGROUND_ALWAYS_BELOW = Setting::text(
        Category::Lyrics,
        "settings.option_bg_always_below",
        "settings.lyric_background_below_help",
    );
    LYRIC_ALIGNMENT = Setting::text(
        Category::Lyrics,
        "settings.lyric_alignment",
        "settings.horizontal_alignment_for_fullscreen_lyrics",
    );
    LYRIC_SCALE = Setting::text(
        Category::Lyrics,
        "settings.lyric_scale",
        "settings.scale_down_inactive_lines_slightly_to_highlight_current_line",
    );
    WORD_HIGHLIGHT = Setting::text(
        Category::Lyrics,
        "settings.word_highlight",
        "settings.show_word_by_word_lyric_highlight_progress",
    );
    HIDE_PASSED_LINES = Setting::text(
        Category::Lyrics,
        "settings.hide_passed_lines",
        "settings.auto_hide_lyrics_lines_that_have_been_played",
    );
    SPRING_PRESET = Setting::text(
        Category::Lyrics,
        "settings.spring_preset",
        "settings.physics_preset_for_lyric_scroll_spring_animation",
    );
    MASS = Setting::text(
        Category::Lyrics,
        "settings.mass",
        "settings.higher_values_make_motion_sluggish_with_more_inertia",
    );
    DAMPING = Setting::text(
        Category::Lyrics,
        "settings.damping",
        "settings.higher_values_decay_oscillation_faster_smoother_motion",
    );
    STIFFNESS = Setting::text(
        Category::Lyrics,
        "settings.stiffness",
        "settings.higher_values_make_spring_snap_back_faster",
    );
    ALIGN_POSITION = Setting::text(
        Category::Lyrics,
        "settings.align_position",
        "settings.vertical_position_of_active_line_0_top_1_bottom",
    );
    FADE_WIDTH = Setting::text(
        Category::Lyrics,
        "settings.fade_width",
        "settings.gradient_width_ratio_for_word_highlight_mask",
    );
    INACTIVE_OPACITY = Setting::text(
        Category::Lyrics,
        "settings.inactive_opacity",
        "settings.base_opacity_for_non_active_lines_also_applied_to_translations",
    );
}

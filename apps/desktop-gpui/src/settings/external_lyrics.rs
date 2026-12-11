use super::*;
use std::sync::OnceLock;

static FONT_SIZE_OPTIONS: OnceLock<Vec<String>> = OnceLock::new();

pub(super) struct Fields {
    weight: super::slider::PreferenceSlider,
    island_scale: super::slider::PreferenceSlider,
    island_weight: super::slider::PreferenceSlider,
    taskbar_max_width: super::slider::PreferenceSlider,
    taskbar_left_margin: super::slider::PreferenceSlider,
    taskbar_right_margin: super::slider::PreferenceSlider,
    taskbar_font_size: super::slider::PreferenceSlider,
    taskbar_font_weight: super::slider::PreferenceSlider,
    played: Entity<color::ColorField>,
    unplayed: Entity<color::ColorField>,
    stroke: Entity<color::ColorField>,
    mask: Entity<color::ColorField>,
    island_played: Entity<color::ColorField>,
    island_unplayed: Entity<color::ColorField>,
    island_background: Entity<color::ColorField>,
}
impl Fields {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        Self {
            weight: super::slider::PreferenceSlider::field(
                cx,
                [100., 900., 100.],
                |p| p.desktop_lyric.weight,
                |p, value| p.desktop_lyric.weight = value,
            ),
            island_scale: super::slider::PreferenceSlider::field(
                cx,
                [0.5, 2., 0.05],
                |p| p.dynamic_island.scale,
                |p, value| p.dynamic_island.scale = value,
            ),
            island_weight: super::slider::PreferenceSlider::field(
                cx,
                [100., 900., 100.],
                |p| p.dynamic_island.weight,
                |p, value| p.dynamic_island.weight = value,
            ),
            taskbar_max_width: super::slider::PreferenceSlider::field(
                cx,
                [200., 800., 20.],
                |p| p.taskbar_lyric.max_width,
                |p, value| p.taskbar_lyric.max_width = value,
            ),
            taskbar_left_margin: super::slider::PreferenceSlider::field(
                cx,
                [0., 500., 1.],
                |p| p.taskbar_lyric.left_margin,
                |p, value| p.taskbar_lyric.left_margin = value,
            ),
            taskbar_right_margin: super::slider::PreferenceSlider::field(
                cx,
                [0., 500., 1.],
                |p| p.taskbar_lyric.right_margin,
                |p, value| p.taskbar_lyric.right_margin = value,
            ),
            taskbar_font_size: super::slider::PreferenceSlider::field(
                cx,
                [12., 20., 1.],
                |p| p.taskbar_lyric.font_size,
                |p, value| p.taskbar_lyric.font_size = value,
            ),
            taskbar_font_weight: super::slider::PreferenceSlider::field(
                cx,
                [100., 900., 100.],
                |p| p.taskbar_lyric.font_weight,
                |p, value| p.taskbar_lyric.font_weight = value,
            ),
            played: cx.new(|cx| color::ColorField::new(color::Target::DesktopPlayed, window, cx)),
            unplayed: cx
                .new(|cx| color::ColorField::new(color::Target::DesktopUnplayed, window, cx)),
            stroke: cx.new(|cx| color::ColorField::new(color::Target::DesktopStroke, window, cx)),
            mask: cx.new(|cx| color::ColorField::new(color::Target::DesktopMask, window, cx)),
            island_played: cx
                .new(|cx| color::ColorField::new(color::Target::DynamicIslandPlayed, window, cx)),
            island_unplayed: cx
                .new(|cx| color::ColorField::new(color::Target::DynamicIslandUnplayed, window, cx)),
            island_background: cx.new(|cx| {
                color::ColorField::new(color::Target::DynamicIslandBackground, window, cx)
            }),
        }
    }
    pub fn sync(&self, scale: f32, window: &mut Window, cx: &mut App) {
        let value = cx.global::<Preferences>().desktop_lyric.weight;
        super::slider::sync(&self.weight.state, value, window, cx);
        let (island_scale, island_weight) = {
            let island = &cx.global::<Preferences>().dynamic_island;
            (island.scale, island.weight)
        };
        super::slider::sync(&self.island_scale.state, island_scale, window, cx);
        super::slider::sync(&self.island_weight.state, island_weight, window, cx);
        let (
            taskbar_max_width,
            taskbar_left_margin,
            taskbar_right_margin,
            taskbar_font_size,
            taskbar_font_weight,
        ) = {
            let taskbar = &cx.global::<Preferences>().taskbar_lyric;
            (
                taskbar.max_width,
                taskbar.left_margin,
                taskbar.right_margin,
                taskbar.font_size,
                taskbar.font_weight,
            )
        };
        for (field, value) in [
            (&self.taskbar_max_width.state, taskbar_max_width),
            (&self.taskbar_left_margin.state, taskbar_left_margin),
            (&self.taskbar_right_margin.state, taskbar_right_margin),
            (&self.taskbar_font_size.state, taskbar_font_size),
            (&self.taskbar_font_weight.state, taskbar_font_weight),
        ] {
            super::slider::sync(field, value, window, cx);
        }
        for field in [&self.played, &self.unplayed, &self.stroke, &self.mask] {
            field.update(cx, |f, cx| f.configure(scale, window, cx));
        }
        for field in [
            &self.island_played,
            &self.island_unplayed,
            &self.island_background,
        ] {
            field.update(cx, |f, cx| f.configure(scale, window, cx));
        }
    }

    pub fn dismiss_color_pickers(&self, cx: &mut App) {
        for field in [&self.played, &self.unplayed, &self.stroke, &self.mask] {
            field.update(cx, |field, cx| field.dismiss(cx));
        }
        for field in [
            &self.island_played,
            &self.island_unplayed,
            &self.island_background,
        ] {
            field.update(cx, |field, cx| field.dismiss(cx));
        }
    }
}
impl SettingsView {
    pub(super) fn external_lyrics(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        self.external_fields.sync(self.scale, window, cx);
        let options =
            FONT_SIZE_OPTIONS.get_or_init(|| (20..=96).map(|size| format!("{size} px")).collect());
        let rows = vec![
            self.row(
                settings::FONT_SIZE,
                |_window, cx| {
                    crate::select_field::SelectField::new(
                        "desktop-lyric-size",
                        crate::i18n::text(settings::FONT_SIZE.key),
                        options,
                        cx.global::<Preferences>().desktop_lyric.font_size as usize - 20,
                    )
                    .scaled(self.scale)
                    .on_change(|i, _, cx| {
                        preferences::change(cx, |p| p.desktop_lyric.font_size = i as f32 + 20.)
                    })
                },
                cx,
                window,
            ),
            self.row(
                settings::FONT_WEIGHT,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.weight.state,
                        crate::i18n::text(settings::FONT_WEIGHT.key),
                        &[100., 400., 700., 900.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ),
            self.toggle(
                "desktop-double",
                settings::DOUBLE_LINE,
                |p| p.desktop_lyric.double_line,
                |p, v| p.desktop_lyric.double_line = v,
                window,
                cx,
            ),
            self.row(
                settings::ALIGNMENT,
                |_window, cx| {
                    crate::select_field::SelectField::new(
                        "desktop-lyric-align",
                        crate::i18n::text(settings::ALIGNMENT.key),
                        &[
                            crate::tr!("settings.left_aligned"),
                            crate::tr!("settings.center"),
                            crate::tr!("settings.right_aligned"),
                            crate::tr!("settings.alternating_alignment"),
                        ],
                        cx.global::<Preferences>().desktop_lyric.alignment.index(),
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        if let Some(alignment) =
                            crate::preferences::DesktopAlignment::from_index(index)
                        {
                            preferences::change(cx, |p| p.desktop_lyric.alignment = alignment);
                        }
                    })
                },
                cx,
                window,
            ),
            self.toggle(
                "desktop-word",
                settings::WORD_HIGHLIGHT,
                |p| p.desktop_lyric.word_by_word,
                |p, v| p.desktop_lyric.word_by_word = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-auto-timing",
                settings::AUTO_GENERATE_WORD_EFFECT,
                |p| p.desktop_lyric.auto_timing,
                |p, v| p.desktop_lyric.auto_timing = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-translation",
                settings::SHOW_TRANSLATION,
                |p| p.desktop_lyric.translation,
                |p, v| p.desktop_lyric.translation = v,
                window,
                cx,
            ),
            self.row(
                settings::PLAYED_COLOR,
                |_window, _cx| self.external_fields.played.clone(),
                cx,
                window,
            ),
            self.row(
                settings::UNPLAYED_COLOR,
                |_window, _cx| self.external_fields.unplayed.clone(),
                cx,
                window,
            ),
            self.row(
                settings::STROKE_COLOR,
                |_window, _cx| self.external_fields.stroke.clone(),
                cx,
                window,
            ),
            self.toggle(
                "desktop-mask",
                settings::TEXT_BACKGROUND_MASK,
                |p| p.desktop_lyric.background_mask,
                |p, v| p.desktop_lyric.background_mask = v,
                window,
                cx,
            ),
            self.row(
                settings::MASK_COLOR,
                |_window, _cx| self.external_fields.mask.clone(),
                cx,
                window,
            ),
            self.toggle(
                "desktop-song-info",
                settings::ALWAYS_SHOW_SONG_INFO,
                |p| p.desktop_lyric.song_info,
                |p, v| p.desktop_lyric.song_info = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-animation",
                settings::LINE_TRANSITION,
                |p| p.desktop_lyric.animation,
                |p, v| p.desktop_lyric.animation = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-limit-bounds",
                settings::CONFINE_TO_SCREEN,
                |p| p.desktop_lyric.limit_bounds,
                |p, v| p.desktop_lyric.limit_bounds = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-top",
                settings::ALWAYS_ON_TOP,
                |p| p.desktop_lyric.always_on_top,
                |p, v| p.desktop_lyric.always_on_top = v,
                window,
                cx,
            ),
        ];
        let island_rows = vec![
            self.toggle(
                "dynamic-island-enabled",
                settings::ISLAND_ENABLED,
                |p| p.dynamic_island.enabled,
                |p, v| p.dynamic_island.enabled = v,
                window,
                cx,
            ),
            self.row(
                settings::ISLAND_SCALE,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.island_scale.state,
                        crate::i18n::text(settings::ISLAND_SCALE.key),
                        &[0.5, 1., 2.],
                    )
                    .scaled(self.scale)
                    .percent()
                },
                cx,
                window,
            ),
            self.row(
                settings::ISLAND_WEIGHT,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.island_weight.state,
                        crate::i18n::text(settings::ISLAND_WEIGHT.key),
                        &[100., 500., 900.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ),
            self.toggle(
                "dynamic-island-word-by-word",
                settings::ISLAND_WORD_BY_WORD,
                |p| p.dynamic_island.word_by_word,
                |p, v| p.dynamic_island.word_by_word = v,
                window,
                cx,
            ),
            self.row(
                settings::ISLAND_TRANSITION,
                |_window, cx| {
                    crate::select_field::SelectField::new(
                        "dynamic-island-transition",
                        crate::i18n::text(settings::ISLAND_TRANSITION.key),
                        &[
                            crate::tr!("settings.dynamic_island_transition_bounce"),
                            crate::tr!("settings.dynamic_island_transition_smooth"),
                        ],
                        match cx.global::<Preferences>().dynamic_island.transition {
                            preferences::DynamicIslandTransition::Bounce => 0,
                            preferences::DynamicIslandTransition::Smooth => 1,
                        },
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        let transition = match index {
                            0 => Some(preferences::DynamicIslandTransition::Bounce),
                            1 => Some(preferences::DynamicIslandTransition::Smooth),
                            _ => None,
                        };
                        if let Some(transition) = transition {
                            preferences::change(cx, |p| p.dynamic_island.transition = transition);
                        }
                    })
                },
                cx,
                window,
            ),
            self.toggle(
                "dynamic-island-double-line",
                settings::ISLAND_DOUBLE_LINE,
                |p| p.dynamic_island.double_line,
                |p, v| p.dynamic_island.double_line = v,
                window,
                cx,
            ),
            self.toggle(
                "dynamic-island-translation",
                settings::ISLAND_SHOW_TRANSLATION,
                |p| p.dynamic_island.show_translation,
                |p, v| p.dynamic_island.show_translation = v,
                window,
                cx,
            ),
            self.row(
                settings::ISLAND_PLAYED_COLOR,
                |_window, _cx| self.external_fields.island_played.clone(),
                cx,
                window,
            ),
            self.row(
                settings::ISLAND_UNPLAYED_COLOR,
                |_window, _cx| self.external_fields.island_unplayed.clone(),
                cx,
                window,
            ),
            self.row(
                settings::ISLAND_BACKGROUND_COLOR,
                |_window, _cx| self.external_fields.island_background.clone(),
                cx,
                window,
            ),
            self.toggle(
                "dynamic-island-top",
                settings::ISLAND_ALWAYS_ON_TOP,
                |p| p.dynamic_island.always_on_top,
                |p, v| p.dynamic_island.always_on_top = v,
                window,
                cx,
            ),
            self.toggle(
                "dynamic-island-snap-centered",
                settings::ISLAND_SNAP_CENTERED,
                |p| p.dynamic_island.snap_centered,
                |p, v| p.dynamic_island.snap_centered = v,
                window,
                cx,
            ),
            self.toggle(
                "dynamic-island-non-occlusive",
                settings::ISLAND_NON_OCCLUSIVE,
                |p| p.dynamic_island.non_occlusive,
                |p, v| p.dynamic_island.non_occlusive = v,
                window,
                cx,
            ),
        ];
        vec![
            self.section("assets.desktop_lyric", rows, cx),
            self.section("settings.group_island", island_rows, cx)
                .with_status(super::Status::Beta),
            #[cfg(windows)]
            self.section("settings.group_taskbar", self.taskbar_rows(window, cx), cx),
            #[cfg(not(windows))]
            unavailable::section("settings.group_taskbar", self, cx),
        ]
    }

    #[cfg(windows)]
    fn taskbar_rows(&self, window: &mut Window, cx: &mut App) -> Vec<SettingRow> {
        use preferences::{TaskbarLyricColorMode as ColorMode, TaskbarLyricPosition as Position};
        let auto_max_width = cx.global::<Preferences>().taskbar_lyric.auto_max_width;
        vec![
            self.toggle(
                "taskbar-lyric-enabled",
                settings::TASKBAR_ENABLED,
                |p| p.taskbar_lyric.enabled,
                |p, v| p.taskbar_lyric.enabled = v,
                window,
                cx,
            ),
            self.row(
                settings::TASKBAR_POSITION,
                |_window, cx| {
                    crate::select_field::SelectField::new(
                        "taskbar-lyric-position",
                        crate::i18n::text(settings::TASKBAR_POSITION.key),
                        &[
                            crate::tr!("settings.taskbar_position_auto"),
                            crate::tr!("settings.taskbar_position_left"),
                            crate::tr!("settings.taskbar_position_right"),
                        ],
                        cx.global::<Preferences>().taskbar_lyric.position.index(),
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        if let Some(value) = Position::from_index(index) {
                            preferences::change(cx, |p| p.taskbar_lyric.position = value);
                        }
                    })
                },
                cx,
                window,
            ),
            self.toggle(
                "taskbar-lyric-auto-width",
                settings::TASKBAR_AUTO_WIDTH,
                |p| p.taskbar_lyric.auto_max_width,
                |p, v| p.taskbar_lyric.auto_max_width = v,
                window,
                cx,
            ),
            self.row(
                settings::TASKBAR_CONTENT_WIDTH,
                |window, cx| {
                    crate::controls::toggle_scaled(
                        "taskbar-lyric-content-width",
                        crate::i18n::text(settings::TASKBAR_CONTENT_WIDTH.key),
                        cx.global::<Preferences>()
                            .taskbar_lyric
                            .auto_adjust_occupied_space,
                        self.scale,
                        window,
                        cx,
                    )
                    .disabled(!auto_max_width)
                    .on_change(|value, _, _, cx| {
                        preferences::change(cx, |p| {
                            p.taskbar_lyric.auto_adjust_occupied_space = value
                        })
                    })
                },
                cx,
                window,
            )
            .dimmed(!auto_max_width),
            self.row(
                settings::TASKBAR_MAX_WIDTH,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.taskbar_max_width.state,
                        crate::i18n::text(settings::TASKBAR_MAX_WIDTH.key),
                        &[200., 400., 800.],
                    )
                    .scaled(self.scale)
                    .disabled(auto_max_width)
                },
                cx,
                window,
            ),
            self.row(
                settings::TASKBAR_LEFT_MARGIN,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.taskbar_left_margin.state,
                        crate::i18n::text(settings::TASKBAR_LEFT_MARGIN.key),
                        &[0., 250., 500.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ),
            self.row(
                settings::TASKBAR_RIGHT_MARGIN,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.taskbar_right_margin.state,
                        crate::i18n::text(settings::TASKBAR_RIGHT_MARGIN.key),
                        &[0., 250., 500.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ),
            self.row(
                settings::TASKBAR_COLOR_MODE,
                |_window, cx| {
                    crate::select_field::SelectField::new(
                        "taskbar-lyric-color-mode",
                        crate::i18n::text(settings::TASKBAR_COLOR_MODE.key),
                        &[
                            crate::tr!("settings.taskbar_color_mode_taskbar"),
                            crate::tr!("settings.taskbar_color_mode_inverse"),
                            crate::tr!("settings.taskbar_color_mode_light"),
                            crate::tr!("settings.taskbar_color_mode_dark"),
                        ],
                        cx.global::<Preferences>().taskbar_lyric.color_mode.index(),
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        if let Some(value) = ColorMode::from_index(index) {
                            preferences::change(cx, |p| p.taskbar_lyric.color_mode = value);
                        }
                    })
                },
                cx,
                window,
            ),
            self.toggle(
                "taskbar-lyric-background",
                settings::TASKBAR_BACKGROUND,
                |p| p.taskbar_lyric.show_background,
                |p, v| p.taskbar_lyric.show_background = v,
                window,
                cx,
            ),
            self.row(
                settings::TASKBAR_FONT_SIZE,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.taskbar_font_size.state,
                        crate::i18n::text(settings::TASKBAR_FONT_SIZE.key),
                        &[12., 14., 17., 20.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ),
            self.row(
                settings::TASKBAR_FONT_WEIGHT,
                |_window, _cx| {
                    slider::SettingSlider::new(
                        &self.external_fields.taskbar_font_weight.state,
                        crate::i18n::text(settings::TASKBAR_FONT_WEIGHT.key),
                        &[100., 400., 700., 900.],
                    )
                    .scaled(self.scale)
                },
                cx,
                window,
            ),
            self.toggle(
                "taskbar-lyric-cover",
                settings::TASKBAR_COVER,
                |p| p.taskbar_lyric.show_cover,
                |p, v| p.taskbar_lyric.show_cover = v,
                window,
                cx,
            ),
            self.toggle(
                "taskbar-lyric-word-by-word",
                settings::TASKBAR_WORD_BY_WORD,
                |p| p.taskbar_lyric.word_by_word,
                |p, v| p.taskbar_lyric.word_by_word = v,
                window,
                cx,
            ),
            self.toggle(
                "taskbar-lyric-double-line",
                settings::TASKBAR_DOUBLE_LINE,
                |p| p.taskbar_lyric.double_line,
                |p, v| p.taskbar_lyric.double_line = v,
                window,
                cx,
            ),
            self.toggle(
                "taskbar-lyric-translation",
                settings::TASKBAR_TRANSLATION,
                |p| p.taskbar_lyric.show_translation,
                |p, v| p.taskbar_lyric.show_translation = v,
                window,
                cx,
            ),
        ]
    }
}

describe_settings! {
    FONT_SIZE = Setting::text(
        Category::ExternalLyrics,
        "settings.font_size",
        "settings.desktop_lyric_text_size_px",
    );
    FONT_WEIGHT = Setting::text(
        Category::ExternalLyrics,
        "settings.font_weight",
        "settings.desktop_lyric_text_weight",
    );
    DOUBLE_LINE = Setting::text(
        Category::ExternalLyrics,
        "settings.double_line",
        "settings.show_current_and_next_line_together",
    );
    ALIGNMENT = Setting::text(
        Category::ExternalLyrics,
        "settings.alignment",
        "settings.horizontal_alignment_of_lyric_text",
    );
    WORD_HIGHLIGHT = Setting::text(
        Category::ExternalLyrics,
        "settings.word_highlight",
        "settings.render_highlight_progress_per_word",
    );
    AUTO_GENERATE_WORD_EFFECT = Setting::text(
        Category::ExternalLyrics,
        "settings.auto_generate_word_effect",
        "settings.when_off_only_true_word_synced_lyrics_are_highlighted",
    );
    SHOW_TRANSLATION = Setting::text(
        Category::ExternalLyrics,
        "settings.show_translation",
        "settings.display_translated_lyrics_on_desktop_lyric",
    );
    PLAYED_COLOR = Setting::text(
        Category::ExternalLyrics,
        "settings.played_color",
        "settings.color_of_played_lyric_text",
    );
    UNPLAYED_COLOR = Setting::text(
        Category::ExternalLyrics,
        "settings.unplayed_color",
        "settings.color_of_unplayed_lyric_text",
    );
    STROKE_COLOR = Setting::text(
        Category::ExternalLyrics,
        "settings.stroke_color",
        "settings.outline_color_of_lyric_text_transparent_means_stroke_is_off",
    );
    TEXT_BACKGROUND_MASK = Setting::text(
        Category::ExternalLyrics,
        "settings.text_background_mask",
        "settings.add_a_translucent_background_block_behind_each_lyric_line_for",
    );
    MASK_COLOR = Setting::text(
        Category::ExternalLyrics,
        "settings.mask_color",
        "settings.color_and_opacity_of_the_text_background_mask",
    ).child_of(TEXT_BACKGROUND_MASK, SettingVisibility::DesktopLyricMask);
    ALWAYS_SHOW_SONG_INFO = Setting::text(
        Category::ExternalLyrics,
        "settings.always_show_song_info",
        "settings.always_show_track_title_and_artist_otherwise_show_only_on_hove",
    );
    LINE_TRANSITION = Setting::text(
        Category::ExternalLyrics,
        "settings.line_transition",
        "settings.enable_slide_in_slide_out_animation_when_lyric_line_switches",
    );
    CONFINE_TO_SCREEN = Setting::text(
        Category::ExternalLyrics,
        "settings.confine_to_screen",
        "settings.clamp_window_position_within_the_current_display_s_work_area_w",
    );
    ALWAYS_ON_TOP = Setting::text(
        Category::ExternalLyrics,
        "settings.always_on_top",
        "settings.keep_desktop_lyric_window_above_others",
    );
    ISLAND_ENABLED = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_enabled",
        "settings.dynamic_island_enabled_help",
    );
    ISLAND_SCALE = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_scale",
        "settings.dynamic_island_scale_help",
    );
    ISLAND_WEIGHT = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_font_weight",
        "settings.dynamic_island_weight_help",
    );
    ISLAND_WORD_BY_WORD = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_word_by_word",
        "settings.dynamic_island_word_by_word_help",
    );
    ISLAND_TRANSITION = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_transition",
        "settings.dynamic_island_transition_help",
    );
    ISLAND_DOUBLE_LINE = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_double_line",
        "settings.dynamic_island_double_line_help",
    );
    ISLAND_SHOW_TRANSLATION = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_show_translation",
        "settings.dynamic_island_translation_help",
    );
    ISLAND_PLAYED_COLOR = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_played_color",
        "settings.dynamic_island_played_color_help",
    );
    ISLAND_UNPLAYED_COLOR = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_unplayed_color",
        "settings.dynamic_island_unplayed_color_help",
    );
    ISLAND_BACKGROUND_COLOR = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_background_color",
        "settings.dynamic_island_background_help",
    );
    ISLAND_ALWAYS_ON_TOP = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_always_on_top",
        "settings.dynamic_island_top_help",
    );
    ISLAND_SNAP_CENTERED = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_snap_centered",
        "settings.dynamic_island_snap_help",
    );
    ISLAND_NON_OCCLUSIVE = Setting::text(
        Category::ExternalLyrics,
        "settings.option_dynamic_island_non_occlusive",
        "settings.dynamic_island_non_occlusive_help",
    );
    #[cfg(windows)]
    TASKBAR_ENABLED = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_enabled",
        "settings.taskbar_lyric_enabled_help",
    );
    #[cfg(windows)]
    TASKBAR_POSITION = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_position",
        "settings.taskbar_lyric_position_help",
    );
    #[cfg(windows)]
    TASKBAR_AUTO_WIDTH = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_auto_max_width",
        "settings.taskbar_lyric_auto_width_help",
    );
    #[cfg(windows)]
    TASKBAR_CONTENT_WIDTH = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_auto_adjust_occupied_space",
        "settings.taskbar_lyric_content_width_help",
    );
    #[cfg(windows)]
    TASKBAR_MAX_WIDTH = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_max_width",
        "settings.taskbar_lyric_max_width_help",
    );
    #[cfg(windows)]
    TASKBAR_LEFT_MARGIN = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_left_margin",
        "settings.taskbar_lyric_margin_help",
    );
    #[cfg(windows)]
    TASKBAR_RIGHT_MARGIN = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_right_margin",
        "settings.taskbar_lyric_margin_help",
    );
    #[cfg(windows)]
    TASKBAR_COLOR_MODE = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_color_mode",
        "settings.taskbar_lyric_color_mode_help",
    );
    #[cfg(windows)]
    TASKBAR_BACKGROUND = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_show_background",
        "settings.taskbar_lyric_background_help",
    );
    #[cfg(windows)]
    TASKBAR_FONT_SIZE = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_font_size",
        "settings.taskbar_lyric_font_size_help",
    );
    #[cfg(windows)]
    TASKBAR_FONT_WEIGHT = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_font_weight",
        "settings.taskbar_lyric_font_weight_help",
    );
    #[cfg(windows)]
    TASKBAR_COVER = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_show_cover",
        "settings.taskbar_lyric_cover_help",
    );
    #[cfg(windows)]
    TASKBAR_WORD_BY_WORD = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_word_by_word",
        "settings.taskbar_lyric_word_by_word_help",
    );
    #[cfg(windows)]
    TASKBAR_DOUBLE_LINE = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_double_line",
        "settings.taskbar_lyric_double_line_help",
    );
    #[cfg(windows)]
    TASKBAR_TRANSLATION = Setting::text(
        Category::ExternalLyrics,
        "settings.option_taskbar_lyric_show_translation",
        "settings.taskbar_lyric_translation_help",
    );
}

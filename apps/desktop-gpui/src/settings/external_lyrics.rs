use super::*;
use std::sync::OnceLock;

static FONT_SIZE_OPTIONS: OnceLock<Vec<String>> = OnceLock::new();

pub(super) struct Fields {
    weight: super::slider::PreferenceSlider,
    played: Entity<color::ColorField>,
    unplayed: Entity<color::ColorField>,
    stroke: Entity<color::ColorField>,
    mask: Entity<color::ColorField>,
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
            played: cx.new(|cx| color::ColorField::new(color::Target::DesktopPlayed, window, cx)),
            unplayed: cx
                .new(|cx| color::ColorField::new(color::Target::DesktopUnplayed, window, cx)),
            stroke: cx.new(|cx| color::ColorField::new(color::Target::DesktopStroke, window, cx)),
            mask: cx.new(|cx| color::ColorField::new(color::Target::DesktopMask, window, cx)),
        }
    }
    pub fn sync(&self, scale: f32, window: &mut Window, cx: &mut App) {
        let value = cx.global::<Preferences>().desktop_lyric.weight;
        super::slider::sync(&self.weight.state, value, window, cx);
        for field in [&self.played, &self.unplayed, &self.stroke, &self.mask] {
            field.update(cx, |f, cx| f.configure(scale, window, cx));
        }
    }

    pub fn dismiss_color_pickers(&self, cx: &mut App) {
        for field in [&self.played, &self.unplayed, &self.stroke, &self.mask] {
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
            self.toggle(
                "desktop-lyric-enabled",
                settings::ENABLE_DESKTOP_LYRIC,
                |p| p.desktop_lyric.enabled,
                |p, v| p.desktop_lyric.enabled = v,
                window,
                cx,
            ),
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
            self.toggle(
                "desktop-lock",
                settings::LOCK_WINDOW,
                |p| p.desktop_lyric.locked,
                |p, v| p.desktop_lyric.locked = v,
                window,
                cx,
            ),
        ];
        vec![
            self.section("assets.desktop_lyric", rows, cx),
            unavailable::section("settings.group_island", self, cx),
            unavailable::section("settings.group_taskbar", self, cx),
        ]
    }
}

describe_settings! {
    ENABLE_DESKTOP_LYRIC = Setting::text(
        Category::ExternalLyrics,
        "platform.enable_desktop_lyric",
        "settings.show_a_floating_lyric_window_on_desktop",
    );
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
    LOCK_WINDOW = Setting::text(
        Category::ExternalLyrics,
        "settings.lock_window",
        "settings.make_window_click_through_and_non_draggable",
    );
}

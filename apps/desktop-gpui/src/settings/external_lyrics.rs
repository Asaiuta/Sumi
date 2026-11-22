use super::*;

pub(super) struct Fields {
    weight: Entity<SliderState>,
    played: Entity<color::ColorField>,
    unplayed: Entity<color::ColorField>,
    stroke: Entity<color::ColorField>,
    mask: Entity<color::ColorField>,
    _weight: Subscription,
}
impl Fields {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let weight = cx.new(|_| {
            SliderState::new()
                .min(100.)
                .max(900.)
                .step(100.)
                .default_value(600.)
        });
        let mut original = None;
        let subscription = cx.subscribe(&weight, move |_, _, event, cx| match event {
            SliderEvent::Change(v) => {
                original.get_or_insert(cx.global::<Preferences>().desktop_lyric.weight);
                preferences::preview(cx, |p| p.desktop_lyric.weight = v.end());
            }
            SliderEvent::Release(v) => {
                original = None;
                preferences::change(cx, |p| p.desktop_lyric.weight = v.end())
            }
            SliderEvent::Cancel => {
                if let Some(value) = original.take() {
                    preferences::preview(cx, |p| p.desktop_lyric.weight = value);
                }
            }
        });
        Self {
            weight,
            played: cx.new(|cx| color::ColorField::new(color::Target::DesktopPlayed, window, cx)),
            unplayed: cx
                .new(|cx| color::ColorField::new(color::Target::DesktopUnplayed, window, cx)),
            stroke: cx.new(|cx| color::ColorField::new(color::Target::DesktopStroke, window, cx)),
            mask: cx.new(|cx| color::ColorField::new(color::Target::DesktopMask, window, cx)),
            _weight: subscription,
        }
    }
    pub fn sync(&self, scale: f32, window: &mut Window, cx: &mut App) {
        let value = cx.global::<Preferences>().desktop_lyric.weight;
        if self.weight.read(cx).value().end() != value {
            self.weight
                .update(cx, |state, cx| state.set_value(value, window, cx));
        }
        for field in [&self.played, &self.unplayed, &self.stroke, &self.mask] {
            field.update(cx, |f, cx| f.configure(scale, window, cx));
        }
    }
}
impl SettingsView {
    pub(super) fn external_lyrics(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let options: Vec<_> = (20..=96).map(|size| format!("{size} px")).collect();
        let size = crate::select_field::SelectField::new(
            "desktop-lyric-size",
            crate::tr!("settings.font_size"),
            &options,
            cx.global::<Preferences>().desktop_lyric.font_size as usize - 20,
        )
        .scaled(self.scale)
        .on_change(|i, _, cx| {
            preferences::change(cx, |p| p.desktop_lyric.font_size = i as f32 + 20.)
        });
        let align = crate::select_field::SelectField::new(
            "desktop-lyric-align",
            crate::tr!("settings.alignment"),
            &[
                crate::tr!("settings.left_aligned"),
                crate::tr!("settings.center"),
                crate::tr!("settings.right_aligned"),
                crate::tr!("settings.alternating_alignment"),
            ],
            cx.global::<Preferences>().desktop_lyric.alignment,
        )
        .scaled(self.scale)
        .on_change(|i, _, cx| preferences::change(cx, |p| p.desktop_lyric.alignment = i));
        let rows = vec![
            self.toggle(
                "desktop-lyric-enabled",
                (
                    "platform.enable_desktop_lyric",
                    crate::tr!("settings.show_a_floating_lyric_window_on_desktop"),
                ),
                |p| p.desktop_lyric.enabled,
                |p, v| p.desktop_lyric.enabled = v,
                window,
                cx,
            ),
            self.row(
                "settings.font_size",
                crate::tr!("settings.desktop_lyric_text_size_px"),
                size,
                cx,
            ),
            self.row(
                "settings.font_weight",
                crate::tr!("settings.desktop_lyric_text_weight"),
                slider::SettingSlider::new(
                    &self.external_fields.weight,
                    crate::tr!("settings.font_weight"),
                    &[100., 400., 700., 900.],
                )
                .scaled(self.scale),
                cx,
            ),
            self.toggle(
                "desktop-double",
                (
                    "settings.double_line",
                    crate::tr!("settings.show_current_and_next_line_together"),
                ),
                |p| p.desktop_lyric.double_line,
                |p, v| p.desktop_lyric.double_line = v,
                window,
                cx,
            ),
            self.row(
                "settings.alignment",
                crate::tr!("settings.horizontal_alignment_of_lyric_text"),
                align,
                cx,
            ),
            self.toggle(
                "desktop-word",
                (
                    "settings.word_highlight",
                    crate::tr!("settings.render_highlight_progress_per_word"),
                ),
                |p| p.desktop_lyric.word_by_word,
                |p, v| p.desktop_lyric.word_by_word = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-auto-timing",
                (
                    "settings.auto_generate_word_effect",
                    crate::tr!("settings.when_off_only_true_word_synced_lyrics_are_highlighted"),
                ),
                |p| p.desktop_lyric.auto_timing,
                |p, v| p.desktop_lyric.auto_timing = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-translation",
                (
                    "settings.show_translation",
                    crate::tr!("settings.display_translated_lyrics_on_desktop_lyric"),
                ),
                |p| p.desktop_lyric.translation,
                |p, v| p.desktop_lyric.translation = v,
                window,
                cx,
            ),
            self.row(
                "settings.played_color",
                crate::tr!("settings.color_of_played_lyric_text"),
                self.external_fields.played.clone(),
                cx,
            ),
            self.row(
                "settings.unplayed_color",
                crate::tr!("settings.color_of_unplayed_lyric_text"),
                self.external_fields.unplayed.clone(),
                cx,
            ),
            self.row(
                "settings.stroke_color",
                crate::tr!("settings.outline_color_of_lyric_text_transparent_means_stroke_is_off"),
                self.external_fields.stroke.clone(),
                cx,
            ),
            self.toggle(
                "desktop-mask",
                (
                    "settings.text_background_mask",
                    crate::tr!(
                        "settings.add_a_translucent_background_block_behind_each_lyric_line_for"
                    ),
                ),
                |p| p.desktop_lyric.background_mask,
                |p, v| p.desktop_lyric.background_mask = v,
                window,
                cx,
            ),
            self.row(
                "settings.mask_color",
                crate::tr!("settings.color_and_opacity_of_the_text_background_mask"),
                self.external_fields.mask.clone(),
                cx,
            )
            .child_of(
                "settings.text_background_mask",
                cx.global::<Preferences>().desktop_lyric.background_mask,
            ),
            self.toggle(
                "desktop-song-info",
                (
                    "settings.always_show_song_info",
                    crate::tr!(
                        "settings.always_show_track_title_and_artist_otherwise_show_only_on_hove"
                    ),
                ),
                |p| p.desktop_lyric.song_info,
                |p, v| p.desktop_lyric.song_info = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-animation",
                (
                    "settings.line_transition",
                    crate::tr!(
                        "settings.enable_slide_in_slide_out_animation_when_lyric_line_switches"
                    ),
                ),
                |p| p.desktop_lyric.animation,
                |p, v| p.desktop_lyric.animation = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-limit-bounds",
                (
                    "settings.confine_to_screen",
                    crate::tr!(
                        "settings.clamp_window_position_within_the_current_display_s_work_area_w"
                    ),
                ),
                |p| p.desktop_lyric.limit_bounds,
                |p, v| p.desktop_lyric.limit_bounds = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-top",
                (
                    "settings.always_on_top",
                    crate::tr!("settings.keep_desktop_lyric_window_above_others"),
                ),
                |p| p.desktop_lyric.always_on_top,
                |p, v| p.desktop_lyric.always_on_top = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-lock",
                (
                    "settings.lock_window",
                    crate::tr!("settings.make_window_click_through_and_non_draggable"),
                ),
                |p| p.desktop_lyric.locked,
                |p, v| p.desktop_lyric.locked = v,
                window,
                cx,
            ),
        ];
        vec![self.section("assets.desktop_lyric", rows, cx)]
    }
}

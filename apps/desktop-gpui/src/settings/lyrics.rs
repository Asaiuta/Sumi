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
                crate::tr!("settings.font_size_924"),
                crate::tr!("settings.main_lyric_text_size"),
                12.,
                80.,
                1.,
            ),
            Self::Secondary => (
                crate::tr!("settings.translation_font_size"),
                crate::tr!("settings.used_when_following_main_size_is_off"),
                12.,
                48.,
                1.,
            ),
            Self::Weight => (
                crate::tr!("settings.font_weight_928"),
                crate::tr!("settings.lyric_text_weight"),
                100.,
                900.,
                100.,
            ),
            Self::Position => (
                crate::tr!("settings.align_position"),
                crate::tr!("settings.vertical_position_of_active_line_0_top_1_bottom"),
                0.1,
                0.9,
                0.01,
            ),
            Self::Opacity => (
                crate::tr!("settings.inactive_opacity"),
                crate::tr!(
                    "settings.base_opacity_for_non_active_lines_also_applied_to_translations"
                ),
                0.,
                1.,
                0.01,
            ),
            Self::Mass => (
                crate::tr!("settings.mass"),
                crate::tr!("settings.higher_values_make_motion_sluggish_with_more_inertia"),
                0.1,
                5.,
                0.1,
            ),
            Self::Damping => (
                crate::tr!("settings.damping"),
                crate::tr!("settings.higher_values_decay_oscillation_faster_smoother_motion"),
                1.,
                50.,
                0.5,
            ),
            Self::FadeWidth => (
                crate::tr!("settings.fade_width"),
                crate::tr!("settings.gradient_width_ratio_for_word_highlight_mask"),
                0.1,
                1.,
                0.1,
            ),
            Self::Stiffness => (
                crate::tr!("settings.stiffness"),
                crate::tr!("settings.higher_values_make_spring_snap_back_faster"),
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
            p.spring_preset = 6;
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
    states: Vec<Entity<SliderState>>,
    _subscriptions: Vec<Subscription>,
}
impl Ranges {
    pub fn sync(&self, window: &mut Window, cx: &mut App) {
        let style = cx.global::<Preferences>().lyrics;
        for field in Range::ALL {
            let state = &self.states[field as usize];
            let value = field.value(&style);
            if state.read(cx).value().end() != value {
                state.update(cx, |state, cx| state.set_value(value, window, cx));
            }
        }
    }
    pub fn new(cx: &mut Context<SettingsView>) -> Self {
        let mut states = Vec::new();
        let mut subscriptions = Vec::new();
        for field in Range::ALL {
            let (_, _, min, max, step) = field.spec();
            let value = field.value(&cx.global::<Preferences>().lyrics);
            let state = cx.new(|_| {
                SliderState::new()
                    .min(min)
                    .max(max)
                    .step(step)
                    .default_value(value)
            });
            let mut original = None;
            subscriptions.push(cx.subscribe(&state, move |_, _, event, cx| {
                match event {
                    SliderEvent::Change(v) => {
                        let style = &cx.global::<Preferences>().lyrics;
                        original.get_or_insert((field.value(style), style.spring_preset));
                        preferences::preview(cx, |p| field.set(&mut p.lyrics, v.end()));
                    }
                    SliderEvent::Release(v) => {
                        original = None;
                        preferences::change(cx, |p| field.set(&mut p.lyrics, v.end()))
                    }
                    SliderEvent::Cancel => {
                        if let Some((value, preset)) = original.take() {
                            preferences::preview(cx, |p| {
                                field.set(&mut p.lyrics, value);
                                if matches!(field, Range::Mass | Range::Damping | Range::Stiffness)
                                {
                                    p.lyrics.spring_preset = preset;
                                }
                            });
                        }
                    }
                }
                cx.notify();
            }));
            states.push(state);
        }
        Self {
            states,
            _subscriptions: subscriptions,
        }
    }
}
impl SettingsView {
    fn lyric_range(&self, field: Range, cx: &App) -> SettingRow {
        let (label, description, _, _, _) = field.spec();
        let state = &self.lyric_ranges.states[field as usize];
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
        let preset_disabled = preset_parameter && style.spring_preset != 6;
        let disabled =
            preset_disabled || (matches!(field, Range::Secondary) && style.secondary_follows);
        self.row(
            label,
            description,
            super::slider::SettingSlider::new(state, label, marks)
                .scaled(self.scale)
                .disabled(disabled)
                .disabled_opacity(if preset_parameter { 1. } else { 0.4 }),
            cx,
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
                self.lyric_range(Range::Size, cx),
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
                self.lyric_range(Range::Secondary, cx),
                self.lyric_range(Range::Weight, cx),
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
        let alignment = self.row(
            "settings.lyric_alignment",
            crate::tr!("settings.automatically_place_singers_on_opposite_sides_or_align_all_lin"),
            crate::select_field::SelectField::new(
                "lyric-align",
                crate::tr!("settings.lyric_alignment"),
                &[
                    crate::tr!("settings.auto"),
                    crate::tr!("settings.left_aligned"),
                    crate::tr!("settings.center"),
                    crate::tr!("settings.right_aligned"),
                ],
                cx.global::<Preferences>().lyrics.alignment,
            )
            .scaled(self.scale)
            .on_change(|i, _, cx| preferences::change(cx, |p| p.lyrics.alignment = i)),
            cx,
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
                self.row(
                    "settings.spring_preset",
                    crate::tr!("settings.physics_preset_for_lyric_scroll_spring_animation"),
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
                    }),
                    cx,
                ),
                self.lyric_range(Range::Mass, cx),
                self.lyric_range(Range::Damping, cx),
                self.lyric_range(Range::Stiffness, cx),
            ],
            cx,
        );
        let layout = self.section(
            "settings.layout_opacity",
            [
                self.lyric_range(Range::Position, cx),
                self.lyric_range(Range::FadeWidth, cx),
                self.lyric_range(Range::Opacity, cx),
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

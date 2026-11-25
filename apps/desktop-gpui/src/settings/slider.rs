//! Settings sliders share the reference's rail, marks, thumb and hover tooltip.
use super::*;
use crate::value_slider::{SliderStyle, primitive};
use gpui_kit::base::{Placement, Positioner};

pub(super) struct PreferenceSlider {
    pub state: Entity<SliderState>,
    _subscription: Subscription,
}

pub(super) enum PreferenceSliderEdit<T> {
    Preview(f32),
    Commit(f32),
    Cancel(T),
}

impl PreferenceSlider {
    pub fn field(
        cx: &mut Context<SettingsView>,
        range: [f32; 3],
        read: impl Fn(&Preferences) -> f32 + 'static,
        write: impl Fn(&mut Preferences, f32) + 'static,
    ) -> Self {
        Self::new(
            cx,
            range,
            read,
            |value| value,
            move |p, edit| {
                let value = match edit {
                    PreferenceSliderEdit::Preview(value) | PreferenceSliderEdit::Commit(value) => {
                        value
                    }
                    PreferenceSliderEdit::Cancel(value) => value,
                };
                write(p, value);
            },
        )
    }

    pub fn new<T: Copy + 'static>(
        cx: &mut Context<SettingsView>,
        [min, max, step]: [f32; 3],
        read: impl Fn(&Preferences) -> T + 'static,
        to_slider: impl Fn(T) -> f32,
        apply: impl Fn(&mut Preferences, PreferenceSliderEdit<T>) + 'static,
    ) -> Self {
        let value = to_slider(read(cx.global::<Preferences>()));
        let state = cx.new(|_| {
            SliderState::new()
                .min(min)
                .max(max)
                .step(step)
                .default_value(value)
        });
        let mut original = None;
        let subscription = cx.subscribe(&state, move |_, _, event, cx| {
            match event {
                SliderEvent::Change(value) => {
                    original.get_or_insert_with(|| read(cx.global::<Preferences>()));
                    preferences::preview(cx, |p| {
                        apply(p, PreferenceSliderEdit::Preview(value.end()))
                    });
                }
                SliderEvent::Release(value) => {
                    original = None;
                    preferences::change(cx, |p| {
                        apply(p, PreferenceSliderEdit::Commit(value.end()))
                    });
                }
                SliderEvent::Cancel => {
                    if let Some(value) = original.take() {
                        preferences::preview(cx, |p| apply(p, PreferenceSliderEdit::Cancel(value)));
                    }
                }
            }
            cx.notify();
        });
        Self {
            state,
            _subscription: subscription,
        }
    }
}

pub(super) fn sync(state: &Entity<SliderState>, value: f32, window: &mut Window, cx: &mut App) {
    if state.read(cx).value().end() != value {
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

struct Interaction {
    hovered: bool,
    dragging: bool,
    bounds: Bounds<Pixels>,
    _events: Subscription,
}

#[derive(IntoElement)]
pub(super) struct SettingSlider {
    state: Entity<SliderState>,
    label: &'static str,
    marks: Vec<(f32, SharedString)>,
    format: fn(f32) -> String,
    disabled: bool,
    scale: f32,
    disabled_opacity: f32,
}

pub(super) fn number(value: f32) -> String {
    format!("{value:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

impl SettingSlider {
    pub fn new(state: &Entity<SliderState>, label: &'static str, marks: &[f32]) -> Self {
        Self {
            state: state.clone(),
            label,
            marks: marks.iter().map(|v| (*v, number(*v).into())).collect(),
            format: number,
            disabled: false,
            scale: 1.,
            disabled_opacity: 0.4,
        }
    }

    pub fn scaled(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
    pub fn percent(mut self) -> Self {
        self.format = |v| format!("{:.0}%", v * 100.);
        for (value, label) in &mut self.marks {
            *label = (self.format)(*value).into();
        }
        self
    }
    pub fn gigabytes(mut self) -> Self {
        self.format = |v| format!("{v:.0}G");
        for (value, label) in &mut self.marks {
            *label = (self.format)(*value).into();
        }
        self
    }

    pub fn disabled_opacity(mut self, opacity: f32) -> Self {
        self.disabled_opacity = opacity;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for SettingSlider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = self.scale;
        let unit = move |value| px(value * scale);
        let id = ElementId::from(("setting-slider", self.state.entity_id()));
        let interaction =
            window.use_keyed_state((id.clone(), "interaction"), cx, |_, cx| Interaction {
                hovered: false,
                dragging: false,
                bounds: Bounds::default(),
                _events: cx.subscribe(&self.state, |this: &mut Interaction, _, event, cx| {
                    this.dragging = matches!(event, SliderEvent::Change(_));
                    cx.notify();
                }),
            });
        let slider = self.state.read(cx);
        let min = slider.min_value();
        let max = slider.max_value();
        let ratio = (slider.value().end() - min) / (max - min);
        let bounds = interaction.read(cx).bounds;
        let value = (self.format)(slider.value().end());
        let width = f32::from(bounds.size.width);
        let thumb_x = primitive::horizontal_thumb_center_x(width, ratio, 5. * scale);
        let colors = crate::theme::colors(cx);
        let hover =
            !self.disabled && (interaction.read(cx).hovered || interaction.read(cx).dragging);
        let presence = Presence::new((id.clone(), "tooltip"), hover)
            .transition(crate::controls::ease_out(200))
            .sample(window, cx);
        let thumb_hover = interaction.clone();
        let measure = interaction.downgrade();
        let disabled = self.disabled;
        div()
            .id(id)
            .w_full()
            .relative()
            .cursor_pointer()
            .when(disabled, |el| {
                el.opacity(self.disabled_opacity).cursor_not_allowed()
            })
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = measure.update(cx, |this, cx| {
                            if this.bounds != bounds {
                                this.bounds = bounds;
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(primitive::render(
                &self.state,
                primitive::Appearance {
                    style: SliderStyle {
                        ink: colors.accent,
                        track: tint(colors.ink, 0.12),
                        height: 14. * scale,
                        rail: 4. * scale,
                        thumb: 14. * scale,
                        vertical: false,
                    },
                    ratio,
                    thumb: 14. * scale,
                    fill: primitive::Fill::Start,
                    disabled,
                    label: self.label.into(),
                    vertical_bleed: 0.,
                    overlay: None,
                    horizontal_thumb_x: Some(thumb_x),
                },
                move |hovered, _, cx| {
                    thumb_hover.update(cx, |this, cx| {
                        this.hovered = *hovered;
                        cx.notify();
                    });
                },
            ))
            .child(
                div()
                    .relative()
                    .w_full()
                    .mt(unit(6.))
                    .h(unit(18.))
                    .text_size(unit(12.))
                    .line_height(unit(12.))
                    .text_color(tint(colors.muted, 0.5))
                    .children(
                        self.marks
                            .into_iter()
                            .enumerate()
                            .map(|(index, (value, label))| {
                                let ratio = (value - min) / (max - min);
                                let measured = window.text_system().shape_line(
                                    label.clone(),
                                    unit(12.),
                                    &crate::typography::runs(
                                        &label,
                                        app_font(cx),
                                        tint(colors.muted, 0.5),
                                    ),
                                    None,
                                );
                                let state = self.state.clone();
                                div()
                                    .id(("mark", index))
                                    .absolute()
                                    .w(measured.width)
                                    .whitespace_nowrap()
                                    .left(relative(ratio))
                                    .ml(-measured.width
                                        * if ratio <= 0. {
                                            0.
                                        } else if ratio >= 1. {
                                            1.
                                        } else {
                                            0.5
                                        })
                                    .hover(|el| el.text_color(tint(colors.muted, 0.8)))
                                    .child(label)
                                    .on_click(move |_, window, cx| {
                                        if disabled {
                                            return;
                                        }
                                        state.update(cx, |state, cx| {
                                            state.set_value(value, window, cx);
                                            cx.emit(SliderEvent::Change(state.value()));
                                            cx.emit(SliderEvent::Release(state.value()));
                                        });
                                    })
                            }),
                    ),
            )
            .when(presence.should_render(), |el| {
                let anchor = Bounds::new(
                    point(
                        bounds.left()
                            + px((ratio * width)
                                .clamp(24. * scale, (width - 24. * scale).max(24. * scale))),
                        bounds.top(),
                    ),
                    size(unit(0.), unit(0.)),
                );
                el.child(
                    deferred(
                        Positioner::side(anchor)
                            .placement(Placement::Top)
                            .offset(unit(8.))
                            .margin(unit(8.))
                            .child(
                                div()
                                    .id("setting-slider-tooltip")
                                    .role(Role::Tooltip)
                                    .opacity(presence.progress)
                                    .px(unit(8.))
                                    .py(unit(4.))
                                    .rounded(unit(8.))
                                    .border_1()
                                    .border_color(tint(colors.border, 0.3))
                                    .bg(rgb(colors.bright))
                                    .text_color(rgb(colors.ink))
                                    .text_size(unit(12.))
                                    .line_height(unit(16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .shadow_lg()
                                    .child(value),
                            ),
                    )
                    .with_priority(300),
                )
            })
    }
}

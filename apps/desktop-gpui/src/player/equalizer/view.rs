use super::{EqualizerDialog, data::Curve};
use crate::{
    controls::{ActionButton, tint, toggle_scaled},
    modal::Presentation,
    select_field::SelectField,
    typography::label,
    value_slider::SliderStyle,
};
use gpui_kit::{base::Dialog, prelude::FluentBuilder, *};
use sumi_application::{config::EQ_PRESETS, config::EngineSettingsUpdate};

pub(super) fn labels() -> [&'static str; 11] {
    [
        crate::tr!("player.preamp"),
        "31",
        "62",
        "125",
        "250",
        "500",
        "1k",
        "2k",
        "4k",
        "8k",
        "16k",
    ]
}

impl EqualizerDialog {
    fn body(
        &mut self,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let mut body = div()
            .id("equalizer-body")
            .px(p.unit(20.))
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(p.unit(12.));
        let Some(snapshot) = &self.snapshot else {
            return body
                .child(label(self.error.clone().unwrap_or_else(|| {
                    crate::tr!("player.reading_equalizer_settings").into()
                })))
                .into_any_element();
        };
        let enabled = snapshot.desired.eq_enabled;
        let fir = snapshot.desired.eq_type == sumi_application::config::EqType::Fir;
        let busy = self.terminal || self.gesture.is_some();
        let pending = snapshot
            .apply_status
            .iter()
            .filter(|(field, _)| field.starts_with("eq_") || *field == "fir_taps")
            .filter_map(|(_, status)| {
                use sumi_application::audio_settings::AudioSettingsApplyState;
                status.message.clone().or_else(|| match status.state {
                    AudioSettingsApplyState::Pending => {
                        Some(crate::tr!("player.working_waiting_for_the_audio_pipeline").into())
                    }
                    AudioSettingsApplyState::Failed => {
                        Some(crate::tr!("player.the_equalizer_is_not_active_yet").into())
                    }
                    _ => None,
                })
            })
            .collect::<std::collections::BTreeSet<_>>();
        let owner = cx.entity().downgrade();
        let presets: [&str; EQ_PRESETS.len() + 1] = std::array::from_fn(|index| {
            EQ_PRESETS
                .get(index)
                .map_or(crate::tr!("player.custom"), |preset| preset.name)
        });
        let preset = SelectField::new(
            "equalizer-preset",
            crate::tr!("player.equalizer_presets"),
            &presets,
            self.curve.preset(),
        )
        .width(152.)
        .scaled(p.scale)
        .disabled(!enabled || busy)
        .on_change(move |index, _, cx| {
            if let Some(preset) = EQ_PRESETS.get(index) {
                let _ = owner.update(cx, |this, cx| {
                    let curve = Curve {
                        bands: preset.gains,
                        preamp: this.curve.preamp,
                    };
                    this.change(curve.patch(), cx);
                });
            }
        });
        let owner = cx.entity().downgrade();
        let toggle = toggle_scaled(
            "equalizer-enabled",
            crate::tr!("player.enable_equalizer"),
            enabled,
            p.scale,
            window,
            cx,
        )
        .disabled(busy)
        .on_change(move |value, _, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.change(
                    EngineSettingsUpdate {
                        eq_enabled: Some(value),
                        ..Default::default()
                    },
                    cx,
                )
            });
        });
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(p.unit(12.))
                .child(
                    div()
                        .text_color(rgb(colors.muted))
                        .child(label(crate::tr!("player.preset"))),
                )
                .child(preset)
                .child(div().flex_1())
                .child(toggle),
        );
        let owner = cx.entity().downgrade();
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(p.unit(12.))
                .child(
                    div()
                        .text_color(rgb(colors.muted))
                        .child(label(crate::tr!("player.mode"))),
                )
                .child(
                    SelectField::new(
                        "equalizer-mode",
                        crate::tr!("player.equalizer_mode"),
                        &["IIR", "FIR"],
                        usize::from(fir),
                    )
                    .width(152.)
                    .scaled(p.scale)
                    .disabled(busy)
                    .on_change(move |index, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.change(
                                EngineSettingsUpdate {
                                    eq_type: Some(if index == 0 { "IIR" } else { "FIR" }.into()),
                                    ..Default::default()
                                },
                                cx,
                            )
                        });
                    }),
                ),
        );
        let mut sliders = div()
            .flex()
            .items_stretch()
            .gap(p.unit(4.))
            .w_full()
            .px(p.unit(16.))
            .py(p.unit(12.))
            .rounded(p.unit(8.))
            .border_1()
            .border_color(tint(colors.accent, 0.2))
            .bg(rgb(colors.panel))
            .when(!enabled, |el| el.opacity(0.5));
        for (index, name) in labels().iter().enumerate() {
            if index == 1 {
                sliders = sliders.child(
                    div()
                        .w(p.unit(1.))
                        .mx(p.unit(6.))
                        .flex_shrink_0()
                        .bg(tint(colors.ink, 0.12)),
                );
            }
            self.sliders[index].update(cx, |slider, cx| {
                slider.configure(
                    self.curve.ratio(index),
                    SliderStyle {
                        ink: colors.accent,
                        track: tint(colors.ink, 0.12),
                        height: 160. * p.scale,
                        rail: 5. * p.scale,
                        thumb: 16. * p.scale,
                        vertical: true,
                    },
                    !enabled || self.terminal || !self.open,
                    window,
                    cx,
                )
            });
            let value = self.curve.value(index);
            let gain = if value == 0. {
                "0dB".to_owned()
            } else if value > 0. {
                format!("+{value:.0}dB")
            } else {
                format!("{value:.0}dB")
            };
            sliders = sliders.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(p.unit(8.))
                    .child(
                        div()
                            .h(p.unit(16.))
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .text_color(tint(colors.muted, 0.7))
                            .child(label(gain)),
                    )
                    .child(self.sliders[index].clone())
                    .child(
                        div()
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .whitespace_nowrap()
                            .text_color(rgb(colors.muted))
                            .child(label(*name)),
                    ),
            );
        }
        body = body.child(sliders);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_size(p.unit(12.))
                    .child(label(crate::tf!("player.update_failed", error = error))),
            );
        }
        for message in pending {
            body = body.child(
                div()
                    .text_size(p.unit(12.))
                    .text_color(rgb(colors.muted))
                    .child(label(message)),
            );
        }
        body.into_any_element()
    }
}
impl Render for EqualizerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("equalizer", self.open, window, cx);
        if !p.visible || self.dismissed {
            return div().absolute();
        }
        let body = self.body(&p, window, cx);
        let disabled = !self.ready()
            || self.gesture.is_some()
            || self.snapshot.as_ref().is_none_or(|s| !s.desired.eq_enabled);
        let footer = p
            .footer()
            .when(self.error.is_some(), |footer| {
                footer.child(
                    ActionButton::labeled("equalizer-retry", crate::tr!("cloud.retry"), 36.)
                        .scaled(p.scale)
                        .disabled(self.terminal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error = None;
                            if let Some(service_config) = &this.service_config {
                                service_config
                                    .update(cx, |service_config, cx| service_config.refresh(cx));
                            }
                        })),
                )
            })
            .child(
                ActionButton::labeled("equalizer-reset", crate::tr!("assets.reset"), 36.)
                    .scaled(p.scale)
                    .fill(0.12)
                    .disabled(disabled)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.change(Curve::default().patch(), cx)),
                    ),
            )
            .child(
                ActionButton::labeled("equalizer-close", crate::tr!("account.close"), 36.)
                    .scaled(p.scale)
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            );
        let owner = cx.entity().downgrade();
        let open = self.open;
        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.close(window, cx));
                })
                .backdrop(p.backdrop())
                .popup(
                    p.frame(crate::tr!("assets.equalizer"), 540., false, window, cx)
                        .child(body)
                        .child(footer),
                ),
        )
    }
}

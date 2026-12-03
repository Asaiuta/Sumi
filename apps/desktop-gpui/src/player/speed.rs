use crate::{
    controls::{ActionButton, tint, toggle_scaled},
    modal::{FocusRestore, Presentation},
    service_adapter::Client,
    service_config::{Configuration, ServiceConfig},
    typography::label,
    value_slider::{NumericSlider, NumericSliderEvent, SliderFill, SliderStyle},
};
use gpui_kit::{base::Dialog, prelude::FluentBuilder, *};
use std::sync::Arc;
use sumi_application::application::{
    AppServices,
    playback::{PlaybackSpeed, SpeedSnapshot},
};

#[derive(Clone)]
struct Data(SpeedSnapshot);
impl Configuration for Data {
    type Change = PlaybackSpeed;
    const TOPIC: u16 = crate::updates::OUTPUT;
    async fn load(app: &AppServices) -> anyhow::Result<Self> {
        Ok(Self(app.playback().snapshot()?.result().await?.speed))
    }
    async fn commit(&self, app: &AppServices, change: Self::Change) -> anyhow::Result<Self> {
        Ok(Self(app.playback().speed(change)?.result().await?.speed))
    }
}

pub(super) struct SpeedDialog {
    open: bool,
    visible: bool,
    dismissed: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    service_config: Entity<ServiceConfig<Data>>,
    sliders: [Entity<NumericSlider>; 2],
    draft: PlaybackSpeed,
    dragging: bool,
    pending: Option<PlaybackSpeed>,
    _observation: Subscription,
    _events: Vec<Subscription>,
    _visibility: Vec<Subscription>,
}
impl SpeedDialog {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service_config = cx.new(|_| ServiceConfig::new(client));
        let sliders = [
            cx.new(|cx| {
                let mut slider = NumericSlider::new(1. / 30., crate::tr!("speed.speed"), cx);
                slider.set_fill(SliderFill::Start, cx);
                slider
            }),
            cx.new(|cx| NumericSlider::new(1. / 24., crate::tr!("speed.pitch"), cx)),
        ];
        let events = sliders
            .iter()
            .enumerate()
            .map(|(index, slider)| {
                cx.subscribe(slider, move |this: &mut Self, _, event, cx| {
                    match event {
                        NumericSliderEvent::Change(ratio) | NumericSliderEvent::Release(ratio) => {
                            if index == 0 {
                                this.draft.speed = ((0.5 + ratio * 1.5) * 20.).round() / 20.;
                            } else {
                                this.draft.semitones = (-12. + ratio * 24.).round() as i8;
                            }
                            this.dragging = matches!(event, NumericSliderEvent::Change(_));
                            if !this.dragging {
                                this.commit(cx);
                            }
                        }
                        NumericSliderEvent::Cancel => {
                            this.dragging = false;
                            this.restore_draft(cx);
                        }
                    }
                    cx.notify();
                })
            })
            .collect();
        let observation = cx.observe(&service_config, |this: &mut Self, _, cx| {
            if !this.service_config.read(cx).busy() {
                if let Some(controls) = this.pending.take() {
                    this.service_config
                        .update(cx, |service_config, cx| service_config.change(controls, cx));
                } else if !this.dragging {
                    this.restore_draft(cx);
                }
            }
            if this.open && this.visible {
                cx.notify();
            }
        });
        let visibility = crate::visibility::observe(window, cx, |this: &mut Self, visible, cx| {
            this.visible = visible;
            if this.open && visible {
                this.service_config
                    .update(cx, |service_config, cx| service_config.refresh(cx));
            } else {
                this.suspend(cx);
            }
        });
        Self {
            open: false,
            visible: crate::visibility::is_visible(window, cx),
            dismissed: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            service_config,
            sliders,
            draft: PlaybackSpeed::default(),
            dragging: false,
            pending: None,
            _observation: observation,
            _events: events,
            _visibility: visibility,
        }
    }
    fn restore_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(value) = &self.service_config.read(cx).value {
            self.draft = value.0.desired;
        }
    }
    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.open && self.visible {
            let draft = self.draft;
            if self.service_config.read(cx).busy() {
                self.pending = Some(draft);
            } else {
                self.service_config
                    .update(cx, |service_config, cx| service_config.change(draft, cx));
            }
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.dismissed = false;
        self.visible = crate::visibility::is_visible(window, cx);
        self.restore.capture(window, cx);
        self.focus.focus(window, cx);
        self.service_config
            .update(cx, |service_config, cx| service_config.refresh(cx));
        cx.notify();
    }
    fn suspend(&mut self, cx: &mut Context<Self>) {
        self.dragging = false;
        self.pending = None;
        self.service_config
            .update(cx, |service_config, _| service_config.suspend());
        for slider in &self.sliders {
            slider.update(cx, |slider, cx| slider.set_active(false, cx));
        }
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.suspend(cx);
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
        }
        self.dismissed = true;
        cx.notify();
    }
    fn body(
        &mut self,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let service_config = self.service_config.read(cx);
        let disabled = service_config.disabled();
        let error = service_config.error.clone();
        let value = service_config.value.clone();
        let mut body = div().px(p.unit(20.)).flex().flex_col().gap(p.unit(16.));
        if let Some(error) = error {
            body = body.child(label(error));
        }
        if value.as_ref().is_some_and(|value| value.0.failed) {
            body = body.child(label(crate::tr!("speed.failed")));
        }
        for (index, slider) in self.sliders.iter().enumerate() {
            let ratio = if index == 0 {
                (self.draft.speed - 0.5) / 1.5
            } else {
                (f32::from(self.draft.semitones) + 12.) / 24.
            };
            slider.update(cx, |slider, cx| {
                slider.set_label(
                    if index == 0 {
                        crate::tr!("speed.speed")
                    } else {
                        crate::tr!("speed.pitch")
                    },
                    cx,
                );
                slider.set_active(self.open && self.visible, cx);
                slider.configure(
                    ratio,
                    SliderStyle {
                        ink: colors.accent,
                        track: tint(colors.ink, 0.15),
                        height: 14. * p.scale,
                        rail: 4. * p.scale,
                        thumb: 14. * p.scale,
                        vertical: false,
                    },
                    (disabled && !self.dragging) || (index == 1 && !self.draft.preserve_pitch),
                    window,
                    cx,
                );
            });
        }
        let mut presets = div().flex().gap(p.unit(6.));
        for (index, speed) in [0.5, 0.75, 1., 1.25, 1.5, 2.].into_iter().enumerate() {
            presets = presets.child(
                div().flex_1().min_w_0().child(
                    ActionButton::labeled(("speed-preset", index), &format!("{speed}x"), 32.)
                        .scaled(p.scale)
                        .w_full()
                        .fill(0.)
                        .when(self.draft.speed == speed, |button| {
                            button.tonal(colors.accent)
                        })
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.draft.speed = speed;
                            this.commit(cx);
                        })),
                ),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(p.unit(10.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(label(crate::tr!("speed.speed")))
                        .child(
                            div()
                                .text_color(rgb(colors.accent))
                                .child(label(format!("{:.2}x", self.draft.speed))),
                        ),
                )
                .child(presets)
                .child(self.sliders[0].clone()),
        );
        let owner = cx.entity().downgrade();
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(p.unit(16.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(p.unit(4.))
                        .child(label(crate::tr!("speed.pitchSync")))
                        .child(
                            div()
                                .text_size(p.unit(12.))
                                .text_color(rgb(colors.muted))
                                .child(label(crate::tr!("speed.pitchSyncTip"))),
                        ),
                )
                .child(
                    toggle_scaled(
                        "speed-sync",
                        crate::tr!("speed.pitchSync"),
                        self.draft.preserve_pitch,
                        p.scale,
                        window,
                        cx,
                    )
                    .disabled(disabled)
                    .on_change(move |enabled, _, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.draft.preserve_pitch = enabled;
                            this.commit(cx);
                        });
                    }),
                ),
        );
        body.child(
            div()
                .flex()
                .flex_col()
                .gap(p.unit(8.))
                .when(!self.draft.preserve_pitch, |el| el.opacity(0.5))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(label(crate::tr!("speed.pitch")))
                        .child(label(crate::tf!(
                            "speed.semitones",
                            value = if self.draft.semitones > 0 {
                                format!("+{}", self.draft.semitones)
                            } else {
                                self.draft.semitones.to_string()
                            }
                        ))),
                )
                .child(self.sliders[1].clone()),
        )
        .into_any_element()
    }
}
impl Render for SpeedDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("playback-speed", self.open, window, cx);
        if !p.visible || self.dismissed {
            return div().absolute();
        }
        let body = self.body(&p, window, cx);
        let disabled = self.service_config.read(cx).disabled();
        let footer = p.footer().child(
            ActionButton::labeled("speed-reset", crate::tr!("speed.reset"), 36.)
                .scaled(p.scale)
                .disabled(disabled)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.draft = PlaybackSpeed::default();
                    this.commit(cx);
                })),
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
                    p.frame(crate::tr!("speed.title"), 440., false, window, cx)
                        .child(body)
                        .child(footer),
                ),
        )
    }
}

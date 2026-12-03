//! Volume presentation and hover lifecycle, shared by the bar and full player.
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::{reveal, tint},
    service_adapter::{Client, Command},
    theme::{app_font, circle},
    value_slider::{
        SliderKind, SliderStyle, ValueSlider, volume_gain as gain, volume_position as position,
    },
};
use gpui_kit::{
    base::{Popup, motion::Presence},
    prelude::FluentBuilder,
    *,
};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Presentation {
    Bar,
    Full,
    Inline,
}

pub struct VolumeControl {
    client: Arc<Client>,
    slider: Entity<ValueSlider>,
    gain: f64,
    last_volume: f64,
    ink: u32,
    presentation: Presentation,
    open: bool,
    hovered: [bool; 2],
    close: Option<Task<()>>,
    _updates: Task<()>,
}

impl VolumeControl {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client.updates.subscribe(crate::updates::PLAYBACK);
        let source = client.clone();
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                let gain = source.state.snapshot().playback.volume;
                if this
                    .update(cx, |this, cx| {
                        if this.gain != gain {
                            this.gain = gain;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let gain = client.state.snapshot().playback.volume;
        let slider = cx.new(|cx| ValueSlider::new(client.clone(), SliderKind::Volume, cx));
        Self {
            client,
            slider,
            gain,
            last_volume: 0.7,
            ink: crate::theme::colors(cx).accent,
            presentation: Presentation::Bar,
            open: false,
            hovered: [false; 2],
            close: None,
            _updates: task,
        }
    }

    pub(super) fn configure(
        &mut self,
        ink: u32,
        presentation: Presentation,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        let layout_changed = self.presentation != presentation;
        let changed = self.ink != ink || layout_changed;
        self.ink = ink;
        self.presentation = presentation;
        if !active || layout_changed {
            self.hovered = [false; 2];
            self.close = None;
            if self.open {
                self.open = false;
                cx.notify();
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn hover(&mut self, region: usize, hovered: bool, cx: &mut Context<Self>) {
        self.hovered[region] = hovered;
        self.close = None;
        if self.hovered.iter().any(|hovered| *hovered) {
            self.open = true;
            cx.notify();
        } else {
            self.close = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if !this.hovered.iter().any(|hovered| *hovered) {
                        this.open = false;
                    }
                    this.close = None;
                    cx.notify();
                });
            }));
        }
    }

    fn set_gain(&mut self, gain: f64, cx: &mut Context<Self>) {
        self.gain = gain;
        self.client.send(Command::Volume(gain));
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let gain = if self.gain > 0. {
            self.last_volume = self.gain;
            0.
        } else {
            self.last_volume
        };
        self.set_gain(gain, cx);
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = f32::from(event.delta.pixel_delta(px(16.)).y);
        if delta != 0. {
            self.set_gain(
                gain(position(self.gain) + if delta > 0. { 0.05 } else { -0.05 }),
                cx,
            );
            cx.stop_propagation();
        }
    }
}

impl Render for VolumeControl {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = self.ink;
        let full = self.presentation != Presentation::Bar;
        let inline = self.presentation == Presentation::Inline;
        let percent = (position(self.gain) * 100.).round();
        let icon = if percent == 0. {
            Icon::VolumeX
        } else if percent < 50. {
            Icon::Volume1
        } else {
            Icon::Volume
        };
        self.slider.update(cx, |slider, cx| {
            slider.configure(
                Some(position(self.gain) as f32),
                1.,
                SliderStyle {
                    ink,
                    track: tint(
                        if full {
                            ink
                        } else {
                            crate::theme::colors(cx).ink
                        },
                        if full { 0.25 } else { 0.12 },
                    ),
                    height: if inline { 20. } else { 120. },
                    rail: if inline { 8. } else { 5. },
                    thumb: if inline { 0. } else { 15. },
                    vertical: !inline,
                },
                window,
                cx,
            )
        });
        let slider = self.slider.clone();
        let view = cx.entity().downgrade();
        let presence = Presence::new("volume-reveal", self.open)
            .transition(reveal(self.open))
            .sample(window, cx);
        let trigger = circle(
            "volume",
            "player.mute_or_restore_volume",
            if inline { Icon::AmSpeaker } else { icon },
            if inline { 32. } else { 40. },
            if full {
                ink
            } else {
                crate::theme::colors(cx).muted
            },
        )
        .glyph(if inline { 32. } else { 20. })
        .content_opacity(if full { 0.5 } else { 1. })
        .hover_fill(if full { 0.1 } else { 0.08 })
        .on_scroll(cx.listener(Self::wheel))
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_mute(cx);
            cx.stop_propagation();
        }));
        if inline {
            return div()
                .id("inline-volume")
                .w_full()
                .h(px(40.))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(trigger)
                .child(div().flex_1().min_w_0().child(slider))
                .child(
                    svg()
                        .path(Icon::AmSpeakerMax.path())
                        .w(px(43.))
                        .h(px(40.))
                        .text_color(tint(ink, 0.5)),
                );
        }
        let popup = Popup::new("volume-popup", trigger)
            .anchor(Anchor::BottomCenter)
            .offset(px(6.))
            .when(presence.should_render(), |popup| {
                let hover = view.clone();
                let content = div()
                    .id("volume-content")
                    .role(Role::Dialog)
                    .occlude()
                    .font(app_font(cx))
                    .w(px(if full { 54. } else { 52. }))
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .rounded(px(12.))
                    .bg(if full {
                        tokens::GLASS_BACKGROUND
                    } else {
                        rgb(crate::theme::colors(cx).panel).into()
                    })
                    .text_color(rgb(if full {
                        ink
                    } else {
                        crate::theme::colors(cx).ink
                    }))
                    .when(full, |el| el.border_1().border_color(tokens::GLASS_BORDER))
                    .shadow_lg()
                    .relative()
                    .top(px(6. * (1. - presence.progress)))
                    .opacity(presence.progress)
                    .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                    .on_hover(move |value, _, cx| {
                        let _ = hover.update(cx, |this, cx| this.hover(1, *value, cx));
                    })
                    .on_scroll(move |event, window, cx| {
                        let _ = view.update(cx, |this, cx| this.wheel(event, window, cx));
                    })
                    .child(slider);
                popup.content(content)
            });
        div()
            .id("volume-hover-region")
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|this, hovered, _, cx| this.hover(0, *hovered, cx)))
            .child(popup)
    }
}

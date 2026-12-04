//! Volume presentation and hover lifecycle, shared by the bar and full player.
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::{reveal, tint},
    latest_request::LatestRequest,
    service_adapter::{Client, Command},
    theme::{app_font, circle},
    value_slider::{
        SliderKind, SliderStyle, ValueSlider, VolumeSliderEvent, volume_gain as gain,
        volume_position as position,
    },
};
use gpui_kit::{
    base::{Popup, motion::Presence},
    prelude::FluentBuilder,
    *,
};
use std::{sync::Arc, time::Duration};
use sumi_application::application::{AppServices, settings::PreviewPatch};
use sumi_application::config::EngineSettingsUpdate;

enum Edit {
    Preview {
        session_id: String,
        seq: u64,
        volume: f64,
    },
    Commit {
        session_id: String,
        volume: f64,
    },
    Cancel(String),
}

impl Edit {
    fn is_preview(&self) -> bool {
        matches!(self, Self::Preview { .. })
    }

    async fn run(self, services: AppServices) -> anyhow::Result<bool> {
        let settings = services.settings();
        match self {
            Self::Preview {
                session_id,
                seq,
                volume,
            } => {
                let result = settings
                    .preview(session_id, seq, PreviewPatch::Volume(volume as f32))?
                    .result()
                    .await?;
                Ok(result.accepted)
            }
            Self::Commit { session_id, volume } => {
                let result = settings
                    .commit(
                        EngineSettingsUpdate {
                            volume: Some(volume as f32),
                            ..Default::default()
                        },
                        None,
                        Some(session_id.clone()),
                    )?
                    .result()
                    .await?;
                if let Err(error) = result {
                    settings.cancel_preview(session_id)?.result().await?;
                    return Err(anyhow::anyhow!(error));
                }
                Ok(true)
            }
            Self::Cancel(session_id) => {
                settings.cancel_preview(session_id)?.result().await?;
                Ok(true)
            }
        }
    }
}

struct Gesture {
    session_id: String,
    seq: u64,
}

impl Gesture {
    fn new() -> Self {
        static NEXT_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            session_id: format!(
                "native-volume-{}-{}",
                std::process::id(),
                NEXT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ),
            seq: 0,
        }
    }
}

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
    dragging: bool,
    gesture: Option<Gesture>,
    lane: LatestRequest<Edit>,
    work: Option<Task<()>>,
    close: Option<Task<()>>,
    _slider_events: Subscription,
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
        let slider = cx.new(|cx| ValueSlider::new(client.clone(), SliderKind::Volume, None, cx));
        let slider_events = cx.subscribe(&slider, |this, _, event, cx| {
            this.slider_event(*event, cx);
        });
        Self {
            client,
            slider,
            gain,
            last_volume: 0.7,
            ink: crate::theme::colors(cx).accent,
            presentation: Presentation::Bar,
            open: false,
            hovered: [false; 2],
            dragging: false,
            gesture: None,
            lane: LatestRequest::default(),
            work: None,
            close: None,
            _slider_events: slider_events,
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
            self.dragging = false;
            self.close = None;
            if self.open {
                self.open = false;
                cx.notify();
            }
        }
        self.slider.update(cx, |slider, cx| {
            if layout_changed {
                slider.set_active(false, cx);
            }
            slider.set_active(active, cx);
        });
        if changed {
            cx.notify();
        }
    }

    fn hover(&mut self, region: usize, hovered: bool, cx: &mut Context<Self>) {
        self.hovered[region] = hovered;
        self.close = None;
        if self.dragging || self.hovered.iter().any(|hovered| *hovered) {
            self.open = true;
            cx.notify();
        } else {
            self.schedule_close(cx);
        }
    }

    fn slider_event(&mut self, event: VolumeSliderEvent, cx: &mut Context<Self>) {
        match event {
            VolumeSliderEvent::Change(position) => {
                self.dragging = true;
                self.close = None;
                if !self.open {
                    self.open = true;
                }
                self.gain = gain(position);
                let (session_id, seq) = {
                    let gesture = self.gesture.get_or_insert_with(Gesture::new);
                    gesture.seq = gesture.seq.saturating_add(1);
                    (gesture.session_id.clone(), gesture.seq)
                };
                self.enqueue(
                    Edit::Preview {
                        session_id,
                        seq,
                        volume: self.gain,
                    },
                    cx,
                );
            }
            VolumeSliderEvent::Release(position) => {
                self.dragging = false;
                self.gain = gain(position);
                self.close = None;
                if !self.hovered.iter().any(|hovered| *hovered) {
                    self.schedule_close(cx);
                }
                if let Some(gesture) = self.gesture.take() {
                    self.enqueue(
                        Edit::Commit {
                            session_id: gesture.session_id,
                            volume: self.gain,
                        },
                        cx,
                    );
                } else {
                    self.client.send(Command::Volume(self.gain));
                }
            }
            VolumeSliderEvent::Cancel => {
                self.dragging = false;
                self.close = None;
                if !self.hovered.iter().any(|hovered| *hovered) {
                    self.schedule_close(cx);
                }
                if let Some(gesture) = self.gesture.take() {
                    self.enqueue(Edit::Cancel(gesture.session_id), cx);
                }
            }
        }
        cx.notify();
    }

    fn enqueue(&mut self, edit: Edit, cx: &mut Context<Self>) {
        self.lane.replace(edit);
        self.pump(cx);
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, edit)) = self.lane.start() else {
            return;
        };
        let preview = edit.is_preview();
        let services = self.client.services.clone();
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = edit.run(services).await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                if this.lane.finish(generation) {
                    match result {
                        Ok(false) if preview => {
                            if this.gesture.is_some() {
                                let mut gesture = Gesture::new();
                                gesture.seq = 1;
                                let edit = Edit::Preview {
                                    session_id: gesture.session_id.clone(),
                                    seq: gesture.seq,
                                    volume: this.gain,
                                };
                                this.gesture = Some(gesture);
                                this.lane.replace(edit);
                            }
                        }
                        Ok(_) => {}
                        Err(error) => {
                            this.client.report_message(crate::i18n::error(&error));
                        }
                    }
                }
                this.pump(cx);
                cx.notify();
            });
        }));
    }

    fn schedule_close(&mut self, cx: &mut Context<Self>) {
        self.close = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.dragging && !this.hovered.iter().any(|hovered| *hovered) {
                    this.open = false;
                }
                this.close = None;
                cx.notify();
            });
        }));
    }

    fn set_gain(&mut self, gain: f64, cx: &mut Context<Self>) {
        self.gain = gain;
        if let Some(gesture) = self.gesture.take() {
            self.enqueue(
                Edit::Commit {
                    session_id: gesture.session_id,
                    volume: gain,
                },
                cx,
            );
        } else {
            self.client.send(Command::Volume(gain));
        }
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

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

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

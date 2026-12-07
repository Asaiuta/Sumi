//! Read-only negotiated output; the request/subscription owner exists only while open.
use crate::{
    controls::{ActionButton, tint},
    modal::{FocusRestore, Presentation},
    service_adapter::Client,
    service_config::{Configuration, ServiceConfig},
    typography::label,
};
use anyhow::Result;
use gpui_kit::{prelude::FluentBuilder, *};
use std::{convert::Infallible, sync::Arc};
use sumi_application::application::{AppServices, playback::PlaybackSnapshot};

#[derive(Clone)]
struct OutputData(PlaybackSnapshot);
impl Configuration for OutputData {
    type Change = Infallible;
    const TOPIC: u32 = crate::updates::SETTINGS | crate::updates::OUTPUT;
    async fn load(app: &AppServices) -> Result<Self> {
        Ok(Self(app.playback().snapshot()?.result().await?))
    }
    async fn commit(&self, _: &AppServices, change: Infallible) -> Result<Self> {
        match change {}
    }
    fn apply(&mut self, change: &Infallible) {
        match *change {}
    }
    fn same_field(left: &Infallible, _: &Infallible) -> bool {
        match *left {}
    }
}

pub(super) struct OutputDialog {
    client: Arc<Client>,
    open: bool,
    dismissed: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    service_config: Option<Entity<ServiceConfig<OutputData>>>,
    observation: Option<Subscription>,
    value: Option<OutputData>,
    error: Option<crate::i18n::Message>,
    _visibility: Vec<Subscription>,
}
impl OutputDialog {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let visibility = crate::visibility::observe(window, cx, |this, visible, cx| {
            if this.open {
                this.stop_reading();
                if visible {
                    this.subscribe(cx);
                }
            }
        });
        Self {
            client,
            open: false,
            dismissed: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            service_config: None,
            observation: None,
            value: None,
            error: None,
            _visibility: visibility,
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.value = None;
        self.error = None;
        self.restore.capture(window, cx);
        self.focus.focus(window, cx);
        self.subscribe(cx);
        self.open = true;
        self.dismissed = false;
        cx.notify();
    }
    fn subscribe(&mut self, cx: &mut Context<Self>) {
        let service_config = cx.new(|_| ServiceConfig::<OutputData>::new(self.client.clone()));
        self.observation = Some(cx.observe(&service_config, |this, service_config, cx| {
            this.value = service_config.read(cx).value().cloned();
            this.error = service_config.read(cx).error().cloned();
            cx.notify();
        }));
        service_config.update(cx, |service_config, cx| service_config.refresh(cx));
        self.service_config = Some(service_config);
    }
    fn stop_reading(&mut self) {
        self.observation = None;
        self.service_config = None;
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.stop_reading();
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
        }
        // Another main-window modal must not overlap this dialog's exit animation.
        self.dismissed = true;
        cx.notify();
    }
    fn body(&self, p: &Presentation, cx: &App) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let body = div()
            .id("output-info-body")
            .px(p.unit(20.))
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(p.unit(16.));
        if let Some(error) = &self.error {
            return body
                .child(label(crate::tf!(
                    "player.could_not_read_output_information",
                    error = error
                )))
                .into_any_element();
        }
        let Some(OutputData(state)) = &self.value else {
            return body
                .child(label(crate::tr!("player.reading_output_information")))
                .into_any_element();
        };
        let output = state.output.as_ref();
        let mut stats = div().flex().gap(p.unit(8.));
        for (title, value) in [
            (
                crate::tr!("player.sample_rate"),
                output.map(|o| sample_rate(o.sample_rate)),
            ),
            (
                crate::tr!("player.sample_bit_depth"),
                output.map(|o| format!("{} bit", o.bits_per_sample)),
            ),
            (
                crate::tr!("player.pcm_bitrate"),
                output.map(|o| pcm_rate(o.sample_rate, o.channels, o.bits_per_sample)),
            ),
            (
                crate::tr!("player.channels"),
                output.map(|o| channels(o.channels)),
            ),
        ] {
            stats = stats.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(p.unit(56.))
                    .border_1()
                    .border_color(tint(colors.border, 0.8))
                    .rounded(p.unit(8.))
                    .bg(rgb(colors.bright))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .text_color(rgb(colors.muted))
                            .child(label(title)),
                    )
                    .child(
                        div()
                            .text_size(p.unit(14.))
                            .line_height(p.unit(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label(value.unwrap_or_else(|| "--".into()))),
                    ),
            );
        }
        let row = || div().flex().gap(p.unit(16.));
        let output_section = div()
            .flex()
            .flex_col()
            .gap(p.unit(8.))
            .child(section(crate::tr!("assets.output_information"), p, cx))
            .when(output.is_none(), |el| {
                el.child(
                    div()
                        .text_size(p.unit(12.))
                        .text_color(rgb(colors.muted))
                        .child(label(crate::tr!(
                            "player.no_audio_output_is_currently_open"
                        ))),
                )
            })
            .child(
                row()
                    .child(pair(
                        crate::tr!("player.sample_format"),
                        output.map(|o| o.sample_format.clone()),
                        p,
                        cx,
                    ))
                    .child(pair(
                        crate::tr!("player.output_mode"),
                        output.map(|o| {
                            if o.exclusive_mode {
                                crate::tr!("player.exclusive_mode")
                            } else {
                                crate::tr!("player.shared_mode")
                            }
                            .into()
                        }),
                        p,
                        cx,
                    )),
            )
            .child(pair(
                crate::tr!("player.output_device"),
                output.map(|o| o.device_name.clone()),
                p,
                cx,
            ));
        let settings_section = div()
            .flex()
            .flex_col()
            .gap(p.unit(8.))
            .child(section(crate::tr!("player.processing_settings"), p, cx))
            .child(
                row()
                    .child(pair(
                        crate::tr!("player.target_sample_rate"),
                        Some(
                            state
                                .target_samplerate
                                .map(sample_rate)
                                .unwrap_or_else(|| crate::tr!("player.match_source").into()),
                        ),
                        p,
                        cx,
                    ))
                    .child(pair(
                        crate::tr!("player.resampling_quality"),
                        Some(
                            match state.resample_quality.as_str() {
                                "low" => crate::tr!("player.fast"),
                                "std" => crate::tr!("downloads.standard"),
                                "hq" => crate::tr!("player.high"),
                                "uhq" => crate::tr!("downloads.very_high"),
                                _ => crate::tr!("list_actions.unknown"),
                            }
                            .into(),
                        ),
                        p,
                        cx,
                    )),
            )
            .child(
                row()
                    .child(pair(
                        crate::tr!("player.equalizer_type"),
                        Some(state.eq_type.to_uppercase()),
                        p,
                        cx,
                    ))
                    .child(pair(
                        crate::tr!("player.loudness_normalization"),
                        Some(
                            if state.loudness_enabled {
                                crate::tr!("player.enabled")
                            } else {
                                crate::tr!("player.off")
                            }
                            .into(),
                        ),
                        p,
                        cx,
                    )),
            );
        body.child(stats)
            .child(output_section)
            .child(settings_section)
            .child(pair(
                crate::tr!("speed.title"),
                Some(format!(
                    "{:.2}x · {:+}",
                    state.speed.effective.speed,
                    if state.speed.effective.preserve_pitch {
                        state.speed.effective.semitones
                    } else {
                        0
                    }
                )),
                p,
                cx,
            ))
            .into_any_element()
    }
}
fn section(title: &'static str, p: &Presentation, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(p.unit(8.))
        .child(
            div()
                .w(p.unit(4.))
                .h(p.unit(12.))
                .rounded(p.unit(2.))
                .bg(rgb(crate::theme::colors(cx).accent)),
        )
        .child(div().font_weight(FontWeight::SEMIBOLD).child(label(title)))
}
fn pair(title: &'static str, value: Option<String>, p: &Presentation, cx: &App) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_start()
        .gap(p.unit(8.))
        .text_size(p.unit(12.))
        .line_height(p.unit(16.))
        .child(
            div()
                .flex_shrink_0()
                .text_color(rgb(crate::theme::colors(cx).muted))
                .child(label(title)),
        )
        .child(
            div()
                .min_w_0()
                .child(label(value.unwrap_or_else(|| "--".into()))),
        )
}
fn sample_rate(rate: u32) -> String {
    format!("{} kHz", f64::from(rate) / 1000.)
}
fn channels(count: u16) -> String {
    match count {
        1 => crate::tr!("player.mono_1").into(),
        2 => crate::tr!("player.stereo_2").into(),
        _ => crate::tf!("player.channels_521", count = count),
    }
}
fn pcm_rate(rate: u32, channels: u16, bits: u16) -> String {
    format!(
        "{} kbps",
        u64::from(rate) * u64::from(channels) * u64::from(bits) / 1000
    )
}
impl Render for OutputDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("output-info", self.open, window, cx);
        if !p.visible || self.dismissed {
            return div().absolute();
        }
        let body = self.body(&p, cx);
        let footer = p
            .footer()
            .when(self.error.is_some(), |footer| {
                footer.child(
                    ActionButton::labeled("output-info-retry", crate::tr!("cloud.retry"), 36.)
                        .scaled(p.scale)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(service_config) = &this.service_config {
                                service_config
                                    .update(cx, |service_config, cx| service_config.retry(cx));
                            }
                        })),
                )
            })
            .child(
                ActionButton::labeled("output-info-close", crate::tr!("account.close"), 36.)
                    .scaled(p.scale)
                    .fill(0.12)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            );
        let view = cx.entity().downgrade();
        let open = self.open;
        div().absolute().child(
            p.dialog(cx)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .popup(
                    p.frame(
                        crate::tr!("assets.output_information"),
                        460.,
                        false,
                        window,
                        cx,
                    )
                    .child(body)
                    .child(footer),
                ),
        )
    }
}

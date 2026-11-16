//! Read-only negotiated output; the request/subscription owner exists only while open.
use crate::{
    client::Client,
    controls::{ActionButton, tint},
    modal::Presentation,
    settings::remote::{Configuration, Remote},
    typography::label,
};
use anyhow::Result;
use gpui_kit::{base::Dialog, prelude::FluentBuilder, *};
use lyne_app::application::{AppServices, playback::PlaybackSnapshot};
use std::{convert::Infallible, sync::Arc};

#[derive(Clone)]
struct OutputData(PlaybackSnapshot);
impl Configuration for OutputData {
    type Change = Infallible;
    const TOPIC: u16 = crate::updates::SETTINGS | crate::updates::OUTPUT;
    async fn load(app: &AppServices) -> Result<Self> {
        Ok(Self(app.playback().snapshot()?.result().await?))
    }
    async fn commit(&self, _: &AppServices, change: Infallible) -> Result<Self> {
        match change {}
    }
}

pub(super) struct OutputDialog {
    client: Arc<Client>,
    open: bool,
    dismissed: bool,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    remote: Option<Entity<Remote<OutputData>>>,
    observation: Option<Subscription>,
    value: Option<OutputData>,
    error: Option<String>,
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
            restore: None,
            remote: None,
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
        self.restore = window.focused(cx);
        self.focus.focus(window, cx);
        self.subscribe(cx);
        self.open = true;
        self.dismissed = false;
        cx.notify();
    }
    fn subscribe(&mut self, cx: &mut Context<Self>) {
        let remote = cx.new(|_| Remote::<OutputData>::new(self.client.clone()));
        self.observation = Some(cx.observe(&remote, |this, remote, cx| {
            this.value = remote.read(cx).value.clone();
            this.error = remote.read(cx).error.clone();
            cx.notify();
        }));
        remote.update(cx, |remote, cx| remote.refresh(cx));
        self.remote = Some(remote);
    }
    fn stop_reading(&mut self) {
        self.observation = None;
        self.remote = None;
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.stop_reading();
        if let Some(restore) = self.restore.take() {
            restore.focus(window, cx);
        }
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
                .child(label(format!("无法读取输出信息：{error}")))
                .into_any_element();
        }
        let Some(OutputData(state)) = &self.value else {
            return body.child(label("正在读取输出信息…")).into_any_element();
        };
        let output = state.output.as_ref();
        let mut stats = div().flex().gap(p.unit(8.));
        for (title, value) in [
            ("采样率", output.map(|o| sample_rate(o.sample_rate))),
            (
                "样本位深",
                output.map(|o| format!("{} bit", o.bits_per_sample)),
            ),
            (
                "PCM 码率",
                output.map(|o| pcm_rate(o.sample_rate, o.channels, o.bits_per_sample)),
            ),
            ("声道", output.map(|o| channels(o.channels))),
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
            .child(section("输出信息", p, cx))
            .when(output.is_none(), |el| {
                el.child(
                    div()
                        .text_size(p.unit(12.))
                        .text_color(rgb(colors.muted))
                        .child(label("当前没有已打开的音频输出")),
                )
            })
            .child(
                row()
                    .child(pair(
                        "样本格式",
                        output.map(|o| o.sample_format.clone()),
                        p,
                        cx,
                    ))
                    .child(pair(
                        "输出模式",
                        output.map(|o| {
                            if o.exclusive_mode {
                                "独占模式"
                            } else {
                                "共享模式"
                            }
                            .into()
                        }),
                        p,
                        cx,
                    )),
            )
            .child(pair(
                "输出设备",
                output.map(|o| o.device_name.clone()),
                p,
                cx,
            ));
        let settings_section = div()
            .flex()
            .flex_col()
            .gap(p.unit(8.))
            .child(section("处理设置", p, cx))
            .child(
                row()
                    .child(pair(
                        "目标采样率",
                        Some(
                            state
                                .target_samplerate
                                .map(sample_rate)
                                .unwrap_or_else(|| "跟随音源".into()),
                        ),
                        p,
                        cx,
                    ))
                    .child(pair(
                        "重采样质量",
                        Some(
                            match state.resample_quality.as_str() {
                                "low" => "快速",
                                "std" => "标准",
                                "hq" => "高",
                                "uhq" => "极高",
                                _ => "未知",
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
                        "均衡器类型",
                        Some(state.eq_type.to_uppercase()),
                        p,
                        cx,
                    ))
                    .child(pair(
                        "响度标准化",
                        Some(
                            if state.loudness_enabled {
                                "已启用"
                            } else {
                                "已关闭"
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
        1 => "单声道 · 1".into(),
        2 => "立体声 · 2".into(),
        _ => format!("{count} 声道"),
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
                    ActionButton::labeled("output-info-retry", "重试", "", 36.)
                        .scaled(p.scale)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(remote) = &this.remote {
                                remote.update(cx, |remote, cx| remote.refresh(cx));
                            }
                        })),
                )
            })
            .child(
                ActionButton::labeled("output-info-close", "关闭", "", 36.)
                    .scaled(p.scale)
                    .fill(0.12)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            );
        let view = cx.entity().downgrade();
        let open = self.open;
        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .backdrop(p.backdrop())
                .popup(
                    p.frame("输出信息", 460., false, window, cx)
                        .child(body)
                        .child(footer),
                ),
        )
    }
}

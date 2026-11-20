use super::*;
use crate::{
    controls::ActionButton,
    mcp::{
        Change, Mcp, Status,
        config::{Agent, Plan},
    },
    typography::label,
};
use std::sync::Arc;

pub(super) struct Ai {
    service: Arc<Mcp>,
    status: Status,
    port: Entity<InputState>,
    request: Option<Task<()>>,
    config: Option<String>,
    config_open: bool,
    generation: u64,
    agents: Vec<Agent>,
    plan: Option<Plan>,
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    visible: bool,
    _input: Subscription,
}
impl Ai {
    pub fn new(service: Arc<Mcp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let port = cx.new(|cx| {
            InputState::new(window, cx).default_value(crate::mcp::DEFAULT_PORT.to_string())
        });
        let subscription = cx.subscribe_in(&port, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                match input.read(cx).value().parse::<u16>() {
                    Ok(port) if port >= 1024 && port != this.status.port => {
                        this.change(Change::Port(port), cx)
                    }
                    Ok(port) if port == this.status.port => {}
                    _ => crate::feedback::show("端口应为 1024–65535", true, cx),
                }
            }
        });
        Self {
            service,
            status: Status {
                port: crate::mcp::DEFAULT_PORT,
                ..Status::default()
            },
            port,
            request: None,
            config: None,
            config_open: false,
            generation: 0,
            agents: vec![],
            plan: None,
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
            restore_focus: None,
            visible: false,
            _input: subscription,
        }
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        self.load(None, cx);
    }
    pub fn is_open(&self) -> bool {
        self.config_open
    }
    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        self.load(Some(change), cx);
    }
    fn load(&mut self, change: Option<Change>, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let service = self.service.clone();
        let background = cx.background_executor().spawn(async move {
            match change {
                Some(change) => service.change(change),
                None => Ok(service.status()),
            }
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = background.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                match result {
                    Ok(status) => this.status = status,
                    Err(error) => {
                        crate::feedback::show(format!("MCP 配置失败：{error:#}"), true, cx)
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn open_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let service = self.service.clone();
        let handle = window.window_handle();
        let generation = self.generation;
        let background = cx.background_executor().spawn(async move {
            let config = service.client_config()?;
            let home = std::env::var_os("USERPROFILE")
                .map(std::path::PathBuf::from)
                .context("用户目录不可用")?;
            anyhow::Ok((config, crate::mcp::config::agents(&home)))
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = background.await;
            let _ = handle.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.request = None;
                    if !this.visible || this.generation != generation {
                        cx.notify();
                        return;
                    }
                    match result {
                        Ok((config, agents)) => {
                            this.config = Some(config);
                            this.config_open = true;
                            this.agents = agents;
                            this.restore_focus = window.focused(cx);
                            this.focus.focus(window, cx);
                        }
                        Err(error) => {
                            crate::feedback::show(format!("读取 MCP 配置失败：{error:#}"), true, cx)
                        }
                    }
                    cx.notify();
                })
            });
        }));
        cx.notify();
    }
    fn prepare(&mut self, agent: Agent, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() || !self.config_open {
            return;
        }
        let Some(config) = self.config.clone() else {
            return;
        };
        let handle = window.window_handle();
        let background = cx
            .background_executor()
            .spawn(async move { Plan::prepare(agent, &config) });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = background.await;
            let _ = handle.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.request = None;
                    match result {
                        Ok(plan) => {
                            if !this.config_open {
                                return;
                            }
                            this.plan = Some(plan);
                            this.confirm_focus.focus(window, cx);
                        }
                        Err(error) => {
                            crate::feedback::show(format!("无法配置客户端：{error:#}"), true, cx)
                        }
                    }
                    cx.notify();
                })
            });
        }));
        cx.notify();
    }
    fn confirm(&mut self, accepted: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let Some(plan) = self.plan.take() else {
            return;
        };
        self.focus.focus(window, cx);
        if accepted {
            let path = plan.agent.path.clone();
            let work = cx.background_executor().spawn(async move { plan.apply() });
            self.request = Some(cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.request = None;
                    match result {
                        Ok(()) => {
                            for agent in &mut this.agents {
                                if agent.path == path {
                                    agent.configured = true;
                                }
                            }
                            crate::feedback::show("配置成功", false, cx);
                        }
                        Err(error) => {
                            crate::feedback::show(format!("写入配置失败：{error:#}"), true, cx)
                        }
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config_open = false;
        self.plan = None;
        if let Some(focus) = self.restore_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }
    pub fn suspend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = false;
        self.generation = self.generation.wrapping_add(1);
        self.dismiss(window, cx);
    }
}
use anyhow::Context as _;

impl SettingsView {
    pub(super) fn ai(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let model = self.ai.read(cx);
        let state = model.status.clone();
        let busy = model.request.is_some();
        let port = model.port.clone();
        let view = self.ai.clone();
        let scale = self.scale;
        let colors = crate::theme::colors(cx);
        let address = format!(
            "http://127.0.0.1:{}/mcp",
            state.listening_port.unwrap_or(state.port)
        );
        let copy_address = address.clone();
        let card = div()
            .flex()
            .items_center()
            .gap(self.unit(12.))
            .px(self.unit(16.))
            .py(self.unit(12.))
            .rounded(self.unit(12.))
            .bg(rgb(colors.panel))
            .text_size(self.unit(14.))
            .text_color(rgb(colors.muted))
            .child(div().size(self.unit(8.)).rounded_full().bg(rgb(
                if state.listening_port.is_some() {
                    0x22c55e
                } else {
                    0xef4444
                },
            )))
            .child(label(if state.listening_port.is_some() {
                "MCP 服务运行中"
            } else {
                "MCP 服务未运行"
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(self.unit(12.))
                    .py(self.unit(8.))
                    .rounded(self.unit(8.))
                    .bg(tint(colors.ink, 0.05))
                    .text_ellipsis()
                    .child(address),
            )
            .child(
                ActionButton::new("mcp-address", "复制地址", 32., colors.ink)
                    .icon("复制歌词")
                    .glyph(16.)
                    .scaled(scale)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_address.clone()))
                    }),
            )
            .child(
                ActionButton::labeled("mcp-restart", "重启服务", "", 32.)
                    .scaled(scale)
                    .disabled(busy || !state.enabled)
                    .on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.change(Change::Restart, cx))
                    }),
            );
        let mut rows = vec![SettingRow::block("MCP 状态", card)];
        if let Some(error) = state.error {
            rows.push(SettingRow::block(
                "MCP 错误",
                div().text_color(rgb(0xef4444)).child(label(error)),
            ));
        }
        let view = self.ai.clone();
        rows.push(
            self.row(
                "启用 MCP 服务",
                "启用本地 MCP 服务，让 AI Agent 接入应用生态，按需扩展能力",
                crate::controls::toggle_scaled(
                    "mcp-enabled",
                    "启用 MCP 服务",
                    state.enabled,
                    scale,
                    window,
                    cx,
                )
                .disabled(busy)
                .on_change(move |value, _, _, cx| {
                    view.update(cx, |this, cx| this.change(Change::Enabled(value), cx))
                }),
                cx,
            ),
        );
        if state.enabled {
            let decrement = self.ai.clone();
            let increment = self.ai.clone();
            let port_input = crate::text_input::TextInput::new(&port)
                .text_center()
                .prefix(
                    ActionButton::new("mcp-port-minus", "减少端口", 24., colors.ink)
                        .icon("最小化")
                        .glyph(14.)
                        .scaled(scale)
                        .disabled(busy || state.port <= 1024)
                        .on_click(move |_, _, cx| {
                            decrement.update(cx, |this, cx| {
                                this.change(
                                    Change::Port(this.status.port.saturating_sub(1).max(1024)),
                                    cx,
                                )
                            })
                        }),
                )
                .suffix(
                    ActionButton::new("mcp-port-plus", "增加端口", 24., colors.ink)
                        .icon("创建歌单")
                        .glyph(14.)
                        .scaled(scale)
                        .disabled(busy || state.port == u16::MAX)
                        .on_click(move |_, _, cx| {
                            increment.update(cx, |this, cx| {
                                this.change(Change::Port(this.status.port.saturating_add(1)), cx)
                            })
                        }),
                );
            if !busy
                && !port.read(cx).focus_handle(cx).is_focused(window)
                && port.read(cx).value().as_str() != state.port.to_string()
            {
                port.update(cx, |input, cx| {
                    input.set_value(state.port.to_string(), window, cx)
                });
            }
            rows.push(
                self.row(
                    "监听端口",
                    "修改端口后需要点击“重启服务”生效（1024–65535）",
                    crate::text_input::field(
                        "mcp-port",
                        port_input,
                        busy,
                        crate::text_input::FieldSurface {
                            scale,
                            background: colors.panel,
                        },
                        window,
                        cx,
                    )
                    .w(self.unit(200.)),
                    cx,
                )
                .child_of("启用 MCP 服务", true),
            );
            let view = self.ai.clone();
            rows.push(
                self.row(
                    "MCP 配置详情",
                    "查看并复制 AI Agent 连接所需的 MCP 配置",
                    ActionButton::labeled("mcp-config", "配置", "", 32.)
                        .scaled(scale)
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.open_config(window, cx))
                        }),
                    cx,
                )
                .child_of("启用 MCP 服务", true),
            );
        }
        vec![Section {
            title: "MCP",
            beta: true,
            rows,
        }]
    }
}

impl Render for Ai {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p =
            crate::modal::Presentation::sample("mcp-config-dialog", self.config_open, window, cx);
        if !p.visible {
            self.config = None;
            self.agents.clear();
            return div().into_any_element();
        }
        let Some(config) = self.config.clone() else {
            return div().into_any_element();
        };
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let copy = config.clone();
        let body = div()
            .id("mcp-config-scroll")
            .min_h_0()
            .overflow_y_scroll()
            .px(p.unit(20.))
            .flex()
            .flex_col()
            .gap(p.unit(12.))
            .child(
                div()
                    .relative()
                    .rounded(p.unit(8.))
                    .bg(tint(colors.ink, 0.05))
                    .px(p.unit(16.))
                    .py(p.unit(14.))
                    .text_size(p.unit(13.))
                    .text_color(rgb(colors.muted))
                    .line_height(p.unit(24.))
                    .child(
                        div()
                            .id("mcp-config-code")
                            .overflow_x_scroll()
                            .child(label(config)),
                    )
                    .child(
                        div().absolute().right(p.unit(10.)).top(p.unit(10.)).child(
                            ActionButton::new("mcp-copy-config", "复制配置", 32., colors.ink)
                                .icon("复制歌词")
                                .glyph(16.)
                                .scaled(p.scale)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                }),
                        ),
                    ),
            )
            .when(!self.agents.is_empty(), |d| {
                d.child(label(
                    "检测到以下 AI Agent 应用，支持的平台可一键写入 MCP 配置",
                ))
            })
            .children(self.agents.iter().enumerate().map(|(index, agent)| {
                let agent = agent.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(p.unit(10.))
                    .p(p.unit(10.))
                    .rounded(p.unit(12.))
                    .border_1()
                    .border_color(tint(colors.border, 0.3))
                    .bg(rgb(colors.panel))
                    .child(
                        div().flex_1().min_w_0().child(label(agent.name)).child(
                            div()
                                .text_size(p.unit(12.))
                                .text_color(rgb(colors.muted))
                                .text_ellipsis()
                                .child(label(agent.path.display().to_string())),
                        ),
                    )
                    .child(
                        ActionButton::labeled(
                            ("mcp-inject", index),
                            if !agent.injectable {
                                "暂不支持"
                            } else if agent.configured {
                                "已配置"
                            } else {
                                "一键配置"
                            },
                            "",
                            32.,
                        )
                        .scaled(p.scale)
                        .disabled(self.request.is_some() || !agent.injectable || agent.configured)
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.prepare(agent.clone(), window, cx),
                        )),
                    )
            }));
        let dialog = Dialog::new(cx)
            .layer(3, self.plan.is_none())
            .focus_handle(self.focus.clone())
            .request_close(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.dismiss(window, cx));
            })
            .backdrop(p.backdrop())
            .popup(
                p.frame("MCP 配置详情", 600., false, window, cx)
                    .child(body)
                    .child(
                        p.footer().child(
                            ActionButton::labeled("mcp-config-close", "关闭", "", 36.)
                                .primary()
                                .scaled(p.scale)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(Cancel), cx)
                                }),
                        ),
                    ),
            );
        let view = cx.entity().downgrade();
        let message = self.plan.as_ref().map(|plan| format!("在 {} 中新增 lyne MCP 配置（地址与连接密钥如上）。现有条目保持不变，写入前保存备份。\n{}", plan.agent.name, plan.agent.path.display())).unwrap_or_default();
        div()
            .child(dialog)
            .child(
                crate::confirmation::Confirmation::new(
                    "mcp-inject-confirm",
                    self.plan.is_some(),
                    "写入客户端配置？",
                    message,
                    self.confirm_focus.clone(),
                    move |accepted, window, cx| {
                        let _ = view.update(cx, |this, cx| this.confirm(accepted, window, cx));
                    },
                )
                .layer(4, true)
                .busy(self.request.is_some()),
            )
            .into_any_element()
    }
}

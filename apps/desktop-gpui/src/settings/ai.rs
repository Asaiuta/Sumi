use super::*;
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::ActionButton,
    mcp::{
        Change, Mcp, Status,
        config::{Agent, Connection, Plan},
    },
    typography::label,
};
use std::sync::Arc;

#[derive(Clone)]
struct ConfigPreview {
    connection: Connection,
    text: SharedString,
}

pub(super) struct Ai {
    pub(super) vcp: Entity<super::vcp::VcpSettings>,
    _vcp: Subscription,
    service: Arc<Mcp>,
    status: Status,
    port: Entity<InputState>,
    request: Option<Task<()>>,
    config: Option<ConfigPreview>,
    config_open: bool,
    generation: u64,
    agents: Vec<Agent>,
    plan: Option<Plan>,
    focus: FocusHandle,
    confirm_focus: FocusHandle,
    restore_focus: crate::modal::FocusRestore,
    visible: bool,
    _input: Subscription,
}
impl Ai {
    pub fn new(
        service: Arc<Mcp>,
        vcp_service: Arc<crate::vcp::Vcp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let vcp = cx.new(|cx| super::vcp::VcpSettings::new(vcp_service, window, cx));
        let vcp_subscription = cx.observe(&vcp, |_, _, cx| cx.notify());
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
                    _ => crate::feedback::show(
                        crate::tm!("settings.enter_a_port_from_1024_to_65535"),
                        true,
                        cx,
                    ),
                }
            }
        });
        Self {
            vcp,
            _vcp: vcp_subscription,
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
            restore_focus: crate::modal::FocusRestore::default(),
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
                    Err(error) => crate::feedback::show(
                        crate::i18n::error(&error)
                            .context("settings.mcp_configuration_failed", "error"),
                        true,
                        cx,
                    ),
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
            let connection = service.client_config()?;
            let config = ConfigPreview {
                text: connection.copy_text()?.into(),
                connection,
            };
            let home = std::env::var_os("USERPROFILE")
                .map(std::path::PathBuf::from)
                .context(crate::tm!("settings.the_user_directory_is_unavailable"))?;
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
                            this.restore_focus.capture(window, cx);
                            this.focus.focus(window, cx);
                        }
                        Err(error) => crate::feedback::show(
                            crate::i18n::error(&error)
                                .context("settings.could_not_read_mcp_configuration", "error"),
                            true,
                            cx,
                        ),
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
            .spawn(async move { Plan::prepare(agent, &config.connection) });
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
                        Err(error) => crate::feedback::show(
                            crate::i18n::error(&error)
                                .context("settings.could_not_configure_client", "error"),
                            true,
                            cx,
                        ),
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
                            crate::feedback::show(
                                crate::tm!("settings.configured_successfully"),
                                false,
                                cx,
                            );
                        }
                        Err(error) => crate::feedback::show(
                            crate::i18n::error(&error)
                                .context("settings.could_not_write_configuration", "error"),
                            true,
                            cx,
                        ),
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
        self.restore_focus.restore_if(
            self.focus.contains_focused(window, cx)
                || self.confirm_focus.contains_focused(window, cx)
                || self.port.focus_handle(cx).contains_focused(window, cx),
            window,
            cx,
        );
        cx.notify();
    }
    pub fn suspend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vcp
            .update(cx, |settings, cx| settings.clear_key(window, cx));
        self.visible = false;
        self.generation = self.generation.wrapping_add(1);
        self.dismiss(window, cx);
    }
}
use anyhow::Context as _;

impl SettingsView {
    pub(super) fn ai(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let model = self.ai.read(cx);
        let vcp = model.vcp.clone();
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
        let card = || {
            div()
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
                        tokens::SUCCESS
                    } else {
                        tokens::ERROR
                    },
                )))
                .child(label(if state.listening_port.is_some() {
                    crate::tr!("settings.mcp_server_is_running")
                } else {
                    crate::tr!("settings.mcp_server_is_not_running")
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
                    ActionButton::new(
                        "mcp-address",
                        "settings.copy_address",
                        Icon::Copy,
                        32.,
                        colors.ink,
                    )
                    .glyph(16.)
                    .scaled(scale)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_address.clone()))
                    }),
                )
                .child(
                    ActionButton::labeled(
                        "mcp-restart",
                        crate::tr!("settings.restart_server"),
                        32.,
                    )
                    .scaled(scale)
                    .disabled(busy || !state.enabled)
                    .on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.change(Change::Restart, cx))
                    }),
                )
        };
        let mut rows = vec![self.block(settings::MCP_STATUS, card)];
        if settings::MCP_ERROR.is_available(self, cx) {
            let error = state.error.unwrap_or_default();
            rows.push(self.block(settings::MCP_ERROR, || {
                div().text_color(rgb(tokens::ERROR)).child(label(error))
            }));
        }
        let view = self.ai.clone();
        rows.push(self.row(
            settings::ENABLE_MCP_SERVER,
            |window, cx| {
                crate::controls::toggle_scaled(
                    "mcp-enabled",
                    crate::i18n::text(settings::ENABLE_MCP_SERVER.key),
                    state.enabled,
                    scale,
                    window,
                    cx,
                )
                .disabled(busy)
                .on_change(move |value, _, _, cx| {
                    view.update(cx, |this, cx| this.change(Change::Enabled(value), cx))
                })
            },
            cx,
            window,
        ));
        if settings::LISTEN_PORT.is_available(self, cx) {
            let decrement = self.ai.clone();
            let increment = self.ai.clone();
            let port_input = crate::text_input::TextInput::new(&port)
                .text_center()
                .prefix(
                    ActionButton::new(
                        "mcp-port-minus",
                        "settings.decrease_port",
                        Icon::Minus,
                        24.,
                        colors.ink,
                    )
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
                    ActionButton::new(
                        "mcp-port-plus",
                        "settings.increase_port",
                        Icon::Plus,
                        24.,
                        colors.ink,
                    )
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
            rows.push(self.row(
                settings::LISTEN_PORT,
                |window, cx| {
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
                    .w(self.unit(200.))
                },
                cx,
                window,
            ));
            let view = self.ai.clone();
            rows.push(self.row(
                settings::MCP_CONFIGURATION,
                |_window, _cx| {
                    ActionButton::labeled("mcp-config", crate::tr!("settings.configure"), 32.)
                        .scaled(scale)
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.open_config(window, cx))
                        })
                },
                cx,
                window,
            ));
        }
        vec![
            unavailable::section("settings.group_models", self, cx),
            self.section("MCP", rows, cx)
                .with_status(super::Status::Beta),
            self.vcp_section(vcp, window, cx),
        ]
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
        let copy = config.text.clone();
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
                            .child(label(config.text)),
                    )
                    .child(
                        div().absolute().right(p.unit(10.)).top(p.unit(10.)).child(
                            ActionButton::new(
                                "mcp-copy-config",
                                "settings.copy_configuration",
                                Icon::Copy,
                                32.,
                                colors.ink,
                            )
                            .glyph(16.)
                            .scaled(p.scale)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                            }),
                        ),
                    ),
            )
            .when(!self.agents.is_empty(), |d| {
                d.child(label(crate::tr!(
                    "settings.detected_the_following_ai_agents_supported_apps_can_be_configu"
                )))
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
                                crate::tr!("settings.unavailable")
                            } else if agent.configured {
                                crate::tr!("settings.configured")
                            } else {
                                crate::tr!("settings.configure_664")
                            },
                            32.,
                        )
                        .scaled(p.scale)
                        .disabled(self.request.is_some() || !agent.injectable || agent.configured)
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.prepare(agent.clone(), window, cx),
                        )),
                    )
            }));
        let dialog = p
            .dialog(cx)
            .layer(3, self.plan.is_none())
            .focus_handle(self.focus.clone())
            .request_close(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.dismiss(window, cx));
            })
            .popup(
                p.frame(
                    crate::i18n::text(settings::MCP_CONFIGURATION.key),
                    600.,
                    false,
                    window,
                    cx,
                )
                .child(body)
                .child(
                    p.footer().child(
                        ActionButton::labeled("mcp-config-close", crate::tr!("account.close"), 36.)
                            .primary()
                            .scaled(p.scale)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(Cancel), cx)),
                    ),
                ),
            );
        let view = cx.entity().downgrade();
        let message = self
            .plan
            .as_ref()
            .map(|plan| {
                crate::tf!(
                    "settings.add_a_sumi_mcp_entry_to_using_the_address_and_connection_key_s",
                    a0 = plan.agent.name,
                    a1 = plan.agent.path.display()
                )
            })
            .unwrap_or_default();
        div()
            .child(dialog)
            .child(
                crate::confirmation::Confirmation::new(
                    "mcp-inject-confirm",
                    self.plan.is_some(),
                    crate::tr!("settings.write_client_configuration"),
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

describe_settings! {
    MCP_STATUS = Setting::text(
        Category::AiIntegration,
        "settings.mcp_status",
        "settings.mcp_status",
    );
    MCP_ERROR = Setting::text(
        Category::AiIntegration,
        "settings.mcp_error",
        "settings.mcp_error",
    ).when(mcp_failed);
    ENABLE_MCP_SERVER = Setting::text(
        Category::AiIntegration,
        "settings.enable_mcp_server",
        "settings.enable_the_local_mcp_server_so_ai_agents_can_join_the_app_ecos",
    );
    LISTEN_PORT = Setting::text(
        Category::AiIntegration,
        "settings.listen_port",
        "settings.after_changing_the_port_click_restart_server_to_apply_it_1024",
    ).child_of(ENABLE_MCP_SERVER, SettingVisibility::Always).when(mcp_enabled);
    MCP_CONFIGURATION = Setting::text(
        Category::AiIntegration,
        "settings.mcp_configuration",
        "settings.view_and_copy_the_mcp_configuration_required_to_connect_an_ai",
    ).child_of(ENABLE_MCP_SERVER, SettingVisibility::Always).when(mcp_enabled);
}

fn mcp_failed(view: &SettingsView, cx: &App) -> bool {
    view.ai.read(cx).status.error.is_some()
}
fn mcp_enabled(view: &SettingsView, cx: &App) -> bool {
    view.ai.read(cx).status.enabled
}

use super::*;
use crate::{
    controls::ActionButton,
    text_input::{FieldSurface, TextInput, localized_state},
};
use sumi_application::application::network::{NetworkSettings, ProxyProtocol};

pub(super) struct Network {
    services: sumi_application::application::AppServices,
    saved: Option<NetworkSettings>,
    protocol: ProxyProtocol,
    host: Entity<InputState>,
    port: Entity<InputState>,
    real_ip: bool,
    request: Option<Task<()>>,
}

impl Network {
    pub(super) fn new(
        services: sumi_application::application::AppServices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            services,
            saved: None,
            protocol: ProxyProtocol::Off,
            host: cx.new(|cx| {
                localized_state("settings.proxy_host_placeholder", window, cx)
                    .default_value("127.0.0.1")
            }),
            port: cx.new(|cx| {
                localized_state("settings.proxy_port_placeholder", window, cx).default_value("7890")
            }),
            real_ip: false,
            request: None,
        }
    }

    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let ticket = match self.services.network().settings() {
            Ok(ticket) => ticket,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                return;
            }
        };
        let work = cx
            .background_executor()
            .spawn(async move { ticket.result().await });
        let handle = window.window_handle();
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.request = None;
                    match result {
                        Ok(settings) => this.set_saved(settings, window, cx),
                        Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn set_saved(
        &mut self,
        settings: NetworkSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.protocol = settings.proxy_protocol;
        self.real_ip = settings.netease_real_ip;
        self.host.update(cx, |input, cx| {
            input.set_value(settings.proxy_host.clone(), window, cx)
        });
        self.port.update(cx, |input, cx| {
            input.set_value(settings.proxy_port.to_string(), window, cx)
        });
        self.saved = Some(settings);
    }

    fn draft(&self, cx: &App) -> Result<NetworkSettings, sumi_application::application::AppError> {
        let port_text = self.port.read(cx).value().to_string();
        let proxy_port = match port_text.trim().parse::<u16>() {
            Ok(port) => port,
            Err(_) if self.protocol == ProxyProtocol::Off => self
                .saved
                .as_ref()
                .map_or(7890, |settings| settings.proxy_port),
            Err(_) => {
                return Err(sumi_application::application::AppError::InvalidInput(
                    "Proxy port must be an integer from 1 to 65535".into(),
                ));
            }
        };
        let settings = NetworkSettings {
            proxy_protocol: self.protocol,
            proxy_host: self.host.read(cx).value().to_string(),
            proxy_port,
            netease_real_ip: self.real_ip,
        };
        settings.validate()?;
        Ok(settings)
    }

    fn start_apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let settings = match self.draft(cx) {
            Ok(settings) => settings,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                return;
            }
        };
        let ticket = match self.services.network().save_settings(settings) {
            Ok(ticket) => ticket,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                return;
            }
        };
        let work = cx
            .background_executor()
            .spawn(async move { ticket.result().await });
        let handle = window.window_handle();
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.request = None;
                    match result {
                        Ok(settings) => {
                            this.set_saved(settings, window, cx);
                            crate::feedback::show(
                                crate::tm!("settings.network_proxy_saved"),
                                false,
                                cx,
                            );
                        }
                        Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn start_test(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let settings = match self.draft(cx) {
            Ok(settings) => settings,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                return;
            }
        };
        let ticket = match self.services.network().test_proxy(settings) {
            Ok(ticket) => ticket,
            Err(error) => {
                crate::feedback::show(crate::i18n::error(&error), true, cx);
                return;
            }
        };
        let work = cx
            .background_executor()
            .spawn(async move { ticket.result().await });
        let handle = window.window_handle();
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = handle.update(cx, |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.request = None;
                    match result {
                        Ok(()) => crate::feedback::show(
                            crate::tm!("settings.network_proxy_test_succeeded"),
                            false,
                            cx,
                        ),
                        Err(error) => crate::feedback::show(
                            crate::i18n::error(&error)
                                .context("settings.network_proxy_test_failed", "error"),
                            true,
                            cx,
                        ),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    pub(super) fn section(
        &self,
        entity: &Entity<Network>,
        view: &SettingsView,
        window: &mut Window,
        cx: &mut App,
    ) -> Section {
        let busy = self.request.is_some() || self.saved.is_none();
        let scale = view.scale;
        let protocol = self.protocol;
        let protocol_view = entity.downgrade();
        let protocol_apply_view = entity.downgrade();
        let protocol_row = view
            .row(
                settings::PROXY_PROTOCOL,
                |_window, _cx| {
                    let protocol_field = crate::select_field::SelectField::new(
                        settings::PROXY_PROTOCOL.key,
                        crate::i18n::text(settings::PROXY_PROTOCOL.key),
                        &[
                            crate::tr!("settings.proxy_protocol_off"),
                            crate::tr!("settings.proxy_protocol_http"),
                            crate::tr!("settings.proxy_protocol_https"),
                            crate::tr!("settings.proxy_protocol_socks5"),
                        ],
                        protocol_index(protocol),
                    )
                    .scaled(scale)
                    .width(144.)
                    .disabled(busy)
                    .on_change(move |index, _, cx| {
                        if let Some(protocol) = protocol_from_index(index) {
                            let _ = protocol_view.update(cx, |this, cx| {
                                this.protocol = protocol;
                                cx.notify();
                            });
                        }
                    });
                    let apply = ActionButton::labeled(
                        "network-proxy-apply",
                        crate::tr!("settings.network_proxy_apply"),
                        32.,
                    )
                    .scaled(scale)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let _ =
                            protocol_apply_view.update(cx, |this, cx| this.start_apply(window, cx));
                    });
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8. * scale))
                        .child(protocol_field)
                        .child(apply)
                },
                cx,
                window,
            )
            .control_width(280.);

        let host = self.host.clone();
        let host_row = view.row(
            settings::PROXY_HOST,
            |window, cx| {
                crate::text_input::field(
                    "network-proxy-host",
                    TextInput::new(&host).clearable(true),
                    busy || protocol == ProxyProtocol::Off,
                    FieldSurface {
                        scale,
                        background: crate::theme::colors(cx).panel,
                    },
                    window,
                    cx,
                )
                .w(view.unit(200.))
            },
            cx,
            window,
        );

        let port = self.port.clone();
        let port_row = view.row(
            settings::PROXY_PORT,
            |window, cx| {
                crate::text_input::field(
                    "network-proxy-port",
                    TextInput::new(&port).clearable(true),
                    busy || protocol == ProxyProtocol::Off,
                    FieldSurface {
                        scale,
                        background: crate::theme::colors(cx).panel,
                    },
                    window,
                    cx,
                )
                .w(view.unit(200.))
            },
            cx,
            window,
        );

        let test_view = entity.downgrade();
        let test_disabled = busy || protocol == ProxyProtocol::Off;
        let test_row = view.row(
            settings::PROXY_TEST,
            |_window, _cx| {
                ActionButton::labeled(
                    "network-proxy-test",
                    crate::i18n::text(settings::PROXY_TEST.key),
                    32.,
                )
                .scaled(scale)
                .disabled(test_disabled)
                .on_click(move |_, window, cx| {
                    let _ = test_view.update(cx, |this, cx| this.start_test(window, cx));
                })
            },
            cx,
            window,
        );

        let current_real_ip = self.real_ip;
        let real_ip_view = entity.downgrade();
        let real_ip_row = view.row(
            settings::NETEASE_REAL_IP,
            |window, cx| {
                crate::controls::toggle_scaled(
                    "netease-real-ip",
                    crate::i18n::text(settings::NETEASE_REAL_IP.key),
                    current_real_ip,
                    scale,
                    window,
                    cx,
                )
                .disabled(busy)
                .on_change(move |value, _, _, cx| {
                    let _ = real_ip_view.update(cx, |this, cx| {
                        this.real_ip = value;
                        cx.notify();
                    });
                })
            },
            cx,
            window,
        );

        view.section(
            "settings.group_proxy",
            [protocol_row, host_row, port_row, test_row, real_ip_row],
            cx,
        )
    }
}

fn protocol_index(protocol: ProxyProtocol) -> usize {
    match protocol {
        ProxyProtocol::Off => 0,
        ProxyProtocol::Http => 1,
        ProxyProtocol::Https => 2,
        ProxyProtocol::Socks5 => 3,
    }
}

fn protocol_from_index(index: usize) -> Option<ProxyProtocol> {
    match index {
        0 => Some(ProxyProtocol::Off),
        1 => Some(ProxyProtocol::Http),
        2 => Some(ProxyProtocol::Https),
        3 => Some(ProxyProtocol::Socks5),
        _ => None,
    }
}

describe_settings! {
    PROXY_PROTOCOL = Setting::text(
        Category::Services,
        "settings.option_network_proxy_protocol",
        "settings.network_proxy_description",
    ).in_group("settings.group_proxy");
    PROXY_HOST = Setting::text(
        Category::Services,
        "settings.option_network_proxy_host",
        "settings.network_proxy_host_help",
    ).in_group("settings.group_proxy");
    PROXY_PORT = Setting::text(
        Category::Services,
        "settings.option_network_proxy_port",
        "settings.network_proxy_port_help",
    ).in_group("settings.group_proxy");
    PROXY_TEST = Setting::text(
        Category::Services,
        "settings.option_network_proxy_test",
        "settings.network_proxy_test_help",
    ).in_group("settings.group_proxy");
    NETEASE_REAL_IP = Setting::text(
        Category::Services,
        "settings.option_netease_real_ip",
        "settings.netease_real_ip_help",
    ).in_group("settings.group_proxy");
}

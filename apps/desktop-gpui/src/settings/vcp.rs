use super::*;
use crate::{
    controls::ActionButton,
    text_input::{FieldSurface, TextInput, field},
    vcp::{Config, Vcp},
};
use std::sync::Arc;
use sumi_vcp::Phase;

pub(super) struct VcpSettings {
    service: Arc<Vcp>,
    draft: Config,
    phase: Phase,
    tool_name: String,
    key_configured: bool,
    read_failed: bool,
    fields: [Entity<InputState>; 4],
    request: Option<Task<()>>,
    _phases: Task<()>,
}

impl VcpSettings {
    pub(super) fn new(service: Arc<Vcp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let status = service.status();
        let mut phases = service.phases();
        let phase = *phases.borrow_and_update();
        let phase_task = cx.spawn(async move |this, cx| {
            while phases.changed().await.is_ok() {
                let phase = *phases.borrow_and_update();
                if this
                    .update(cx, |this, cx| {
                        this.phase = phase;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let config = status.config;
        let fields = std::array::from_fn(|index| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(
                        [
                            config.endpoint.as_str(),
                            config.node_name.as_str(),
                            config.tool_name.as_str(),
                            "",
                        ][index]
                            .to_owned(),
                    )
                    .masked(index == 3)
            })
        });
        Self {
            service,
            tool_name: config.tool_name.clone(),
            draft: config,
            phase,
            key_configured: status.key_configured,
            read_failed: status.read_failed,
            fields,
            request: None,
            _phases: phase_task,
        }
    }

    pub(super) fn clear_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fields[3].update(cx, |state, cx| state.set_value("", window, cx));
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let [endpoint, node_name, tool_name, key] = self
            .fields
            .each_ref()
            .map(|field| field.read(cx).value().to_string());
        let config = Config {
            endpoint,
            node_name,
            tool_name,
            ..self.draft.clone()
        };
        let service = self.service.clone();
        self.clear_key(window, cx);
        let work = cx.background_executor().spawn(async move {
            let result = service.save(config, (!key.is_empty()).then_some(key));
            (result, service.status())
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let (result, status) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                this.key_configured = status.key_configured;
                this.read_failed = status.read_failed;
                this.tool_name = status.config.tool_name;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl SettingsView {
    pub(super) fn vcp_section(
        &self,
        entity: Entity<VcpSettings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Section {
        let model = entity.read(cx);
        let busy = model.request.is_some();
        let fields = model.fields.clone();
        let flags = [
            model.draft.enabled,
            model.draft.grants.control,
            model.draft.grants.replace,
        ];
        let phase = if model.read_failed {
            "settings.vcp_read_failed"
        } else {
            match model.phase {
                Phase::Disabled => "settings.vcp_disabled",
                Phase::Starting | Phase::Connecting => "settings.vcp_connecting",
                Phase::Registered => "settings.vcp_registered",
                Phase::Retrying => "settings.vcp_retrying",
                Phase::Rejected => "settings.vcp_rejected",
                Phase::Failed => "settings.vcp_failed",
            }
        };
        let key_configured = model.key_configured;
        let name = model.tool_name.clone();
        let panel = crate::theme::colors(cx).panel;
        let scale = self.scale;
        let mut rows = vec![self.block(settings::STATUS, || {
            div()
                .flex()
                .items_center()
                .gap(self.unit(12.))
                .child(crate::i18n::text(phase))
                .child(
                    ActionButton::labeled(
                        "vcp-copy-placeholder",
                        crate::tr!("settings.vcp_copy_placeholder"),
                        32.,
                    )
                    .scaled(scale)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(format!(
                            "{{{{VCP{name}}}}}"
                        )));
                    }),
                )
        })];
        for (index, setting) in [settings::ENABLED, settings::CONTROL, settings::REPLACE]
            .into_iter()
            .enumerate()
        {
            let view = entity.clone();
            rows.push(self.row(
                setting,
                |window, cx| {
                    crate::controls::toggle_scaled(
                        setting.key,
                        crate::i18n::text(setting.key),
                        flags[index],
                        scale,
                        window,
                        cx,
                    )
                    .disabled(busy)
                    .on_change(move |value, _, _, cx| {
                        view.update(cx, |this, cx| {
                            match index {
                                0 => this.draft.enabled = value,
                                1 => this.draft.grants.control = value,
                                _ => this.draft.grants.replace = value,
                            }
                            cx.notify();
                        });
                    })
                },
                cx,
                window,
            ));
        }
        let key_setting = if key_configured {
            Setting::text(
                Category::AiIntegration,
                "settings.vcp_key",
                "settings.vcp_key_saved",
            )
        } else {
            settings::KEY
        };
        for (input, setting) in fields.iter().zip([
            settings::ENDPOINT,
            settings::NODE,
            settings::TOOL,
            key_setting,
        ]) {
            rows.push(self.row(
                setting,
                |window, cx| {
                    field(
                        setting.key,
                        TextInput::new(input),
                        busy,
                        FieldSurface {
                            scale,
                            background: panel,
                        },
                        window,
                        cx,
                    )
                    .w(self.unit(240.))
                },
                cx,
                window,
            ));
        }
        rows.push(self.row(
            settings::APPLY,
            |_, _| {
                ActionButton::labeled("vcp-apply", crate::tr!("settings.vcp_apply"), 32.)
                    .scaled(scale)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.save(window, cx));
                    })
            },
            cx,
            window,
        ));
        self.section("settings.vcp_group", rows, cx)
            .with_status(Status::Beta)
    }
}

describe_settings! {
    STATUS = Setting::text(Category::AiIntegration, "settings.vcp_status", "settings.vcp_status_detail");
    ENABLED = Setting::text(Category::AiIntegration, "settings.vcp_enabled", "settings.vcp_enabled_detail");
    CONTROL = Setting::text(Category::AiIntegration, "settings.vcp_control", "settings.vcp_control_detail");
    REPLACE = Setting::text(Category::AiIntegration, "settings.vcp_replace", "settings.vcp_replace_detail");
    ENDPOINT = Setting::text(Category::AiIntegration, "settings.vcp_endpoint", "settings.vcp_endpoint_detail");
    NODE = Setting::text(Category::AiIntegration, "settings.vcp_node", "settings.vcp_node_detail");
    TOOL = Setting::text(Category::AiIntegration, "settings.vcp_tool", "settings.vcp_tool_detail");
    KEY = Setting::text(Category::AiIntegration, "settings.vcp_key", "settings.vcp_key_detail");
    APPLY = Setting::text(Category::AiIntegration, "settings.vcp_apply", "settings.vcp_apply_detail");
}

use super::*;
use crate::{
    controls::ActionButton,
    text_input::{FieldSurface, TextInput, localized_state},
    typography::label,
};
use sumi_application::{
    app_database::{MediaServerProtocol, MediaServerRecord, MediaServerUpsert},
    application::{AppError, AppServices},
};

const FIELD_COUNT: usize = 5;

pub struct MediaServers {
    app: AppServices,
    items: Vec<MediaServerRecord>,
    protocol: MediaServerProtocol,
    open: bool,
    busy: bool,
    error: Option<String>,
    task: Option<Task<()>>,
    fields: [Entity<InputState>; FIELD_COUNT],
}

impl MediaServers {
    pub fn new(app: AppServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholders = [
            "settings.media_server_name",
            "https://music.example.com",
            "/",
            "",
            "",
        ];
        let fields = std::array::from_fn(|index| {
            cx.new(|cx| localized_state(placeholders[index], window, cx).masked(index == 4))
        });
        Self {
            app,
            items: Vec::new(),
            protocol: MediaServerProtocol::Subsonic,
            open: false,
            busy: false,
            error: None,
            task: None,
            fields,
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let app = self.app.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let ticket = app.media_servers().list()?;
                ticket.result().await
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.task = None;
                match result {
                    Ok(items) => this.items = items,
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn protocol_label(protocol: MediaServerProtocol) -> &'static str {
        match protocol {
            MediaServerProtocol::Subsonic => "Subsonic",
            MediaServerProtocol::Navidrome => "Navidrome",
            MediaServerProtocol::Jellyfin => "Jellyfin",
            MediaServerProtocol::Emby => "Emby",
        }
    }

    fn next_protocol(protocol: MediaServerProtocol) -> MediaServerProtocol {
        match protocol {
            MediaServerProtocol::Subsonic => MediaServerProtocol::Navidrome,
            MediaServerProtocol::Navidrome => MediaServerProtocol::Jellyfin,
            MediaServerProtocol::Jellyfin => MediaServerProtocol::Emby,
            MediaServerProtocol::Emby => MediaServerProtocol::Subsonic,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let values = self
            .fields
            .each_ref()
            .map(|field| field.read(cx).value().trim().to_owned());
        if values[0].is_empty() || values[1].is_empty() {
            self.error =
                Some(crate::i18n::text("settings.media_server_required_fields").to_string());
            cx.notify();
            return;
        }
        let [display_name, origin, base_path, username, secret] = values;
        let input = MediaServerUpsert {
            server_id: format!("native-{:016x}", rand::random::<u64>()),
            protocol: self.protocol,
            origin,
            base_path: if base_path.is_empty() {
                "/".into()
            } else {
                base_path
            },
            display_name,
            username: (!username.is_empty()).then_some(username),
            secret: (!secret.is_empty()).then_some(secret),
            is_default: self.items.is_empty(),
        };
        self.busy = true;
        self.error = None;
        let app = self.app.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let ticket = app.media_servers().save(input)?;
                ticket.result().await.map(|_| ())
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.task = None;
                match result {
                    Ok(()) => {
                        this.open = false;
                        this.refresh(cx);
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        for field in &self.fields {
            field.update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    fn delete(&mut self, server_id: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let app = self.app.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let ticket = app.media_servers().delete(server_id)?;
                ticket.result().await
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.task = None;
                if let Err(error) = result {
                    this.error = Some(error.to_string());
                } else {
                    this.refresh(cx);
                }
                cx.notify();
            });
        }));
    }

    fn test(&mut self, record: MediaServerRecord, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let app = self.app.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result: Result<(), AppError> = async {
                let ticket = match record.protocol {
                    MediaServerProtocol::Jellyfin => {
                        app.media_servers().test_jellyfin(record.server_id)?
                    }
                    MediaServerProtocol::Emby => app.media_servers().test_emby(record.server_id)?,
                    MediaServerProtocol::Subsonic | MediaServerProtocol::Navidrome => {
                        app.media_servers().ping(record.server_id)?
                    }
                };
                ticket.result().await
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.task = None;
                if let Err(error) = result {
                    this.error = Some(error.to_string());
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn section(
        &mut self,
        view: &SettingsView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Section {
        let entity = cx.entity().clone();
        let colors = crate::theme::colors(cx);
        let busy = self.busy;
        let mut body = div().flex().flex_col().gap(view.unit(10.));
        if self.items.is_empty() && !busy {
            body = body.child(
                div()
                    .text_color(rgb(colors.muted))
                    .child(label(crate::tr!("settings.media_servers_empty"))),
            );
        }
        for record in self.items.clone() {
            let test_entity = entity.clone();
            let delete_entity = entity.clone();
            let protocol = Self::protocol_label(record.protocol);
            let server_id = record.server_id.clone();
            let test_record = record.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(view.unit(10.))
                    .p(view.unit(12.))
                    .rounded(view.unit(10.))
                    .bg(rgb(colors.panel))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label(record.display_name))
                            .child(
                                div()
                                    .mt(view.unit(3.))
                                    .text_size(view.unit(12.))
                                    .text_color(rgb(colors.muted))
                                    .child(label(format!("{protocol} · {}", record.origin))),
                            )
                            .child(
                                div()
                                    .mt(view.unit(2.))
                                    .text_size(view.unit(12.))
                                    .text_color(rgb(colors.muted))
                                    .child(label(if record.is_default {
                                        crate::tr!("settings.media_server_default")
                                    } else {
                                        crate::tr!("settings.media_server_playback_ready")
                                    })),
                            ),
                    )
                    .child(
                        ActionButton::labeled(
                            SharedString::from(format!("media-server-test-{server_id}")),
                            crate::tr!("settings.media_server_test"),
                            30.,
                        )
                        .scaled(view.scale)
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            test_entity.update(cx, |this, cx| this.test(test_record.clone(), cx));
                        }),
                    )
                    .child(
                        ActionButton::labeled(
                            SharedString::from(format!("media-server-delete-{server_id}")),
                            crate::tr!("settings.media_server_delete"),
                            30.,
                        )
                        .scaled(view.scale)
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            delete_entity.update(cx, |this, cx| this.delete(server_id.clone(), cx));
                        }),
                    ),
            );
        }
        if self.open {
            let fields = self.fields.clone();
            let protocol_entity = entity.clone();
            let save_entity = entity.clone();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(view.unit(8.))
                    .p(view.unit(12.))
                    .rounded(view.unit(10.))
                    .bg(rgb(colors.surface))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(view.unit(8.))
                            .child(label(format!(
                                "{} · {}",
                                crate::tr!("settings.media_server_protocol"),
                                Self::protocol_label(self.protocol)
                            )))
                            .child(
                                ActionButton::labeled(
                                    "media-server-protocol",
                                    crate::tr!("settings.media_server_protocol_next"),
                                    30.,
                                )
                                .scaled(view.scale)
                                .disabled(busy)
                                .on_click(move |_, _, cx| {
                                    protocol_entity.update(cx, |this, cx| {
                                        this.protocol = Self::next_protocol(this.protocol);
                                        cx.notify();
                                    });
                                }),
                            ),
                    )
                    .children(fields.iter().enumerate().map(|(index, field_state)| {
                        crate::text_input::field(
                            [
                                "media-server-name",
                                "media-server-origin",
                                "media-server-base-path",
                                "media-server-username",
                                "media-server-secret",
                            ][index],
                            TextInput::new(field_state).disabled(busy),
                            busy,
                            FieldSurface {
                                scale: view.scale,
                                background: colors.surface,
                            },
                            window,
                            cx,
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .gap(view.unit(8.))
                            .child(
                                ActionButton::labeled(
                                    "media-server-cancel",
                                    crate::tr!("account.cancel"),
                                    30.,
                                )
                                .scaled(view.scale)
                                .disabled(busy)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.open = false;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                ActionButton::labeled(
                                    "media-server-save",
                                    crate::tr!("media_sources.save"),
                                    30.,
                                )
                                .solid(colors.accent, colors.on_accent)
                                .scaled(view.scale)
                                .disabled(busy)
                                .on_click(move |_, window, cx| {
                                    save_entity.update(cx, |this, cx| this.save(window, cx));
                                }),
                            ),
                    ),
            );
        } else {
            let open_entity = entity.clone();
            body = body.child(
                ActionButton::labeled(
                    "media-server-add",
                    crate::tr!("settings.media_server_add"),
                    32.,
                )
                .scaled(view.scale)
                .disabled(busy)
                .on_click(move |_, _, cx| {
                    open_entity.update(cx, |this, cx| {
                        this.open = true;
                        this.error = None;
                        cx.notify();
                    });
                }),
            );
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(crate::theme::tokens::ERROR))
                    .child(label(error.clone())),
            );
        }
        view.section(
            "settings.group_servers",
            [SettingRow::block(
                crate::settings::media_sources::settings::MEDIA_SERVERS,
                body,
            )],
            cx,
        )
    }
}

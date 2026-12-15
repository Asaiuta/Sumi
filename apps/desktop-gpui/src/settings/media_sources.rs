use super::*;
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{controls::ActionButton, media_sources::Change, typography::label};

impl SettingsView {
    pub(super) fn media_source_settings(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let colors = crate::theme::colors(cx);
        let model = self.sources.read(cx);
        let busy = model.busy();
        let items = model.items.clone();
        let error = model.error.clone();
        let editor = self.source_editor.clone();
        let mut rows = vec![self.row(
            settings::CONNECT_TO_MEDIA_SOURCE,
            |_window, _cx| {
                ActionButton::labeled("source-add", crate::tr!("assets.add_media_source"), 32.)
                    .icon(Icon::Plus)
                    .scaled(self.scale)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        editor.update(cx, |editor, cx| editor.open(window, cx))
                    })
            },
            cx,
            window,
        )];
        let editor = self.source_editor.clone();
        rows.push(self.row(
            settings::TEST_CONNECTION,
            |_, _| {
                ActionButton::labeled(
                    "source-test-draft",
                    crate::tr!("settings.option_test_server"),
                    32.,
                )
                .scaled(self.scale)
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    editor.update(cx, |editor, cx| editor.open(window, cx))
                })
            },
            cx,
            window,
        ));
        let mut body = div().flex().flex_col().gap(self.unit(12.));
        if items.is_empty() && error.is_none() {
            body = body.child(
                div()
                    .h(self.unit(180.))
                    .rounded(self.unit(12.))
                    .bg(rgb(colors.panel))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .text_color(tint(colors.muted, 0.5))
                    .child(
                        svg()
                            .path(Icon::Server.path())
                            .size(self.unit(48.))
                            .text_color(tint(colors.muted, 0.2)),
                    )
                    .child(div().mt(self.unit(16.)).child(label(if busy {
                        crate::tr!("cloud.loading")
                    } else {
                        crate::tr!("media_sources.no_streaming_server_configured")
                    })))
                    .child(
                        div()
                            .mt(self.unit(4.))
                            .text_size(self.unit(12.))
                            .child(label(crate::tr!(
                                "media_sources.click_the_button_at_the_top_right_to_add_one"
                            ))),
                    ),
            );
        }
        for source in items {
            let model = self.sources.clone();
            let key = source.source_key.clone();
            let editor = self.source_editor.clone();
            let copy = source.clone();
            body = body.child(
                div()
                    .rounded(self.unit(12.))
                    .p(self.unit(16.))
                    .bg(rgb(colors.panel))
                    .flex()
                    .items_center()
                    .gap(self.unit(12.))
                    .child(
                        svg()
                            .path(Icon::Server.path())
                            .size(self.unit(28.))
                            .text_color(rgb(colors.muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label(source.display_name.clone()))
                            .child(
                                div()
                                    .mt(self.unit(4.))
                                    .text_size(self.unit(12.))
                                    .text_color(rgb(colors.muted))
                                    .child(label(format!("WebDAV · {}", source.base_url))),
                            ),
                    )
                    .child(
                        ActionButton::labeled(
                            SharedString::from(format!("source-select-{key}")),
                            if source.is_default {
                                crate::tr!("settings.connected")
                            } else {
                                crate::tr!("settings.connect")
                            },
                            32.,
                        )
                        .scaled(self.scale)
                        .disabled(busy || source.is_default)
                        .on_click(move |_, _, cx| {
                            model.update(cx, |model, cx| {
                                model.change(Change::Select(key.clone()), cx)
                            })
                        }),
                    )
                    .child(
                        crate::theme::circle(
                            SharedString::from(format!("source-delete-{}", source.source_key)),
                            "assets.delete_media_source",
                            Icon::Trash,
                            32.,
                            colors.ink,
                        )
                        .scaled(self.scale)
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            editor.update(cx, |editor, cx| editor.delete(copy.clone(), window, cx))
                        }),
                    ),
            );
        }
        if let Some(error) = error {
            let sources = self.sources.clone();
            body = body
                .child(div().text_color(rgb(tokens::ERROR)).child(label(error)))
                .child(
                    ActionButton::labeled("source-settings-retry", crate::tr!("cloud.retry"), 32.)
                        .scaled(self.scale)
                        .disabled(busy)
                        .on_click(move |_, _, cx| sources.update(cx, |s, cx| s.refresh(cx))),
                );
        }
        rows.push(SettingRow::block(settings::CONFIGURED_MEDIA_SOURCES, body));
        let servers = self
            .media_servers
            .update(cx, |model, cx| model.section(self, window, cx));
        vec![
            self.section(
                "settings.media_sources",
                [self.toggle(
                    "enable-media-sources",
                    settings::ENABLE_STREAMING,
                    |p| p.media_sources_enabled,
                    |p, v| p.media_sources_enabled = v,
                    window,
                    cx,
                )],
                cx,
            ),
            self.section("settings.media_source_management", rows, cx),
            servers,
        ]
    }
}

describe_settings! {
    MEDIA_SERVERS = Setting::text(
        Category::MediaSources,
        "settings.option_media_servers",
        "settings.media_servers_help",
    ).in_group("settings.group_servers");
    TEST_CONNECTION = Setting::text(Category::MediaSources, "settings.option_test_server", "media_sources.test_before_save").with_status(Status::Beta);
    ENABLE_STREAMING = Setting::text(
        Category::MediaSources,
        "settings.enable_streaming",
        "settings.when_disabled_the_media_sources_entry_is_hidden_from_the_sideb",
    );
    CONNECT_TO_MEDIA_SOURCE = Setting::text(
        Category::MediaSources,
        "settings.connect_to_media_source",
        "settings.add_a_personal_webdav_server_credentials_are_stored_only_on_th",
    );
    CONFIGURED_MEDIA_SOURCES = Setting::text(
        Category::MediaSources,
        "settings.configured_media_sources",
        "settings.manage_webdav_connections",
    );
}

#[cfg(test)]
mod tests {
    use super::{Category, Status, settings};

    #[test]
    fn media_servers_have_one_active_settings_group_in_media_sources() {
        let mut servers = crate::settings::descriptors::all()
            .filter(|setting| setting.group == Some("settings.group_servers"));
        let entry = servers.next().expect("missing media server settings");
        assert_eq!(entry.key, settings::MEDIA_SERVERS.key);
        assert!(matches!(entry.category, Category::MediaSources));
        assert!(matches!(entry.status, Status::Available));
        assert!(servers.next().is_none());
    }
}

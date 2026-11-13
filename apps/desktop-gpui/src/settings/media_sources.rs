use super::*;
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
        let mut rows = vec![
            self.row(
                "连接到媒体源",
                "添加个人 WebDAV 服务器，凭据仅保存在本机",
                ActionButton::labeled("source-add", "添加媒体源", "添加媒体源", 32.)
                    .scaled(self.scale)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        editor.update(cx, |editor, cx| editor.open(window, cx))
                    }),
                cx,
            ),
        ];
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
                            .path("icons/next/server.svg")
                            .size(self.unit(48.))
                            .text_color(tint(colors.muted, 0.2)),
                    )
                    .child(div().mt(self.unit(16.)).child(label(if busy {
                        "正在加载"
                    } else {
                        "尚未配置流媒体服务器"
                    })))
                    .child(
                        div()
                            .mt(self.unit(4.))
                            .text_size(self.unit(12.))
                            .child(label("点击右上角添加一个开始使用")),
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
                            .path("icons/next/server.svg")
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
                                "已连接"
                            } else {
                                "连接"
                            },
                            "",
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
                            "删除媒体源",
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
                .child(div().text_color(rgb(0xef4444)).child(label(error)))
                .child(
                    ActionButton::labeled("source-settings-retry", "重试", "", 32.)
                        .disabled(busy)
                        .on_click(move |_, _, cx| sources.update(cx, |s, cx| s.refresh(cx))),
                );
        }
        rows.push(SettingRow {
            label: "已配置的媒体源",
            description: "管理 WebDAV 连接".into(),
            content: body,
            parent: None,
            visible: true,
        });
        vec![
            self.section(
                "媒体源配置",
                [self.toggle(
                    "enable-media-sources",
                    ("启用流媒体", "关闭后将隐藏侧边栏的媒体源入口"),
                    |p| p.media_sources_enabled,
                    |p, v| p.media_sources_enabled = v,
                    window,
                    cx,
                )],
                cx,
            ),
            self.section("媒体源管理", rows, cx),
        ]
    }
}

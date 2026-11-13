use super::*;
use crate::{controls::ActionButton, typography::label};

impl SettingsView {
    pub(super) fn about(&self, cx: &mut Context<Self>) -> Vec<Section> {
        let colors = crate::theme::colors(cx);
        let brand = div()
            .p(self.unit(16.))
            .rounded(self.unit(12.))
            .bg(tint(colors.ink, 0.05))
            .flex()
            .items_center()
            .gap(self.unit(16.))
            .child(
                svg()
                    .path("icons/next/brand.svg")
                    .size(self.unit(32.))
                    .text_color(rgb(colors.accent)),
            )
            .child(
                div()
                    .text_size(self.unit(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("SPlayer · GPUI"),
            )
            .child(
                div()
                    .rounded(self.unit(4.))
                    .px(self.unit(6.))
                    .text_size(self.unit(12.))
                    .bg(tint(colors.ink, 0.1))
                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
            )
            .child(div().flex_1())
            .child(
                ActionButton::labeled("about-logs", "打开日志", "", 36.)
                    .scaled(self.scale)
                    .on_click(|_, _, cx| match crate::runtime::data_directory() {
                        Ok(directory) => cx.reveal_path(&directory.join("logs")),
                        Err(error) => {
                            crate::feedback::show(format!("无法打开日志：{error:#}"), true, cx)
                        }
                    }),
            );
        let cards = div()
            .flex()
            .flex_wrap()
            .gap(self.unit(10.))
            .child(self.about_link(
                "about-gpui",
                "GPUI",
                "原生 GPU 界面框架",
                "https://www.gpui.rs/",
                cx,
            ))
            .child(self.about_link(
                "about-amll",
                "applemusic-like-lyrics",
                "歌词显示效果的参考实现",
                "https://github.com/Steve-xmh/applemusic-like-lyrics",
                cx,
            ));
        let community = div()
            .flex()
            .flex_wrap()
            .gap(self.unit(10.))
            .child(self.about_link(
                "about-project",
                "AudioPlayer",
                "项目源代码与问题反馈",
                "https://github.com/Asaiuta/AudioPlayer",
                cx,
            ));
        let environment = div()
            .rounded(self.unit(12.))
            .bg(rgb(colors.panel))
            .p(self.unit(16.))
            .flex()
            .flex_col()
            .gap(self.unit(10.))
            .children(
                [
                    ("版本", env!("CARGO_PKG_VERSION")),
                    ("界面", "GPUI / Rust"),
                    ("操作系统", std::env::consts::OS),
                    ("架构", std::env::consts::ARCH),
                ]
                .into_iter()
                .map(|(name, value)| {
                    div()
                        .flex()
                        .gap(self.unit(16.))
                        .child(
                            div()
                                .w(self.unit(100.))
                                .text_color(rgb(colors.muted))
                                .child(label(name)),
                        )
                        .child(label(value))
                }),
            );
        vec![
            self.section("关于软件", [Self::about_block("应用版本", brand)], cx),
            self.section(
                "更新",
                [self.row(
                    "原生预览版",
                    "当前版本由本地构建更新，尚未接入自动更新服务",
                    ActionButton::labeled("about-update", "检查更新", "刷新", 36.)
                        .scaled(self.scale)
                        .disabled(true),
                    cx,
                )],
                cx,
            ),
            self.section("特别致谢", [Self::about_block("开源项目", cards)], cx),
            self.section("社区与资讯", [Self::about_block("项目主页", community)], cx),
            self.section("环境信息", [Self::about_block("运行环境", environment)], cx),
        ]
    }
    fn about_block(label: &'static str, content: Div) -> SettingRow {
        SettingRow {
            label,
            description: label.into(),
            content,
            parent: None,
            visible: true,
        }
    }
    fn about_link(
        &self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        url: &'static str,
        cx: &App,
    ) -> Stateful<Div> {
        let colors = crate::theme::colors(cx);
        div()
            .id(id)
            .w(self.unit(218.))
            .p(self.unit(16.))
            .rounded(self.unit(8.))
            .bg(tint(colors.ink, 0.05))
            .cursor_pointer()
            .hover(|el| el.bg(tint(colors.ink, 0.1)))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .mt(self.unit(4.))
                    .text_size(self.unit(12.))
                    .text_color(tint(colors.muted, 0.7))
                    .child(label(description)),
            )
            .on_click(move |_, _, cx| cx.open_url(url))
    }
}

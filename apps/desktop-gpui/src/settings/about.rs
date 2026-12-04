use super::*;
use crate::assets::Icon;
use crate::{controls::ActionButton, typography::label};

impl SettingsView {
    pub(super) fn about(&self, cx: &mut Context<Self>) -> Vec<Section> {
        let colors = crate::theme::colors(cx);
        let brand = || {
            div()
                .p(self.unit(16.))
                .rounded(self.unit(12.))
                .bg(tint(colors.ink, 0.05))
                .flex()
                .items_center()
                .gap(self.unit(16.))
                .child(
                    svg()
                        .path(Icon::Sumi.path())
                        .size(self.unit(32.))
                        .text_color(rgb(colors.accent)),
                )
                .child(
                    div()
                        .text_size(self.unit(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Sumi · GPUI"),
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
                    ActionButton::labeled("about-logs", crate::tr!("settings.open_logs"), 36.)
                        .scaled(self.scale)
                        .on_click(|_, _, cx| match crate::runtime::data_directory() {
                            Ok(directory) => cx.reveal_path(&directory.join("logs")),
                            Err(error) => crate::feedback::show(
                                crate::i18n::error(&error)
                                    .context("settings.could_not_open_logs", "error"),
                                true,
                                cx,
                            ),
                        }),
                )
        };
        let cards = || {
            div()
                .flex()
                .flex_wrap()
                .gap(self.unit(10.))
                .child(self.about_link(
                    "about-gpui",
                    "GPUI",
                    crate::tr!("settings.native_gpu_interface_framework"),
                    "https://www.gpui.rs/",
                    cx,
                ))
                .child(self.about_link(
                    "about-amll",
                    "applemusic-like-lyrics",
                    crate::tr!("settings.reference_implementation_for_lyric_effects"),
                    "https://github.com/Steve-xmh/applemusic-like-lyrics",
                    cx,
                ))
        };
        let community = || {
            div()
                .flex()
                .flex_wrap()
                .gap(self.unit(10.))
                .child(self.about_link(
                    "about-project",
                    "AudioPlayer",
                    crate::tr!("settings.source_code_and_issue_tracker"),
                    "https://github.com/Asaiuta/AudioPlayer",
                    cx,
                ))
        };
        let environment = || {
            div()
                .rounded(self.unit(12.))
                .bg(rgb(colors.panel))
                .p(self.unit(16.))
                .flex()
                .flex_col()
                .gap(self.unit(10.))
                .children(
                    [
                        (crate::tr!("settings.version"), env!("CARGO_PKG_VERSION")),
                        (crate::tr!("settings.interface"), "GPUI / Rust"),
                        (
                            crate::tr!("settings.operating_system"),
                            std::env::consts::OS,
                        ),
                        (crate::tr!("settings.architecture"), std::env::consts::ARCH),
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
                )
        };
        vec![
            self.section(
                "settings.about",
                [self.block(settings::APPLICATION_VERSION, brand)],
                cx,
            ),
            unavailable::section("settings.group_updates", self, cx),
            self.section(
                "settings.special_thanks",
                [self.block(settings::OPEN_SOURCE_PROJECTS, cards)],
                cx,
            ),
            self.section(
                "settings.community",
                [self.block(settings::PROJECT_HOMEPAGE, community)],
                cx,
            ),
            self.section(
                "settings.environment_info",
                [self.block(settings::RUNTIME_ENVIRONMENT, environment)],
                cx,
            ),
        ]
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

describe_settings! {
    APPLICATION_VERSION = Setting::text(
        Category::About,
        "settings.application_version",
        "settings.application_version",
    );
    OPEN_SOURCE_PROJECTS = Setting::text(
        Category::About,
        "settings.open_source_projects",
        "settings.open_source_projects",
    );
    PROJECT_HOMEPAGE = Setting::text(
        Category::About,
        "settings.project_homepage",
        "settings.project_homepage",
    );
    RUNTIME_ENVIRONMENT = Setting::text(
        Category::About,
        "settings.runtime_environment",
        "settings.runtime_environment",
    );
}

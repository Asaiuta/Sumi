use super::*;
use crate::assets::Icon;
use crate::software_update::{self, Channel};
use crate::{controls::ActionButton, typography::label};

const UPDATE_GROUP: &str = "settings.group_updates";
pub(super) const APP_VERSION: &str = if software_update::RELEASE_VERSION.is_empty() {
    env!("CARGO_PKG_VERSION")
} else {
    software_update::RELEASE_VERSION
};

impl SettingsView {
    pub(super) fn about(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let colors = crate::theme::colors(cx);
        let update_dialog = self.update_dialog.clone();
        let checking = update_dialog.read(cx).is_checking();
        let update_available = update_dialog.read(cx).available();
        let brand = setting_card(self.scale, cx)
            .px(self.unit(16.))
            .py(self.unit(12.))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(self.unit(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(self.unit(16.))
                    .child(icon(Icon::Sumi, 34. * self.scale, colors.accent))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(self.unit(8.))
                            .text_size(self.unit(18.))
                            .line_height(self.unit(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Sumi")
                            .child(
                                div()
                                    .rounded_full()
                                    .px(self.unit(6.))
                                    .text_size(self.unit(12.))
                                    .line_height(self.unit(18.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(colors.accent))
                                    .bg(tint(colors.accent, 0.10))
                                    .child(format!("v{APP_VERSION}")),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(self.unit(8.))
                    .when(software_update::SUPPORTED, |actions| {
                        actions.child(
                            ActionButton::labeled(
                                "about-check-update",
                                if update_available {
                                    crate::tr!("settings.update_dialog_title")
                                } else {
                                    crate::i18n::text(settings::CHECK_UPDATE.key)
                                },
                                36.,
                            )
                            .icon(Icon::Refresh)
                            .scaled(self.scale)
                            .disabled(checking)
                            .on_click(move |_, window, cx| {
                                update_dialog
                                    .update(cx, |this, cx| this.check_manually(window, cx));
                            }),
                        )
                    })
                    .child(
                        ActionButton::labeled("about-logs", crate::tr!("settings.open_logs"), 36.)
                            .scaled(self.scale)
                            .on_click(|_, _, cx| match crate::runtime::data_directory() {
                                Ok(directory) => {
                                    let paths =
                                        sumi_application::runtime::RuntimePaths::in_directory(
                                            directory,
                                        );
                                    cx.open_with_system(&paths.log_dir);
                                }
                                Err(error) => crate::feedback::show(
                                    crate::i18n::error(&error)
                                        .context("settings.could_not_open_logs", "error"),
                                    true,
                                    cx,
                                ),
                            }),
                    ),
            )
            .children(self.release_status(cx));
        let link_grid = || div().grid().grid_cols(3).gap(self.unit(10.));
        let projects = link_grid().children(
            [
                (
                    "about-gpui",
                    "GPUI",
                    crate::tr!("settings.native_gpu_interface_framework"),
                    "https://www.gpui.rs/",
                ),
                (
                    "about-amll",
                    "applemusic-like-lyrics",
                    crate::tr!("settings.reference_implementation_for_lyric_effects"),
                    "https://github.com/Steve-xmh/applemusic-like-lyrics",
                ),
                (
                    "about-ncm-api",
                    "NeteaseCloudMusicApiEnhanced",
                    crate::tr!("settings.netease_api_reference"),
                    "https://github.com/neteasecloudmusicapienhanced/api-enhanced",
                ),
                (
                    "about-splayer-next",
                    "SPlayer-Next",
                    crate::tr!("settings.interface_reference"),
                    "https://github.com/SPlayer-Dev/SPlayer-Next",
                ),
            ]
            .into_iter()
            .map(|(id, name, description, url)| {
                let card = self.about_link(id, name, description, url, cx);
                crate::tooltip::hint(id, card, name, gpui_kit::base::Placement::Top, window, cx)
            }),
        );
        let community = link_grid().child(
            setting_card(self.scale, cx)
                .id("about-project")
                .min_w_0()
                .px(self.unit(16.))
                .py(self.unit(12.))
                .flex()
                .items_center()
                .gap(self.unit(10.))
                .cursor_pointer()
                .hover(|card| card.shadow_md())
                .child(icon(Icon::Globe, 20. * self.scale, colors.muted))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Sumi"),
                )
                .on_click(|_, _, cx| cx.open_url("https://github.com/Asaiuta/Sumi")),
        );
        let environment = setting_card(self.scale, cx)
            .px(self.unit(16.))
            .py(self.unit(12.))
            .flex()
            .flex_col()
            .gap(self.unit(6.))
            .line_height(self.unit(20.))
            .children(
                [
                    (crate::tr!("settings.version"), APP_VERSION),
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
                        .flex_wrap()
                        .items_baseline()
                        .gap_x(self.unit(8.))
                        .child(div().text_color(tint(colors.ink, 0.6)).child(label(name)))
                        .child(label(value))
                }),
            );
        let mut update_rows = vec![SettingRow::block(settings::APPLICATION_VERSION, brand)];
        if software_update::SUPPORTED {
            update_rows.push(self.update_channel(window, cx));
            update_rows.push(self.toggle(
                "update-check-on-startup",
                settings::AUTO_CHECK_UPDATE,
                |p| p.software_update.check_on_startup,
                |p, enabled| p.software_update.check_on_startup = enabled,
                window,
                cx,
            ));
        }
        vec![
            self.section(UPDATE_GROUP, update_rows, cx),
            self.section(
                "settings.special_thanks",
                [SettingRow::block(settings::OPEN_SOURCE_PROJECTS, projects)],
                cx,
            ),
            self.section(
                "settings.community",
                [SettingRow::block(settings::PROJECT_HOMEPAGE, community)],
                cx,
            ),
            self.section(
                "settings.environment_info",
                [SettingRow::block(
                    settings::RUNTIME_ENVIRONMENT,
                    environment,
                )],
                cx,
            ),
        ]
    }

    fn update_channel(&self, window: &mut Window, cx: &mut Context<Self>) -> SettingRow {
        let update_dialog = self.update_dialog.clone();
        self.row(
            settings::UPDATE_CHANNEL,
            |_, cx| {
                let current = cx.global::<Preferences>().software_update.channel;
                let selected = Channel::ALL.iter().position(|&channel| channel == current);
                crate::select_field::SelectField::new(
                    "update-channel",
                    crate::i18n::text(settings::UPDATE_CHANNEL.key),
                    &[
                        crate::tr!("settings.update_channel_installed"),
                        crate::tr!("settings.update_channel_stable"),
                        crate::tr!("settings.update_channel_preview"),
                    ],
                    selected.unwrap_or_default(),
                )
                .scaled(self.scale)
                .on_change(move |index, window, cx| {
                    let channel = Channel::ALL[index];
                    if cx.global::<Preferences>().software_update.channel == channel {
                        return;
                    }
                    preferences::change(cx, |p| p.software_update.channel = channel);
                    update_dialog.update(cx, |this, cx| this.reset(window, cx));
                })
            },
            cx,
            window,
        )
    }

    fn release_status(&self, cx: &App) -> Option<Div> {
        use software_update::Status;
        let mut release = None;
        let update = self.update_dialog.read(cx);
        let message = if update.is_checking() {
            crate::tr!("settings.update_checking").into()
        } else {
            match update.result()? {
                Ok(Status::Available(details)) => {
                    crate::tf!("settings.update_available", version = details.version)
                }
                Ok(Status::Published(details)) => {
                    release = Some(&details.version);
                    crate::tf!("settings.update_published", version = details.version)
                }
                Ok(Status::UpToDate) => crate::tr!("settings.update_up_to_date").into(),
                Ok(Status::NoRelease) => crate::tr!("settings.update_no_release").into(),
                Err(()) => crate::tr!("settings.update_check_failed").into(),
            }
        };
        let colors = crate::theme::colors(cx);
        Some(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(self.unit(8.))
                .text_color(rgb(colors.muted))
                .child(div().min_w_0().child(label(message)))
                .when_some(release, |row, version| {
                    let url = software_update::release_url(version);
                    row.child(
                        ActionButton::labeled(
                            "about-open-release",
                            crate::tr!("settings.update_open_release"),
                            36.,
                        )
                        .scaled(self.scale)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                }),
        )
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
        setting_card(self.scale, cx)
            .id(id)
            .min_w_0()
            .px(self.unit(16.))
            .py(self.unit(12.))
            .flex()
            .flex_col()
            .gap(self.unit(2.))
            .cursor_pointer()
            .hover(|card| card.shadow_md())
            .child(
                div()
                    .truncate()
                    .line_height(self.unit(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                div()
                    .truncate()
                    .text_size(self.unit(12.))
                    .line_height(self.unit(16.))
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
    CHECK_UPDATE = Setting::text(Category::About, "settings.option_check_update_now", "settings.update_check_help")
        .in_group(UPDATE_GROUP)
        .when(|_, _| software_update::SUPPORTED)
        .located_at(settings::APPLICATION_VERSION);
    UPDATE_CHANNEL = Setting::text(Category::About, "settings.option_update_channel", "settings.update_channel_help")
        .in_group(UPDATE_GROUP)
        .when(|_, _| software_update::SUPPORTED);
    AUTO_CHECK_UPDATE = Setting::text(Category::About, "settings.option_auto_check_update", "settings.update_auto_check_help")
        .in_group(UPDATE_GROUP)
        .when(|_, _| software_update::SUPPORTED);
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

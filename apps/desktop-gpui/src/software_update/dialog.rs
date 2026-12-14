use super::{Channel, RELEASE_VERSION, ReleaseDetails, SUPPORTED, Status, check, release_url};
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, tint},
    latest_request::LatestRequest,
    modal::{FocusRestore, Presentation},
    preferences::Preferences,
    service_adapter::Client as ServiceClient,
    typography::label,
};
use gpui_kit::{base::actions::Cancel, prelude::FluentBuilder, *};

struct Check {
    channel: Channel,
    startup: bool,
}

pub(crate) struct UpdateDialog {
    services: sumi_application::application::AppServices,
    lane: LatestRequest<Check>,
    request: Option<Task<()>>,
    checking: bool,
    result: Option<Result<Status, ()>>,
    open: bool,
    focus: FocusHandle,
    restore_focus: FocusRestore,
}

impl UpdateDialog {
    pub(crate) fn new(client: std::sync::Arc<ServiceClient>, cx: &mut Context<Self>) -> Self {
        Self {
            services: client.services.clone(),
            lane: LatestRequest::default(),
            request: None,
            checking: false,
            result: None,
            open: false,
            focus: cx.focus_handle(),
            restore_focus: FocusRestore::default(),
        }
    }

    pub(crate) fn is_checking(&self) -> bool {
        self.checking
    }

    pub(crate) fn result(&self) -> Option<&Result<Status, ()>> {
        self.result.as_ref()
    }

    pub(crate) fn available(&self) -> bool {
        self.release().is_some()
    }

    fn release(&self) -> Option<&ReleaseDetails> {
        match &self.result {
            Some(Ok(Status::Available(release))) => Some(release),
            _ => None,
        }
    }

    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open || !self.available() {
            return;
        }
        self.restore_focus.capture(window, cx);
        self.open = true;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            self.restore_focus
                .restore_if_owned_by(&self.focus, window, cx);
            cx.notify();
        }
    }

    pub(crate) fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        self.lane.invalidate();
        self.checking = false;
        self.result = None;
        cx.notify();
    }

    pub(crate) fn check_on_startup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if SUPPORTED && cx.global::<Preferences>().software_update.check_on_startup {
            self.check(true, window, cx);
        }
    }

    pub(crate) fn check_manually(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.available() {
            self.open(window, cx);
        } else {
            self.check(false, window, cx);
        }
    }

    fn check(&mut self, startup: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        let channel = cx.global::<Preferences>().software_update.channel;
        self.checking = true;
        self.result = None;
        self.lane.replace(Check { channel, startup });
        self.start(window, cx);
        cx.notify();
    }

    fn start(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((generation, request)) = self.lane.start() else {
            return;
        };
        let handle = window.window_handle();
        let updater_client = self.services.network().updater_client();
        let work = cx.background_executor().spawn(async move {
            let client = updater_client?;
            check(request.channel, client)
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await.map_err(|error| {
                log::warn!("Sumi release check failed: {error:#}");
            });
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.request = None;
                    if this.lane.finish(generation) {
                        this.checking = false;
                        this.result = Some(result);
                        if !request.startup
                            || cx.global::<Preferences>().software_update.check_on_startup
                        {
                            this.notify_result(request.startup, window, cx);
                        }
                        cx.notify();
                    }
                    this.start(window, cx);
                });
            });
        }));
    }

    fn notify_result(&mut self, startup: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.result.as_ref() {
            Some(Ok(Status::Available(_))) => self.open(window, cx),
            Some(Ok(Status::UpToDate)) if !startup => {
                crate::feedback::show(crate::tm!("settings.update_up_to_date"), false, cx);
            }
            Some(Err(())) if !startup => {
                crate::feedback::show(crate::tm!("settings.update_check_failed"), true, cx);
            }
            _ => {}
        }
    }
}

impl Render for UpdateDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presentation = Presentation::sample("software-update", self.open, window, cx);
        let Some(release) = self.release().filter(|_| presentation.visible) else {
            return div().into_any_element();
        };
        let open = self.open;
        let owner = cx.entity().downgrade();
        let download = owner.clone();
        let colors = crate::theme::colors(cx);
        let unit = |value| presentation.unit(value);
        let version_tag = |version: String, active| {
            let color = if active { colors.accent } else { colors.muted };
            div()
                .px(unit(8.))
                .py(unit(2.))
                .rounded(unit(5.))
                .bg(tint(color, 0.12))
                .text_color(rgb(color))
                .child(label(version))
        };
        let metadata = |glyph, value: String| {
            div()
                .flex()
                .items_center()
                .gap(unit(5.))
                .child(icon(glyph, 14. * presentation.scale, colors.muted))
                .child(label(value))
        };
        let url = release_url(&release.version);
        let version_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(unit(8.))
            .child(version_tag(format!("v{RELEASE_VERSION}"), false))
            .child(icon(
                Icon::ChevronRight,
                16. * presentation.scale,
                colors.muted,
            ))
            .child(version_tag(format!("v{}", release.version), true));
        presentation
            .dialog(cx)
            .focus_handle(self.focus.clone())
            .layer(5, open)
            .on_cancel(move |_, _, _| open)
            .request_close(move |_, window, cx| {
                let _ = owner.update(cx, |this, cx| this.close(window, cx));
            })
            .popup(
                presentation
                    .frame(
                        crate::tr!("settings.update_dialog_title"),
                        520.,
                        false,
                        window,
                        cx,
                    )
                    .child(
                        div()
                            .px(unit(20.))
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(unit(12.))
                            .child(version_row)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(unit(14.))
                                    .text_size(unit(12.))
                                    .text_color(rgb(colors.muted))
                                    .children(release.published_at.map(|date| {
                                        metadata(
                                            Icon::CalendarDays,
                                            date.with_timezone(&chrono::Local)
                                                .format("%Y-%m-%d")
                                                .to_string(),
                                        )
                                    }))
                                    .when(release.size > 0, |row| {
                                        row.child(metadata(
                                            Icon::HardDrive,
                                            crate::formatting::format_bytes(release.size),
                                        ))
                                    }),
                            )
                            .when(!release.notes.is_empty(), |body| {
                                body.child(release.notes.panel(&presentation, colors.muted))
                            }),
                    )
                    .child(
                        presentation
                            .footer()
                            .child(
                                ActionButton::labeled(
                                    "software-update-later",
                                    crate::tr!("settings.update_later"),
                                    36.,
                                )
                                .scaled(presentation.scale)
                                .disabled(!open)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(Cancel), cx)
                                }),
                            )
                            .child(
                                ActionButton::labeled(
                                    "software-update-page",
                                    crate::tr!("settings.update_open_release"),
                                    36.,
                                )
                                .solid(colors.ink, colors.bright)
                                .scaled(presentation.scale)
                                .disabled(!open)
                                .on_click(move |_, window, cx| {
                                    let _ = download.update(cx, |this, cx| {
                                        if this.open {
                                            cx.open_url(&url);
                                            this.close(window, cx);
                                        }
                                    });
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }
}

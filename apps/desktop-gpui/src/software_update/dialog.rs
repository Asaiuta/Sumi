use super::{Channel, RELEASE_VERSION, ReleaseDetails, SUPPORTED, Status, Updater, release_url};
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, tint},
    formatting::format_bytes,
    latest_request::LatestRequest,
    modal::{FocusRestore, Presentation},
    preferences::Preferences,
    typography::label,
};
use gpui_kit::{base::actions::Cancel, prelude::FluentBuilder, *};

struct Check {
    channel: Channel,
    startup: bool,
}

// The GPUI task owns the worker receipt. Dropping the task cancels that request.
struct Download {
    received: u64,
    _task: Task<()>,
}

pub(crate) struct UpdateDialog {
    updater: Updater,
    lane: LatestRequest<Check>,
    request: Option<Task<()>>,
    checking: bool,
    result: Option<Result<Status, ()>>,
    download: Option<Download>,
    open: bool,
    focus: FocusHandle,
    restore_focus: FocusRestore,
}

impl UpdateDialog {
    pub(crate) fn new(updater: Updater, cx: &mut Context<Self>) -> Self {
        Self {
            updater,
            lane: LatestRequest::default(),
            request: None,
            checking: false,
            result: None,
            download: None,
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

    /// Closing the dialog also cancels a running download.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.download = None;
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

    fn update_now(&mut self, cx: &mut Context<Self>) {
        let Some(installer) = self
            .release()
            .filter(|_| self.download.is_none())
            .map(|r| r.installer.clone())
        else {
            return;
        };
        let updater = self.updater.clone();
        let (progress, mut received) = tokio::sync::watch::channel(0);
        let task = cx.spawn(async move |this, cx| {
            let work = updater.download(installer, progress);
            tokio::pin!(work);
            let result = loop {
                tokio::select! {
                    biased;
                    result = &mut work => break result,
                    Ok(()) = received.changed() => {
                        let bytes = *received.borrow_and_update();
                        if this.update(cx, |this, cx| {
                            if let Some(download) = &mut this.download {
                                download.received = bytes;
                                cx.notify();
                            }
                        }).is_err() { return; }
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.download = None;
                match result {
                    Ok(installer) => {
                        installer.install_on_exit();
                        crate::actions::dispatch(crate::actions::Action::Quit, cx);
                    }
                    Err(error) => {
                        log::warn!("Sumi update download failed: {error:#}");
                        crate::feedback::show(
                            crate::tm!("settings.update_download_failed"),
                            true,
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        });
        self.download = Some(Download {
            received: 0,
            _task: task,
        });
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
        if self.checking || self.download.is_some() {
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
        let updater = self.updater.clone();
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = updater.check(request.channel).await.map_err(|error| {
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
        let release_page = owner.clone();
        let install = owner.clone();
        let size = release.installer.size;
        let received = self.download.as_ref().map(|d| d.received);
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
                                    .when(size > 0, |row| {
                                        row.child(metadata(Icon::HardDrive, format_bytes(size)))
                                    }),
                            )
                            .when(!release.notes.is_empty(), |body| {
                                body.child(release.notes.panel(&presentation, colors.muted))
                            })
                            .children(received.map(|received| {
                                download_progress(received, size, &presentation, window, cx)
                            })),
                    )
                    .child(match received {
                        Some(_) => presentation.footer().child(presentation.cancel(!open)),
                        None => presentation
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
                                .scaled(presentation.scale)
                                .disabled(!open)
                                .on_click(move |_, window, cx| {
                                    let _ = release_page.update(cx, |this, cx| {
                                        if this.open {
                                            cx.open_url(&url);
                                            this.close(window, cx);
                                        }
                                    });
                                }),
                            )
                            .child(
                                ActionButton::labeled(
                                    "software-update-install",
                                    crate::tr!("settings.update_install_now"),
                                    36.,
                                )
                                .solid(colors.ink, colors.bright)
                                .scaled(presentation.scale)
                                .disabled(!open)
                                .on_click(move |_, _, cx| {
                                    let _ = install.update(cx, |this, cx| {
                                        if this.open {
                                            this.update_now(cx);
                                        }
                                    });
                                }),
                            ),
                    }),
            )
            .into_any_element()
    }
}

fn download_progress(
    received: u64,
    size: u64,
    presentation: &Presentation,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let colors = crate::theme::colors(cx);
    let unit = |value| presentation.unit(value);
    let fraction = gpui_kit::base::motion::transition(
        "software-update-progress",
        (received as f32 / size.max(1) as f32).min(1.),
        crate::controls::standard(200),
        window,
        cx,
    );
    div()
        .flex()
        .flex_col()
        .gap(unit(6.))
        .text_size(unit(12.))
        .text_color(rgb(colors.muted))
        .child(label(crate::tf!(
            "settings.update_downloading",
            received = format_bytes(received),
            total = format_bytes(size)
        )))
        .child(
            div()
                .w_full()
                .h(unit(6.))
                .rounded_full()
                .bg(tint(colors.ink, 0.08))
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(relative(fraction))
                        .bg(rgb(colors.accent)),
                ),
        )
}

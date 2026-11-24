use super::*;
use crate::{
    controls::{ActionButton, tint},
    modal::Presentation,
    theme::tokens,
    typography::label,
};
use gpui_kit::base::Dialog;
use gpui_kit::prelude::FluentBuilder;
use std::time::Duration;
use sumi_app::application::cloud_upload::{Account, Action, Row, Stage};

impl CloudView {
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_upload_open(&self) -> bool {
        self.upload_open
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_upload(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && !self.upload_open {
            self.open_upload(window, cx);
        } else if !open && self.upload_open {
            self.close_upload(window, cx);
        }
    }

    pub(super) fn dismiss_upload(&mut self) {
        self.upload_open = false;
        self.upload_restore = None;
        self.upload_poll = None;
    }

    pub(super) fn open_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.user.is_none() {
            crate::feedback::show(
                crate::tr!("actions.sign_in_to_your_music_service_first"),
                true,
                cx,
            );
            return;
        }
        self.upload_restore = window.focused(cx);
        self.upload_open = true;
        self.upload_error = None;
        self.refresh_upload_rows();
        window.focus(&self.upload_focus, cx);
        self.start_upload_poll(cx);
        cx.notify();
    }

    fn close_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.upload_open = false;
        self.upload_poll = None;
        if let Some(focus) = self.upload_restore.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn account(&self) -> Option<Account> {
        Some(Account {
            user: self.user?,
            revision: self.account_revision,
        })
    }

    fn refresh_upload_rows(&mut self) {
        let Some(account) = self.account() else {
            self.upload_rows.clear();
            self.upload_sent.clear();
            return;
        };
        let service = self.client.services.cloud_upload();
        self.upload_rows = service.rows(account).unwrap_or_default();
        self.upload_sent = self
            .upload_rows
            .iter()
            .map(|row| (row.id, service.sent(row.id)))
            .collect();
    }

    fn start_upload_poll(&mut self, cx: &mut Context<Self>) {
        if self.upload_poll.is_some() {
            return;
        }
        let service = self.client.services.cloud_upload();
        self.upload_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let keep_running = this
                    .update(cx, |this, cx| {
                        if !this.active || !this.upload_open {
                            return false;
                        }
                        if let Some(account) = this.account() {
                            this.upload_rows = service.rows(account).unwrap_or_default();
                            this.upload_sent = this
                                .upload_rows
                                .iter()
                                .map(|row| (row.id, service.sent(row.id)))
                                .collect();
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        }));
    }

    fn pick_upload_files(&mut self, cx: &mut Context<Self>) {
        if self.upload_operation.is_some() {
            return;
        }
        let paths = match picker::pick_audio_files() {
            Ok(Some(paths)) => paths,
            Ok(None) => return,
            Err(error) => {
                self.upload_error = Some(error);
                cx.notify();
                return;
            }
        };
        let Some(account) = self.account() else {
            return;
        };
        let ticket = self.client.services.cloud_upload().enqueue(account, paths);
        self.upload_error = None;
        self.watch_upload_operation(ticket, cx);
    }

    fn submit_upload_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.upload_operation.is_some() {
            return;
        }
        let Some(account) = self.account() else {
            return;
        };
        let ticket = self.client.services.cloud_upload().action(account, action);
        self.watch_upload_operation(ticket, cx);
    }

    fn watch_upload_operation(
        &mut self,
        ticket: Result<sumi_app::application::jobs::Ticket<()>, sumi_app::application::AppError>,
        cx: &mut Context<Self>,
    ) {
        match ticket {
            Err(error) => {
                self.upload_error = Some(error.to_string());
                cx.notify();
            }
            Ok(ticket) => {
                self.upload_operation = Some(cx.spawn(async move |this, cx| {
                    let result = ticket.result().await;
                    let _ = this.update(cx, |this, cx| {
                        this.upload_operation = None;
                        this.upload_error = result.err().map(|error| error.to_string());
                        this.refresh_upload_rows();
                        cx.notify();
                    });
                }));
            }
        }
    }

    pub(super) fn upload_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let presentation = Presentation::sample("cloud-upload", self.upload_open, window, cx);
        if !presentation.visible {
            return div().into_any_element();
        }
        let colors = crate::theme::colors(cx);
        let has_finished = self.upload_rows.iter().any(|row| row.stage.terminal());
        let select = ActionButton::labeled(
            "cloud-upload-select",
            crate::tr!("cloud.upload.select_file"),
            "assets.file_plus_2",
            36.,
        )
        .disabled(self.upload_operation.is_some())
        .on_click(cx.listener(|this, _, _, cx| this.pick_upload_files(cx)));
        let controls = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(presentation.unit(8.))
            .child(select)
            .when(has_finished, |element| {
                element.child(
                    ActionButton::labeled(
                        "cloud-upload-clear-finished",
                        crate::tr!("cloud.upload.clear_finished"),
                        "assets.clear",
                        32.,
                    )
                    .disabled(self.upload_operation.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.submit_upload_action(Action::ClearFinished, cx)
                    })),
                )
            });
        let mut body = div()
            .px(presentation.unit(20.))
            .pb(presentation.unit(16.))
            .flex()
            .flex_col()
            .gap(presentation.unit(12.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(presentation.unit(8.))
                    .rounded(presentation.unit(8.))
                    .bg(tint(colors.accent, 0.08))
                    .px(presentation.unit(12.))
                    .py(presentation.unit(12.))
                    .text_size(presentation.unit(12.))
                    .line_height(presentation.unit(19.5))
                    .text_color(rgb(colors.ink))
                    .child(crate::assets::icon("assets.info", 16., colors.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label(crate::tr!("cloud.upload.risk_tip"))),
                    ),
            )
            .child(controls);
        if let Some(error) = &self.upload_error {
            body = body.child(
                div()
                    .text_color(rgb(tokens::ERROR))
                    .child(label(error.clone())),
            );
        }
        if self.upload_rows.is_empty() {
            body = body.child(
                div()
                    .py(presentation.unit(48.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(presentation.unit(12.))
                    .text_color(tint(colors.muted, 0.55))
                    .child(crate::assets::icon("assets.upload", 36., colors.muted).opacity(0.35))
                    .child(label(crate::tr!("cloud.upload.empty_hint"))),
            );
        } else {
            let count = self.upload_rows.len();
            self.upload_scroll.sync(count, 1, px(72.));
            let maximum = (window.viewport_size().height * 0.52).max(px(96.));
            let list_height = px((count as f32 * 72. + 44.).min(f32::from(maximum)));
            let scale = presentation.scale;
            body =
                body.child(div().h(list_height).max_h(maximum).min_h_0().child(
                    self.upload_scroll.render(
                        "cloud-upload-rows",
                        cx,
                        move |this, index, _, cx| {
                            this.upload_row(&this.upload_rows[index], scale, cx)
                                .into_any_element()
                        },
                    ),
                ));
        }

        let content = presentation
            .frame(crate::tr!("cloud.upload.title"), 440., false, window, cx)
            .child(body);
        let view = cx.entity().downgrade();
        Dialog::new(cx)
            .focus_handle(self.upload_focus.clone())
            .layer(3, true)
            .on_cancel(|_, _, _| true)
            .request_close(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.close_upload(window, cx));
            })
            .backdrop(presentation.backdrop())
            .popup(content)
            .into_any_element()
    }

    fn upload_row(&self, row: &Row, scale: f32, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let terminal = row.stage.terminal();
        let progress = self.upload_sent.get(&row.id).copied().unwrap_or_default();
        let percent = if row.size == 0 {
            0
        } else {
            ((progress as f64 / row.size as f64) * 100.)
                .round()
                .clamp(0., 100.) as u8
        };
        let status = match row.stage {
            Stage::Queued => crate::tr!("cloud.upload.queued").to_string(),
            Stage::Checking => crate::tr!("cloud.upload.checking").to_string(),
            Stage::Uploading => format!("{percent}%"),
            Stage::Finishing => crate::tr!("cloud.upload.finishing").to_string(),
            Stage::Done => crate::tr!("cloud.upload.done").to_string(),
            Stage::Instant => crate::tr!("cloud.upload.instant").to_string(),
            Stage::Failed => row
                .error
                .as_deref()
                .unwrap_or(crate::tr!("cloud.upload.failed"))
                .to_owned(),
            Stage::Cancelled => crate::tr!("cloud.upload.cancelled").to_string(),
        };
        let status_color = if row.stage == Stage::Failed {
            tokens::ERROR
        } else if matches!(row.stage, Stage::Done | Stage::Instant) {
            tokens::SUCCESS
        } else {
            colors.muted
        };
        let status_icon = match row.stage {
            Stage::Queued | Stage::Checking => "assets.current_track_in_queue",
            Stage::Uploading | Stage::Finishing => "assets.upload",
            Stage::Done => "cloud.upload.done",
            Stage::Instant => "assets.quick_search",
            Stage::Failed => "assets.search-x",
            Stage::Cancelled => "assets.remove_from_queue",
        };
        let unit = |value| px(value * scale);
        let mut item = div()
            .w_full()
            .h(unit(64.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(unit(10.))
            .rounded(unit(6.))
            .border_1()
            .border_color(tint(colors.border, 0.35))
            .bg(tint(colors.surface, 0.65))
            .px(unit(10.))
            .child(
                div()
                    .w(unit(24.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(crate::assets::icon(status_icon, 16. * scale, status_color)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(unit(4.))
                    .child(
                        div()
                            .truncate()
                            .text_size(unit(13.))
                            .child(label(row.name.to_string())),
                    )
                    .child(if row.stage == Stage::Uploading {
                        div()
                            .flex()
                            .items_center()
                            .gap(unit(8.))
                            .child(
                                div()
                                    .h(unit(5.))
                                    .flex_1()
                                    .overflow_hidden()
                                    .rounded_full()
                                    .bg(tint(colors.ink, 0.1))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(percent as f32 / 100.))
                                            .rounded_full()
                                            .bg(rgb(colors.accent)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(unit(11.))
                                    .text_color(rgb(status_color))
                                    .child(status),
                            )
                    } else {
                        div()
                            .truncate()
                            .text_size(unit(11.))
                            .text_color(rgb(status_color))
                            .child(status)
                    }),
            );
        if row.stage == Stage::Queued
            || row.stage == Stage::Checking
            || row.stage == Stage::Uploading
            || row.stage == Stage::Finishing
        {
            let id = row.id;
            item = item.child(
                ActionButton::new(
                    ("cloud-upload-cancel", id),
                    "assets.remove_from_queue",
                    28.,
                    colors.ink,
                )
                .glyph(14.)
                .hover_fill(0.12)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.submit_upload_action(Action::Cancel(id), cx)
                })),
            );
        } else if row.retryable && row.stage == Stage::Failed {
            let id = row.id;
            item = item.child(
                ActionButton::new(("cloud-upload-retry", id), "assets.reset", 28., colors.ink)
                    .glyph(14.)
                    .hover_fill(0.12)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.submit_upload_action(Action::Retry(id), cx)
                    })),
            );
        } else if terminal {
            let id = row.id;
            item = item.child(
                ActionButton::new(
                    ("cloud-upload-remove", id),
                    "assets.remove_from_queue",
                    28.,
                    colors.ink,
                )
                .glyph(14.)
                .hover_fill(0.12)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.submit_upload_action(Action::Remove(id), cx)
                })),
            );
        } else if row.size > 0 {
            item = item.child(
                div()
                    .text_size(unit(11.))
                    .text_color(rgb(colors.muted))
                    .child(crate::model::format_bytes(row.size)),
            );
        }
        item
    }
}

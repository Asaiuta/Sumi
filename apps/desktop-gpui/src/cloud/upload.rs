//! Upload dialog owns selection, progress subscription, receipts and focus.
use super::take_focus_if_owned;
use crate::{
    assets::Icon,
    controls::{ActionButton, tint},
    i18n::Message,
    modal::Presentation,
    theme::tokens,
    typography::label,
};
use gpui_kit::{base::Dialog, prelude::FluentBuilder, *};
use std::time::Duration;
use sumi_app::application::{
    AppError,
    cloud_upload::{Account, Action, CloudUpload, Row, RowProgress, Stage},
    jobs::Ticket,
};

#[derive(Default)]
struct Snapshot {
    rows: Vec<RowProgress>,
    error: Option<Message>,
}
impl Snapshot {
    fn apply(&mut self, result: Result<Vec<RowProgress>, AppError>) -> bool {
        match result {
            Ok(rows) => {
                let changed = self.rows != rows || self.error.is_some();
                self.rows = rows;
                self.error = None;
                changed
            }
            Err(error) => {
                let error = crate::i18n::error(&error);
                let changed = self.error.as_ref() != Some(&error);
                self.error = Some(error);
                changed
            }
        }
    }
    fn uploading(&self) -> bool {
        self.rows
            .iter()
            .any(|progress| progress.row.stage == Stage::Uploading)
    }
}

pub(super) struct UploadDialog {
    service: CloudUpload,
    account: Option<Account>,
    open: bool,
    snapshot: Snapshot,
    operation_error: Option<Message>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    pending_restore: Option<FocusHandle>,
    scroll: UniformListScrollHandle,
    poll: Option<Task<()>>,
    operation: Option<Task<()>>,
    picker: Option<Task<()>>,
}
impl UploadDialog {
    pub fn new(service: CloudUpload, cx: &mut Context<Self>) -> Self {
        Self {
            service,
            account: None,
            open: false,
            snapshot: Snapshot::default(),
            operation_error: None,
            focus: cx.focus_handle(),
            restore: None,
            pending_restore: None,
            scroll: UniformListScrollHandle::new(),
            poll: None,
            operation: None,
            picker: None,
        }
    }
    pub fn configure(&mut self, account: Option<Account>, cx: &mut Context<Self>) {
        if self.account == account {
            return;
        }
        self.dismiss(cx);
        self.account = account;
        self.snapshot = Snapshot::default();
        self.operation_error = None;
        // Dropping the receipt does not cancel a mutation already accepted by the service.
        self.operation = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
    #[cfg(all(windows, feature = "native-probe"))]
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        if self.account.is_none() {
            crate::feedback::show(
                crate::tr!("actions.sign_in_to_your_music_service_first"),
                true,
                cx,
            );
            return;
        }
        self.restore_pending_focus(window, cx);
        self.restore = window.focused(cx);
        self.open = true;
        window.focus(&self.focus, cx);
        self.operation_error = None;
        self.start_poll(cx);
        cx.notify();
    }
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let restore =
            take_focus_if_owned(&mut self.restore, self.focus.contains_focused(window, cx));
        self.open = false;
        self.poll = None;
        self.picker = None;
        self.pending_restore = None;
        if let Some(focus) = restore {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.poll = None;
        self.picker = None;
        if let Some(restore) = self.restore.take() {
            self.pending_restore = Some(restore);
        }
        cx.notify();
    }
    fn restore_pending_focus(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(restore) = take_focus_if_owned(
            &mut self.pending_restore,
            self.focus.contains_focused(window, cx),
        ) {
            window.focus(&restore, cx);
        }
    }
    fn refresh(&mut self) -> bool {
        let Some(account) = self.account else {
            return false;
        };
        self.snapshot.apply(self.service.snapshot(account))
    }
    fn start_poll(&mut self, cx: &mut Context<Self>) {
        let mut updates = match self.service.subscribe() {
            Ok(updates) => updates,
            Err(error) => {
                self.snapshot.apply(Err(error));
                return;
            }
        };
        self.refresh();
        let mut uploading = self.snapshot.uploading();
        self.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                if uploading {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                } else if updates.changed().await.is_err() {
                    break;
                }
                let Some(next_uploading) = this
                    .update(cx, |this, cx| {
                        if !this.open {
                            return None;
                        }
                        if this.refresh() {
                            cx.notify();
                        }
                        Some(this.snapshot.uploading())
                    })
                    .unwrap_or(None)
                else {
                    break;
                };
                uploading = next_uploading;
            }
        }));
    }
    fn choose_files(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.picker.is_some() {
            return;
        }
        let Some(account) = self.account else {
            return;
        };
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(crate::tr!("cloud.upload.select_file").into()),
        });
        self.operation_error = None;
        self.picker = Some(cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.picker = None;
                if !this.open || this.account != Some(account) {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        let ticket = this.service.enqueue(account, paths);
                        this.watch_operation(account, ticket, cx);
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => this.operation_error = Some(crate::i18n::error(&error)),
                    Err(error) => this.operation_error = Some(crate::i18n::error(&error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn submit(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let Some(account) = self.account else {
            return;
        };
        self.operation_error = None;
        let ticket = self.service.action(account, action);
        self.watch_operation(account, ticket, cx);
    }
    fn watch_operation(
        &mut self,
        account: Account,
        ticket: Result<Ticket<()>, AppError>,
        cx: &mut Context<Self>,
    ) {
        match ticket {
            Err(error) => self.operation_error = Some(crate::i18n::error(&error)),
            Ok(ticket) => {
                self.operation = Some(cx.spawn(async move |this, cx| {
                    let result = ticket.result().await;
                    let _ = this.update(cx, |this, cx| {
                        this.operation = None;
                        if this.account != Some(account) {
                            return;
                        }
                        this.operation_error = result.err().map(|error| crate::i18n::error(&error));
                        this.refresh();
                        cx.notify();
                    });
                }));
            }
        }
        cx.notify();
    }
    fn dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let presentation = Presentation::sample("cloud-upload", self.open, window, cx);
        if !presentation.visible {
            return div().into_any_element();
        }
        let colors = crate::theme::colors(cx);
        let has_finished = self
            .snapshot
            .rows
            .iter()
            .any(|progress| progress.row.stage.terminal());
        let select = ActionButton::labeled(
            "cloud-upload-select",
            crate::tr!("cloud.upload.select_file"),
            36.,
        )
        .icon(Icon::FilePlus2)
        .disabled(self.operation.is_some() || self.picker.is_some())
        .on_click(cx.listener(|this, _, _, cx| this.choose_files(cx)));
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
                        32.,
                    )
                    .icon(Icon::Trash)
                    .disabled(self.operation.is_some() || self.picker.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.submit(Action::ClearFinished, cx))),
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
                    .child(crate::assets::icon(Icon::Info, 16., colors.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(label(crate::tr!("cloud.upload.risk_tip"))),
                    ),
            )
            .child(controls);
        if let Some(error) = self
            .operation_error
            .as_ref()
            .or(self.snapshot.error.as_ref())
        {
            body = body.child(
                div()
                    .text_color(rgb(tokens::ERROR))
                    .child(label(error.clone())),
            );
        }
        if self.snapshot.rows.is_empty() {
            body = body.child(
                div()
                    .py(presentation.unit(48.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(presentation.unit(12.))
                    .text_color(tint(colors.muted, 0.55))
                    .child(crate::assets::icon(Icon::CloudUpload, 36., colors.muted).opacity(0.35))
                    .child(label(crate::tr!("cloud.upload.empty_hint"))),
            );
        } else {
            let count = self.snapshot.rows.len();
            let maximum = (window.viewport_size().height * 0.52).max(px(96.));
            let scale = presentation.scale;
            let row_height = presentation.unit(72.);
            let list_height = (row_height * count).min(maximum);
            body = body.child(
                uniform_list(
                    "cloud-upload-rows",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                div().h(row_height).child(this.upload_row(
                                    &this.snapshot.rows[index],
                                    scale,
                                    cx,
                                ))
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .h(list_height)
                .max_h(maximum)
                .min_h_0(),
            );
        }

        let content = presentation
            .frame(crate::tr!("cloud.upload.title"), 440., false, window, cx)
            .child(body);
        let view = cx.entity().downgrade();
        Dialog::new(cx)
            .focus_handle(self.focus.clone())
            .layer(3, true)
            .on_cancel(|_, _, _| true)
            .request_close(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.close(window, cx));
            })
            .backdrop(presentation.backdrop())
            .popup(content)
            .into_any_element()
    }

    fn upload_row(&self, progress: &RowProgress, scale: f32, cx: &mut Context<Self>) -> Div {
        let row = &progress.row;
        let colors = crate::theme::colors(cx);
        let percent = if row.size == 0 {
            0
        } else {
            ((progress.sent as f64 / row.size as f64) * 100.)
                .round()
                .clamp(0., 100.) as u8
        };
        let status = match row.stage {
            Stage::Queued => crate::tr!("cloud.upload.queued").to_string(),
            Stage::Checking => crate::tr!("cloud.upload.checking").to_string(),
            Stage::Uploading => format!("{percent}%"),
            Stage::Finishing => crate::tr!("cloud.upload.finishing").to_string(),
            Stage::Done => crate::tr!("downloads.completed").to_string(),
            Stage::Instant => crate::tr!("cloud.upload.instant").to_string(),
            Stage::Failed => row
                .error
                .as_deref()
                .unwrap_or(crate::tr!("cloud.upload.failed"))
                .to_owned(),
            Stage::Cancelled => crate::tr!("cloud.upload.cancelled").to_string(),
        };
        let status = if row.size > 0 {
            format!("{status} · {}", crate::model::format_bytes(row.size))
        } else {
            status
        };
        let status_color = if row.stage == Stage::Failed {
            tokens::ERROR
        } else if matches!(row.stage, Stage::Done | Stage::Instant) {
            tokens::SUCCESS
        } else {
            colors.muted
        };
        let status_icon = match row.stage {
            Stage::Queued | Stage::Checking => Icon::Music,
            Stage::Uploading | Stage::Finishing => Icon::CloudUpload,
            Stage::Done => Icon::Check,
            Stage::Instant => Icon::Zap,
            Stage::Failed => Icon::SearchX,
            Stage::Cancelled => Icon::Close,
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
        if let Some((id, label, icon, action)) = row_action(row) {
            item = item.child(
                ActionButton::new((id, row.id), label, icon, 28., colors.ink)
                    .glyph(14.)
                    .hover_fill(0.12)
                    .on_click(cx.listener(move |this, _, _, cx| this.submit(action, cx))),
            );
        }
        item
    }
}

impl Render for UploadDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.restore_pending_focus(window, cx);
        div().absolute().child(self.dialog(window, cx))
    }
}

fn row_action(row: &Row) -> Option<(&'static str, &'static str, Icon, Action)> {
    match row.stage {
        Stage::Queued | Stage::Checking | Stage::Uploading | Stage::Finishing => Some((
            "cloud-upload-cancel",
            "assets.remove_from_queue",
            Icon::Close,
            Action::Cancel(row.id),
        )),
        Stage::Failed if row.retryable => Some((
            "cloud-upload-retry",
            "cloud.retry",
            Icon::RotateCcw,
            Action::Retry(row.id),
        )),
        Stage::Done | Stage::Instant | Stage::Failed | Stage::Cancelled => Some((
            "cloud-upload-remove",
            "assets.remove_from_queue",
            Icon::Close,
            Action::Remove(row.id),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{Snapshot, row_action};
    use std::sync::Arc;
    use sumi_app::application::{
        AppError,
        cloud_upload::{Action, Row, RowProgress, Stage},
    };

    #[test]
    fn snapshot_recovery_clears_read_error_even_when_rows_are_unchanged() {
        let rows = vec![RowProgress {
            row: row(Stage::Queued, false),
            sent: 0,
        }];
        let mut snapshot = Snapshot::default();
        assert!(snapshot.apply(Ok(rows.clone())));
        assert!(snapshot.apply(Err(AppError::Busy)));
        assert_eq!(snapshot.rows, rows);
        assert!(snapshot.error.is_some());
        assert!(snapshot.apply(Ok(rows.clone())));
        assert!(snapshot.error.is_none());
        assert!(!snapshot.apply(Ok(rows)));
    }

    fn row(stage: Stage, retryable: bool) -> Row {
        Row {
            id: 7,
            name: Arc::from("song.flac"),
            stage,
            size: 1024,
            error: None,
            retryable,
        }
    }

    #[test]
    fn upload_rows_expose_one_action_for_each_stage() {
        for stage in [
            Stage::Queued,
            Stage::Checking,
            Stage::Uploading,
            Stage::Finishing,
        ] {
            assert!(matches!(
                row_action(&row(stage, false)),
                Some(("cloud-upload-cancel", _, _, Action::Cancel(7)))
            ));
        }
        assert!(matches!(
            row_action(&row(Stage::Failed, true)),
            Some(("cloud-upload-retry", _, _, Action::Retry(7)))
        ));
        for stage in [Stage::Done, Stage::Instant, Stage::Failed, Stage::Cancelled] {
            assert!(matches!(
                row_action(&row(stage, false)),
                Some(("cloud-upload-remove", _, _, Action::Remove(7)))
            ));
        }
    }
}

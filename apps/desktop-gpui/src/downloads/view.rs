use super::*;

use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, tint},
    model::format_bytes,
    typography::label,
};
use gpui_kit::base::Button;
use gpui_kit::prelude::FluentBuilder;
use sumi_app::application::downloads::{Action, DownloadJob, DownloadPage, Status};

const PAGE_SIZE: usize = 200;

struct ProgressCell {
    client: Arc<Client>,
    id: i64,
    received: u64,
    total: u64,
    visible: bool,
    updates: Option<Task<()>>,
}
impl ProgressCell {
    fn activate(&mut self, id: i64, visible: bool, cx: &mut Context<Self>) {
        if self.id != id {
            self.updates = None;
            self.received = 0;
            self.total = 0;
        }
        self.id = id;
        self.visible = visible;
        if !visible {
            self.updates = None;
            return;
        }
        if self.updates.is_some() {
            return;
        }
        let Ok(mut updates) = self.client.services.downloads().subscribe_progress(id) else {
            self.updates = None;
            return;
        };
        let progress = *updates.borrow_and_update();
        self.received = progress.received;
        self.total = progress.total;
        self.updates = Some(cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let progress = *updates.borrow_and_update();
                if this
                    .update(cx, |state, cx| {
                        if state.visible
                            && state.id == progress.job_id
                            && (state.received, state.total) != (progress.received, progress.total)
                        {
                            state.received = progress.received;
                            state.total = progress.total;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}
impl Render for ProgressCell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        div()
            .w(px(128.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(rgb(colors.muted))
            .child(label(if self.total > 0 {
                format!(
                    "{} / {}",
                    format_bytes(self.received),
                    format_bytes(self.total)
                )
            } else {
                crate::tf!("downloads.downloaded", a0 = format_bytes(self.received))
            }))
            .child(
                div()
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .bg(tint(colors.ink, 0.08))
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .w(relative(if self.total == 0 {
                                0.
                            } else {
                                (self.received as f32 / self.total as f32).min(1.)
                            }))
                            .bg(rgb(colors.accent)),
                    ),
            )
    }
}
pub struct DownloadsView {
    client: Arc<Client>,
    active: bool,
    filter: Filter,
    offset: usize,
    page: Option<DownloadPage>,
    error: Option<crate::i18n::Message>,
    fetch: Option<Task<()>>,
    request_generation: u64,
    work: Option<Task<()>>,
    progress: Entity<ProgressCell>,
    pending: Option<i64>,
    clear_pending: bool,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    _state: Subscription,
    _updates: Task<()>,
    visible: bool,
    _visibility: Vec<Subscription>,
}
probe_content!(DownloadsView, |view| (
    view.fetch.is_some(),
    view.error.is_some(),
    view.page.as_ref().is_some_and(|page| !page.jobs.is_empty()),
));
impl DownloadsView {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = super::owner(cx);
        let observer = cx.observe(&state, |_, _, cx| {
            cx.notify();
        });
        let updates = client.updates.subscribe(crate::updates::DOWNLOADS);
        let updates_task = crate::updates::observe(updates, cx, |view, cx| {
            if view.active {
                view.refresh(cx);
            }
        });
        Self {
            visible: crate::visibility::is_visible(window, cx),
            _visibility: crate::visibility::observe(window, cx, |s, visible, cx| {
                s.visible = visible;
                if visible && s.active {
                    s.refresh(cx);
                } else {
                    s.progress.update(cx, |p, cx| p.activate(0, false, cx));
                }
            }),
            progress: cx.new(|_| ProgressCell {
                client: client.clone(),
                id: 0,
                received: 0,
                total: 0,
                visible: false,
                updates: None,
            }),
            client,
            active: false,
            filter: Filter::Pending,
            offset: 0,
            page: None,
            error: None,
            fetch: None,
            request_generation: 0,
            work: None,
            pending: None,
            clear_pending: false,
            focus: cx.focus_handle(),
            restore: None,
            _state: observer,
            _updates: updates_task,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.refresh(cx);
        } else {
            self.progress.update(cx, |s, cx| s.activate(0, false, cx));
        }
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.request_generation = self.request_generation.wrapping_add(1);
        if self.fetch.is_some() {
            return;
        }
        let generation = self.request_generation;
        let app = self.client.services.clone();
        let filter = self.filter;
        let offset = self.offset;
        let work = cx.background_executor().spawn(async move {
            app.downloads()
                .page(filter, offset, PAGE_SIZE)?
                .result()
                .await
        });
        self.fetch = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.fetch = None;
                if s.request_generation != generation || s.offset != offset || s.filter != filter {
                    if s.active {
                        s.refresh(cx);
                    }
                    return;
                }
                match result {
                    Ok(page) => {
                        let id = page
                            .jobs
                            .iter()
                            .find(|j| j.status == Status::Downloading)
                            .map(|j| j.id);
                        s.progress.update(cx, |p, cx| {
                            p.activate(id.unwrap_or(0), s.active && s.visible && id.is_some(), cx)
                        });
                        s.page = Some(page);
                        s.error = None;
                    }
                    Err(error) => s.error = Some(crate::i18n::error(&error)),
                }
                cx.notify();
            });
        }));
    }
    fn action(&mut self, id: i64, action: Action, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { app.downloads().action(id, action)?.result().await });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.work = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                s.refresh(cx);
                cx.notify();
            });
        }));
    }
    fn clear(&mut self, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { app.downloads().clear_completed()?.result().await });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.work = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                s.refresh(cx);
                cx.notify();
            });
        }));
    }
    fn play_all(&mut self, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work =
            cx.background_executor().spawn(async move {
                let mut paths = vec![];
                let mut offset = 0;
                loop {
                    let page = app
                        .downloads()
                        .page(Filter::Done, offset, PAGE_SIZE)?
                        .result()
                        .await?;
                    let count = page.jobs.len();
                    paths.extend(page.jobs.into_iter().filter_map(|job| job.file_path).map(
                        |path| sumi_app::application::queue::QueueSource {
                            path: path.to_string_lossy().into_owned(),
                            source_key: None,
                        },
                    ));
                    offset += count;
                    if count == 0 || offset >= page.total {
                        break;
                    }
                }
                if paths.is_empty() {
                    return Ok(());
                }
                app.queue()
                    .replace_and_play(paths, 0)?
                    .result()
                    .await
                    .map(|_| ())
            });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.work = None;
                if let Err(error) = result {
                    crate::feedback::show(crate::i18n::error(&error), true, cx);
                }
                cx.notify();
            });
        }));
    }
    fn row_details(
        &self,
        job: &DownloadJob,
        quality_label: &str,
        colors: crate::theme::Colors,
    ) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .truncate()
                    .text_size(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label(job.track.title.clone())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .text_size(px(14.))
                    .text_color(rgb(colors.muted))
                    .child(crate::track_row::quality_tag(
                        quality_label.to_owned(),
                        if matches!(
                            job.actual_quality.as_deref().unwrap_or(&job.quality),
                            "lossless" | "hires"
                        ) {
                            tokens::WARNING
                        } else {
                            colors.muted
                        },
                    ))
                    .child(div().truncate().child(label(job.track.artist.clone()))),
            )
            .when_some(job.error.as_ref().or(job.warning.as_ref()), |el, error| {
                el.child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(rgb(if job.error.is_some() {
                            tokens::ERROR
                        } else {
                            tokens::WARNING_INK
                        }))
                        .child(label(crate::i18n::diagnostic(error))),
                )
            })
    }

    fn row_actions(
        &self,
        job: &DownloadJob,
        colors: crate::theme::Colors,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = job.id;
        let action = match job.status {
            Status::Queued | Status::Downloading => {
                Some(("assets.pause", Icon::Pause, Action::Pause))
            }
            Status::Paused => Some(("downloads.resume", Icon::Play, Action::Resume)),
            Status::Failed | Status::Cancelled => {
                Some(("cloud.retry", Icon::Refresh, Action::Retry))
            }
            Status::Done => None,
        };
        let mut actions = Vec::with_capacity(4);
        if let Some((text, icon, action)) = action {
            actions.push(
                ActionButton::new(
                    ("download-action", id as u64),
                    text,
                    icon,
                    28.,
                    colors.muted,
                )
                .disabled(self.work.is_some())
                .on_click(cx.listener(move |s, _, _, cx| s.action(id, action, cx)))
                .into_any_element(),
            );
        }
        if matches!(
            job.status,
            Status::Queued | Status::Downloading | Status::Paused
        ) {
            actions.push(
                ActionButton::new(
                    ("download-cancel", id as u64),
                    "account.cancel",
                    Icon::Close,
                    28.,
                    colors.muted,
                )
                .disabled(self.work.is_some())
                .on_click(cx.listener(move |s, _, _, cx| s.action(id, Action::Cancel, cx)))
                .into_any_element(),
            );
        }
        if job.status == Status::Done {
            let path = job.file_path.clone();
            actions.push(
                ActionButton::new(
                    ("download-folder", id as u64),
                    "assets.open_folder",
                    Icon::FolderOpen,
                    28.,
                    colors.muted,
                )
                .on_click(move |_, _, cx| {
                    if let Some(path) = &path {
                        cx.reveal_path(path);
                    }
                })
                .into_any_element(),
            );
        }
        if matches!(
            job.status,
            Status::Done | Status::Failed | Status::Cancelled
        ) {
            actions.push(
                ActionButton::new(
                    ("download-delete", id as u64),
                    "downloads.delete",
                    Icon::Trash,
                    28.,
                    colors.muted,
                )
                .disabled(self.work.is_some())
                .on_click(cx.listener(move |s, _, window, cx| {
                    s.pending = Some(id);
                    s.restore = window.focused(cx);
                    window.focus(&s.focus, cx);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        actions
    }

    fn empty_state(&self, enabled: bool, len: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        if enabled && len > 0 {
            return None;
        }
        let failed = enabled && self.error.is_some();
        let content = if !enabled {
            div().child(crate::tr!(
                "downloads.downloads_are_disabled_enable_them_in_settings"
            ))
        } else if let Some(error) = self.error.clone() {
            div().child(label(error)).child(
                ActionButton::labeled("download-retry-page", crate::tr!("cloud.retry"), 32.)
                    .icon(Icon::Refresh)
                    .on_click(cx.listener(|s, _, _, cx| s.refresh(cx))),
            )
        } else {
            div().child(if self.fetch.is_some() {
                crate::tr!("cloud.loading")
            } else if self.filter == Filter::Done {
                crate::tr!("downloads.no_completed_downloads_yet")
            } else {
                crate::tr!("downloads.no_download_tasks")
            })
        };
        Some(crate::surface::state(Some(Icon::Download), content, failed, cx).into_any_element())
    }

    fn tabs(
        &self,
        enabled: bool,
        count: usize,
        completed: bool,
        colors: crate::theme::Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(12.))
            .children(
                [
                    (
                        Filter::Pending,
                        "downloads.queue",
                        crate::tr!("downloads.queue"),
                    ),
                    (
                        Filter::Errors,
                        "downloads.errors",
                        crate::tr!("downloads.errors"),
                    ),
                    (
                        Filter::Done,
                        "downloads.completed",
                        crate::tr!("downloads.completed"),
                    ),
                ]
                .into_iter()
                .map(|(filter, label_key, text)| {
                    Button::new(ElementId::from((
                        ElementId::Name("download-filter".into()),
                        label_key,
                    )))
                    .accessibility_label(text)
                    .relative()
                    .h(px(48.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(16.))
                    .text_color(rgb(if self.filter == filter {
                        colors.ink
                    } else {
                        colors.muted
                    }))
                    .child(label(text))
                    .when(self.filter == filter, |el| {
                        el.child(
                            div()
                                .absolute()
                                .bottom(px(3.))
                                .left(relative(0.5))
                                .ml(px(-12.))
                                .w(px(24.))
                                .h(px(3.))
                                .rounded_full()
                                .bg(rgb(colors.ink)),
                        )
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.filter = filter;
                        s.offset = 0;
                        s.refresh(cx);
                        cx.notify();
                    }))
                }),
            )
            .child(div().flex_1())
            .when(enabled && self.filter == Filter::Done, |el| {
                el.child(
                    ActionButton::labeled("download-play-all", crate::tr!("cloud.play_all"), 32.)
                        .icon(Icon::Play)
                        .disabled(self.work.is_some() || count == 0)
                        .on_click(cx.listener(|s, _, _, cx| s.play_all(cx))),
                )
            })
            .when(enabled, |el| {
                el.child(
                    ActionButton::labeled(
                        "download-clear",
                        crate::tr!("downloads.clear_finished"),
                        32.,
                    )
                    .icon(Icon::Trash)
                    .disabled(self.work.is_some() || !completed)
                    .on_click(cx.listener(|s, _, window, cx| {
                        s.clear_pending = true;
                        s.restore = window.focused(cx);
                        window.focus(&s.focus, cx);
                        cx.notify();
                    })),
                )
            })
            .into_any_element()
    }

    fn pagination(&self, count: usize, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .justify_center()
            .gap(px(12.))
            .pb(px(12.))
            .child(
                ActionButton::labeled("download-prev", crate::tr!("downloads.previous"), 30.)
                    .disabled(self.offset == 0)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.offset = s.offset.saturating_sub(PAGE_SIZE);
                        s.refresh(cx);
                    })),
            )
            .child(label(format!(
                "{} / {}",
                self.offset / PAGE_SIZE + 1,
                count.div_ceil(PAGE_SIZE)
            )))
            .child(
                ActionButton::labeled("download-next", crate::tr!("downloads.next"), 30.)
                    .disabled(self.offset + PAGE_SIZE >= count)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.offset += PAGE_SIZE;
                        s.refresh(cx);
                    })),
            )
            .into_any_element()
    }

    fn row(&self, index: usize, job: &DownloadJob, window: &Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let id = job.id;
        let quality = job.actual_quality.as_deref().unwrap_or(&job.quality);
        let quality_label = match quality {
            "standard" => "LQ",
            "higher" => "SQ",
            "exhigh" => "HQ",
            "lossless" => "Lossless",
            "hires" => "Hi-Res",
            other => other,
        };
        let artwork = job
            .track
            .cover_url
            .as_ref()
            .and_then(|url| self.client.covers.get(url, 48., window))
            .map(|image| img(image).size(px(48.)).rounded(px(8.)).into_any_element())
            .unwrap_or_else(|| crate::theme::cover(48., 8.).into_any_element());
        let state = match job.status {
            Status::Queued => crate::tr!("downloads.waiting_to_download"),
            Status::Downloading => crate::tr!("downloads.downloading"),
            Status::Paused => crate::tr!("downloads.paused"),
            Status::Done => crate::tr!("downloads.completed"),
            Status::Failed => crate::tr!("downloads.download_failed"),
            Status::Cancelled => crate::tr!("downloads.canceled"),
        };
        let details = self.row_details(job, quality_label, colors);
        let actions = self.row_actions(job, colors, cx);
        let card = div()
            .id(("download-card", id as u64))
            .when(job.status == Status::Done, |el| {
                let path = job.file_path.clone();
                let client = self.client.clone();
                el.cursor_pointer().on_click(move |event, _, _| {
                    if event.click_count() == 2
                        && let Some(path) = &path
                    {
                        client.send(crate::client::Command::Load {
                            path: path.to_string_lossy().into_owned(),
                            source_key: None,
                        });
                    }
                })
            })
            .h(px(76.))
            .pl(px(12.))
            .pr(px(24.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(12.))
            .border_2()
            .border_color(tint(colors.accent, 0.12))
            .bg(rgb(colors.panel))
            .child(
                div()
                    .w(px(32.))
                    .flex_shrink_0()
                    .text_size(px(14.))
                    .text_color(rgb(colors.muted))
                    .child((index + self.offset + 1).to_string()),
            )
            .child(artwork)
            .child(details)
            .child(if job.status == Status::Downloading {
                self.progress.clone().into_any_element()
            } else {
                div()
                    .w(px(128.))
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .text_color(rgb(colors.muted))
                    .child(state)
                    .into_any_element()
            })
            .child(
                div()
                    .w(px(80.))
                    .flex_shrink_0()
                    .text_center()
                    .text_size(px(13.))
                    .text_color(rgb(colors.muted))
                    .child(if job.received > 0 {
                        format_bytes(job.received)
                    } else {
                        "—".into()
                    }),
            )
            .child(
                div()
                    .w(px(64.))
                    .flex_shrink_0()
                    .text_center()
                    .text_size(px(13.))
                    .text_color(rgb(colors.muted))
                    .child({
                        let duration = job.track.duration_secs.unwrap_or(0.) as u64;
                        format!("{}:{:02}", duration / 60, duration % 60)
                    }),
            )
            .children(actions);
        div().h(px(88.)).px(px(12.)).pb(px(12.)).child(card)
    }
}
impl Render for DownloadsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let enabled = super::enabled(cx);
        let count = self.page.as_ref().map_or(0, |p| p.total);
        let completed = self.page.as_ref().is_some_and(|p| p.completed > 0);
        let len = self.page.as_ref().map_or(0, |p| p.jobs.len());
        let empty_surface = self.empty_state(enabled, len, cx);
        let view = cx.entity().downgrade();
        let tabs = self.tabs(enabled, count, completed, colors, cx);
        let pagination = self.pagination(count, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .pt(px(8.))
            .gap(px(16.))
            .text_color(rgb(colors.ink))
            .child(
                div()
                    .px(px(20.))
                    .flex()
                    .items_baseline()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::BOLD)
                            .child(crate::tr!("assets.downloads")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(13.))
                            .text_color(rgb(colors.muted))
                            .child(crate::assets::icon(Icon::Music, 14., colors.muted))
                            .child(crate::tf!("daily.songs", count = count)),
                    ),
            )
            .when(enabled, |el| el.child(tabs))
            .when(enabled && len > 0, |el| {
                el.child(
                    div()
                        .px(px(26.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_size(px(12.))
                        .text_color(rgb(colors.muted))
                        .child(div().w(px(32.)).child("#"))
                        .child(div().flex_1().child(crate::tr!("downloads.title")))
                        .child(div().w(px(128.)).child(crate::tr!("downloads.status")))
                        .child(
                            div()
                                .w(px(80.))
                                .text_center()
                                .child(crate::tr!("downloads.size")),
                        )
                        .child(
                            div()
                                .w(px(64.))
                                .text_center()
                                .child(crate::tr!("assets.duration")),
                        )
                        .child(
                            div()
                                .w(px(68.))
                                .text_center()
                                .child(crate::tr!("downloads.actions")),
                        ),
                )
            })
            .when_some(
                self.error.clone().filter(|_| enabled && len > 0),
                |el, error| {
                    el.child(
                        ActionButton::labeled("download-retry-page", &error.to_string(), 32.)
                            .icon(Icon::Refresh)
                            .on_click(cx.listener(|s, _, _, cx| s.refresh(cx))),
                    )
                },
            )
            .when_some(empty_surface, |el, state| el.child(state))
            .when(enabled && len > 0, |el| {
                el.child(
                    uniform_list(
                        "download-list",
                        len,
                        cx.processor(|s, range: std::ops::Range<usize>, window, cx| {
                            range
                                .filter_map(|i| {
                                    s.page
                                        .as_ref()
                                        .and_then(|p| p.jobs.get(i))
                                        .map(|job| s.row(i, job, window, cx))
                                })
                                .collect()
                        }),
                    )
                    .flex_1()
                    .min_h_0(),
                )
            })
            .when(enabled && count > PAGE_SIZE, |el| el.child(pagination))
            .child(crate::confirmation::Confirmation::new(
                "download-remove",
                self.pending.is_some() || self.clear_pending,
                if self.clear_pending {
                    crate::tr!("downloads.clear_finished")
                } else {
                    crate::tr!("downloads.delete_download")
                },
                if self.clear_pending {
                    crate::tr!(
                        "downloads.only_the_download_record_will_be_removed_audio_and_lyric_files"
                    )
                } else {
                    crate::tr!(
                        "downloads.also_delete_the_audio_and_lyric_files_created_by_this_download"
                    )
                },
                self.focus.clone(),
                move |confirmed, window, cx| {
                    let _ = view.update(cx, |s, cx| {
                        let id = s.pending.take();
                        let clear = std::mem::take(&mut s.clear_pending);
                        if let Some(focus) = s.restore.take() {
                            window.focus(&focus, cx);
                        }
                        if confirmed {
                            if clear {
                                s.clear(cx);
                            } else if let Some(id) = id {
                                s.action(id, Action::Remove, cx);
                            }
                        }
                        cx.notify();
                    });
                },
            ))
    }
}

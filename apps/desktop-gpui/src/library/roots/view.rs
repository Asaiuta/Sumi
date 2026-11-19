//! Native root-manager surface. Application services own every scan and mutation;
//! this view derives display state from confirmed records and typed tasks only.
use super::RootManager;
use super::data::Action;
use crate::menu::{DropdownMenu, MenuItem};
use crate::{
    assets::icon,
    controls::{ActionButton, tint},
    modal::Presentation,
    typography::label,
};
use gpui_kit::{
    base::{Dialog, Placement},
    *,
};
use lyne_app::application::analysis::library::LibraryScanMode;
use lyne_app::application::analysis::tasks::TaskStatus;

const ROW_HEIGHT: f32 = 76.;
const MAX_LIST_HEIGHT: f32 = 360.;
const ERROR_INK: u32 = 0xef4444;
const WARNING_INK: u32 = 0xf59e0b;

/// Owned projection so row rendering never borrows the snapshot across listeners.
struct Row {
    id: i64,
    name: SharedString,
    path: SharedString,
    status: SharedString,
    detail: SharedString,
    tone: u32,
    scanning: bool,
    cancellable: bool,
}

/// Canonicalized local roots carry the Windows verbatim prefix; it is a storage
/// detail, not part of the path the user recognizes.
fn display_path(source_path: &str) -> &str {
    source_path
        .strip_prefix(r"\\?\")
        .or_else(|| source_path.strip_prefix(r"\??\"))
        .unwrap_or(source_path)
}

fn scanned_at(epoch_secs: Option<u64>) -> Option<String> {
    let seconds = i64::try_from(epoch_secs?).ok()?;
    chrono::DateTime::from_timestamp(seconds, 0)
        .filter(|date| date.timestamp() > 0)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%Y/%-m/%-d %H:%M")
                .to_string()
        })
}

impl RootManager {
    fn rows(&self, cx: &App) -> Vec<Row> {
        let colors = crate::theme::colors(cx);
        self.snapshot
            .roots
            .iter()
            .map(|root| {
                let task = self.snapshot.task(root.root_id);
                let progress = self.snapshot.progress(root.root_id);
                let scanning = self.snapshot.scanning(root);
                let cancellable = self.snapshot.cancellable(root.root_id);
                let (status, tone) = match task {
                    Some(task) if task.status == TaskStatus::Error => ("扫描失败", ERROR_INK),
                    Some(task) if task.status == TaskStatus::Timeout => ("扫描超时", ERROR_INK),
                    Some(task) if task.status == TaskStatus::Queued => (
                        if root.scan_status == "scanning" {
                            "扫描中 · 已排队"
                        } else {
                            "已排队"
                        },
                        colors.accent,
                    ),
                    Some(task) if task.status == TaskStatus::Canceled => (
                        if scanning && cancellable {
                            "扫描中"
                        } else if scanning {
                            "正在取消"
                        } else {
                            "已取消"
                        },
                        WARNING_INK,
                    ),
                    _ if scanning => ("扫描中", colors.accent),
                    _ if root.scan_status == "error" => ("目录不可用或扫描失败", ERROR_INK),
                    _ => ("已就绪", colors.muted),
                };
                let detail = match task {
                    Some(task) if task.status == TaskStatus::Error => {
                        task.error.clone().unwrap_or_default()
                    }
                    Some(task) if task.status == TaskStatus::Queued => {
                        "等待当前扫描完成后执行".to_string()
                    }
                    _ if scanning => progress.map_or_else(
                        || "等待扫描进度".to_string(),
                        |progress| {
                            format!(
                                "已扫描 {} · 已索引 {} · 已移除 {}",
                                progress.scanned_files,
                                progress.indexed_files,
                                progress.removed_files
                            )
                        },
                    ),
                    _ => {
                        let mut detail = format!("{} 首曲目", root.track_count);
                        if let Some(reason) = &progress.and_then(|p| p.partial_reason.clone()) {
                            detail.push_str(" · 部分完成：");
                            detail.push_str(reason);
                        }
                        if let Some(date) = scanned_at(root.last_scan_finished_at_epoch_secs) {
                            detail.push_str(" · ");
                            detail.push_str(&date);
                        }
                        detail
                    }
                };
                Row {
                    id: root.root_id,
                    name: root.display_name.clone().into(),
                    path: if let Some(key) = &root.source_key {
                        format!("WebDAV · {key} · {}", root.source_path).into()
                    } else {
                        display_path(&root.source_path).into()
                    },
                    status: status.into(),
                    detail: detail.into(),
                    tone,
                    scanning,
                    cancellable,
                }
            })
            .collect()
    }

    fn row(&self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let busy = self.busy();
        let id = row.id;
        let path = row.path.clone();
        let info = crate::tooltip::hint(
            (
                ElementId::from(SharedString::from(format!("root-hint-{id}"))),
                "path",
            ),
            div()
                .id(SharedString::from(format!("root-info-{id}")))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().truncate().child(label(row.name.clone())))
                .child(
                    div()
                        .id(SharedString::from(format!("root-path-{id}")))
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(tint(colors.muted, 0.75))
                        .child(label(path.clone())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(rgb(row.tone))
                                .child(label(row.status.clone())),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_color(tint(colors.muted, 0.6))
                                .child(label(row.detail.clone())),
                        ),
                ),
            path,
            Placement::Top,
            window,
            cx,
        );
        let view = cx.entity().downgrade();
        let cancellable = row.cancellable;
        let action = crate::theme::circle(
            SharedString::from(format!("root-more-{id}")),
            "更多",
            32.,
            colors.ink,
        )
        .glyph(16.)
        .disabled(busy)
        .dropdown_menu(move |menu, _, _| {
            let incremental = view.clone();
            let full = view.clone();
            let cancel = view.clone();
            menu.item(MenuItem::new("重新扫描").on_click(move |_, _, cx| {
                let _ = incremental.update(cx, |this, cx| {
                    this.change(Action::Rescan(id, LibraryScanMode::Incremental), cx)
                });
            }))
            .item(MenuItem::new("强制全量扫描").on_click(move |_, _, cx| {
                let _ = full.update(cx, |this, cx| {
                    this.change(Action::Rescan(id, LibraryScanMode::Full), cx)
                });
            }))
            .item(
                MenuItem::new("取消扫描及排队")
                    .disabled(!cancellable)
                    .on_click(move |_, _, cx| {
                        let _ = cancel.update(cx, |this, cx| this.change(Action::Cancel(id), cx));
                    }),
            )
        });
        div()
            .h(px(ROW_HEIGHT))
            .w_full()
            .pb(px(8.))
            .child(
                div()
                    .id(SharedString::from(format!("root-row-{id}")))
                    .h_full()
                    .w_full()
                    .px(px(12.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .bg(tint(colors.ink, 0.04))
                    .hover(|el| el.bg(tint(colors.accent, 0.06)))
                    .child(icon("文件夹", 16., colors.muted))
                    .child(info)
                    .child(action)
                    .child(
                        crate::theme::circle(
                            SharedString::from(format!("root-remove-{id}")),
                            "移除音乐目录",
                            32.,
                            colors.ink,
                        )
                        .glyph(16.)
                        .disabled(busy || row.scanning)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.ask_remove(id, window, cx)),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for RootManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let open = self.open;
        let message = self
            .remove
            .and_then(|id| self.snapshot.roots.iter().find(|root| root.root_id == id))
            .map_or_else(String::new, |root| {
                format!(
                    "确定移除「{}」吗？仅属于此目录的歌曲及其歌单、喜欢、播放队列、历史和分析记录将一并清理。其他目录仍在使用的歌曲会保留。磁盘上的文件不会被删除。",
                    root.display_name
                )
            });
        let removing = self.remove.is_some();
        let remove_owner = cx.entity().downgrade();
        let confirmation = crate::confirmation::Confirmation::new(
            "library-root-remove",
            removing,
            "移除音乐目录",
            message,
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = remove_owner.update(cx, |this, cx| {
                    this.decide_remove(confirmed, window, cx);
                });
            },
        )
        .busy(busy)
        .layer(2, removing);
        let p = Presentation::sample("library-roots", open, window, cx);
        if !p.visible {
            return div().absolute().child(confirmation);
        }
        let colors = crate::theme::colors(cx);
        let rows = self.rows(cx);
        let count = rows.len();
        let mut body = div()
            .px(p.unit(20.))
            .pb(p.unit(20.))
            .flex()
            .flex_col()
            .gap(p.unit(12.))
            .child(
                div()
                    .text_size(p.unit(12.))
                    .text_color(rgb(colors.muted))
                    .child(label(format!("{count} 个音乐目录"))),
            );
        if count == 0 {
            body = body.child(
                div()
                    .h(p.unit(180.))
                    .rounded(p.unit(12.))
                    .bg(rgb(colors.panel))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .text_color(tint(colors.muted, 0.5))
                    .child(icon("文件夹", 44., colors.muted))
                    .child(div().mt(p.unit(16.)).child(label(if busy {
                        "正在读取音乐目录"
                    } else {
                        "尚未添加音乐目录"
                    })))
                    .child(
                        div()
                            .mt(p.unit(4.))
                            .text_size(p.unit(12.))
                            .child(label("添加后会自动扫描其中的音频文件")),
                    ),
            );
        } else {
            let list = uniform_list(
                "library-roots",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    range
                        .map(|index| this.row(&rows[index], window, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .h(p.unit((count as f32 * ROW_HEIGHT).min(MAX_LIST_HEIGHT)));
            body = body.child(
                div()
                    .relative()
                    .min_h_0()
                    .child(list)
                    .child(crate::controls::scrollbar(&self.scroll, colors.ink)),
            );
        }
        body = body.child(
            ActionButton::labeled("root-add", "添加文件夹", "本地目录管理", 36.)
                .w_full()
                .fill(0.12)
                .hover_fill(0.16)
                .scaled(p.scale)
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
        );
        let settings = self.snapshot.settings;
        for (id, title, checked, startup) in [
            (
                "root-startup-scan",
                "启动时扫描本地目录",
                settings.scan_on_startup,
                true,
            ),
            (
                "root-watch-folders",
                "自动监听文件变化",
                settings.watch_folders,
                false,
            ),
        ] {
            let owner = cx.entity().downgrade();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(p.unit(13.))
                    .child(label(title))
                    .child(
                        crate::controls::toggle_scaled(id, title, checked, p.scale, window, cx)
                            .disabled(busy)
                            .on_change(move |value, _, _, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    let mut settings = this.snapshot.settings;
                                    if startup {
                                        settings.scan_on_startup = value;
                                    } else {
                                        settings.watch_folders = value;
                                    }
                                    this.change(Action::Settings(settings), cx);
                                });
                            }),
                    ),
            );
        }
        if let Some(error) = self.error.clone() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(p.unit(8.))
                    .child(div().text_color(rgb(ERROR_INK)).child(label(error)))
                    .child(
                        ActionButton::labeled("root-retry", "重试", "刷新", 32.)
                            .scaled(p.scale)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    ),
            );
        }
        let popup = p
            .frame_with_description(
                "音乐目录管理",
                Some("管理扫描目录与自动同步".into()),
                480.,
                false,
                window,
                cx,
            )
            .child(body);
        let close_owner = cx.entity().downgrade();
        div()
            .absolute()
            .child(
                Dialog::new(cx)
                    .focus_handle(self.focus.clone())
                    .layer(1, !removing)
                    .on_ok(|_, _, _| false)
                    .on_cancel(move |_, _, _| open && !removing)
                    .request_close(move |_, window, cx| {
                        // An admitted scan or removal keeps running; closing only drops
                        // this surface and its read-only subscription.
                        let _ = close_owner.update(cx, |this, cx| this.close(window, cx));
                    })
                    .backdrop(p.backdrop())
                    .popup(popup),
            )
            .child(confirmation)
    }
}

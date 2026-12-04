//! Native root-manager surface. Application services own every scan and mutation;
//! this view derives display state from confirmed records and typed tasks only.
use super::RootManager;
use super::data::Action;
use crate::assets::Icon;
use crate::menu::{Menu, MenuItem};
use crate::theme::tokens;
use crate::{
    assets::icon,
    controls::{ActionButton, tint},
    modal::Presentation,
    typography::label,
};
use gpui_kit::{
    base::Placement,
    *,
};
use sumi_application::app_database::{LibraryRootScanStatus, LibraryRootSourceKind};
use sumi_application::application::analysis::library::LibraryScanMode;
use sumi_application::application::analysis::tasks::TaskStatus;
use sumi_application::cue_sheet::CueTextEncoding;

const ROW_HEIGHT: f32 = 76.;
const MAX_LIST_HEIGHT: f32 = 360.;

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
    local: bool,
    cue_encoding: CueTextEncoding,
}

fn cue_encoding_label(encoding: CueTextEncoding) -> &'static str {
    match encoding {
        CueTextEncoding::Auto => crate::tr!("library.detect_automatically"),
        CueTextEncoding::Utf8 => "UTF-8",
        CueTextEncoding::Utf16Le => "UTF-16 LE",
        CueTextEncoding::Utf16Be => "UTF-16 BE",
        CueTextEncoding::Gb18030 => "GB18030",
        CueTextEncoding::ShiftJis => "Shift-JIS",
    }
}

/// Canonicalized local roots carry the Windows verbatim prefix; it is a storage
/// detail, not part of the path the user recognizes.
fn display_path(source_path: &str) -> String {
    let Some(path) = source_path
        .strip_prefix(r"\\?\")
        .or_else(|| source_path.strip_prefix(r"\??\"))
    else {
        return source_path.to_owned();
    };

    if let Some(share) = path
        .strip_prefix("UNC\\")
        .or_else(|| path.strip_prefix("UNC/"))
    {
        return format!(r"\\{share}");
    }

    path.to_owned()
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
                    Some(task) if task.status == TaskStatus::Error => {
                        (crate::tr!("library.scan_failed"), tokens::ERROR)
                    }
                    Some(task) if task.status == TaskStatus::Timeout => {
                        (crate::tr!("library.scan_timed_out"), tokens::ERROR)
                    }
                    Some(task) if task.status == TaskStatus::Queued => (
                        if root.scan_status == LibraryRootScanStatus::Scanning {
                            crate::tr!("library.scanning_queued")
                        } else {
                            crate::tr!("library.queued")
                        },
                        colors.accent,
                    ),
                    Some(task) if task.status == TaskStatus::Canceled => (
                        if scanning && cancellable {
                            crate::tr!("library.scanning")
                        } else if scanning {
                            crate::tr!("library.cancelling")
                        } else {
                            crate::tr!("downloads.canceled")
                        },
                        tokens::WARNING,
                    ),
                    _ if scanning => (crate::tr!("library.scanning"), colors.accent),
                    _ if root.scan_status == LibraryRootScanStatus::Error => (
                        crate::tr!("library.folder_unavailable_or_scan_failed"),
                        tokens::ERROR,
                    ),
                    _ => (crate::tr!("library.ready"), colors.muted),
                };
                let detail = match task {
                    Some(task) if task.status == TaskStatus::Error => {
                        task.error.clone().unwrap_or_default()
                    }
                    Some(task) if task.status == TaskStatus::Queued => {
                        crate::tr!("library.waiting_for_the_current_scan_to_finish").to_string()
                    }
                    _ if scanning => progress.map_or_else(
                        || crate::tr!("library.waiting_for_scan_progress").to_string(),
                        |progress| {
                            crate::tf!(
                                "library.scanned_indexed_removed",
                                a0 = progress.scanned_files,
                                a1 = progress.indexed_files,
                                a2 = progress.removed_files
                            )
                        },
                    ),
                    _ => {
                        let mut detail = crate::tf!("library.tracks", a0 = root.track_count);
                        if let Some(reason) = &progress.and_then(|p| p.partial_reason.clone()) {
                            detail.push_str(crate::tr!("library.partially_complete"));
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
                    local: root.source_kind == LibraryRootSourceKind::Local,
                    cue_encoding: CueTextEncoding::parse(&root.cue_encoding).unwrap_or_default(),
                }
            })
            .collect()
    }

    fn row(
        &self,
        row: &Row,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let unit = |value| px(value * scale);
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
                .gap(unit(2.))
                .child(div().truncate().child(label(row.name.clone())))
                .child(
                    div()
                        .id(SharedString::from(format!("root-path-{id}")))
                        .truncate()
                        .text_size(unit(12.))
                        .line_height(unit(16.))
                        .text_color(tint(colors.muted, 0.75))
                        .child(label(path.clone())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(unit(6.))
                        .text_size(unit(12.))
                        .line_height(unit(16.))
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
        let local = row.local;
        let cue_encoding = row.cue_encoding;
        let encoding_menu =
            CueTextEncoding::ALL
                .into_iter()
                .fold(Menu::default(), |menu, encoding| {
                    let owner = view.clone();
                    menu.item(MenuItem::new(cue_encoding_label(encoding)).on_click(
                        move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.change(Action::CueEncoding(id, encoding), cx)
                            });
                        },
                    ))
                });
        let encoding_item = MenuItem::new(crate::tf!(
            "library.cue_encoding",
            a0 = cue_encoding_label(cue_encoding)
        ))
        .submenu(encoding_menu);
        let action = crate::theme::circle(
            SharedString::from(format!("root-more-{id}")),
            "assets.more",
            Icon::MoreHorizontal,
            32.,
            colors.ink,
        )
        .glyph(16.)
        .scaled(scale)
        .disabled(busy)
        .dropdown_menu(move |menu, _, _| {
            let incremental = view.clone();
            let full = view.clone();
            let cancel = view.clone();
            let mut menu = menu
                .item(
                    MenuItem::new(crate::tr!("library.rescan")).on_click(move |_, _, cx| {
                        let _ = incremental.update(cx, |this, cx| {
                            this.change(Action::Rescan(id, LibraryScanMode::Incremental), cx)
                        });
                    }),
                )
                .item(
                    MenuItem::new(crate::tr!("library.force_full_scan")).on_click(
                        move |_, _, cx| {
                            let _ = full.update(cx, |this, cx| {
                                this.change(Action::Rescan(id, LibraryScanMode::Full), cx)
                            });
                        },
                    ),
                )
                .item(
                    MenuItem::new(crate::tr!("library.cancel_scan_and_pending_scans"))
                        .disabled(!cancellable)
                        .on_click(move |_, _, cx| {
                            let _ =
                                cancel.update(cx, |this, cx| this.change(Action::Cancel(id), cx));
                        }),
                );
            if local {
                menu = menu.item(encoding_item.clone());
            }
            menu
        });
        div()
            .h(unit(ROW_HEIGHT))
            .w_full()
            .pb(unit(8.))
            .child(
                div()
                    .id(SharedString::from(format!("root-row-{id}")))
                    .h_full()
                    .w_full()
                    .px(unit(12.))
                    .rounded(unit(8.))
                    .flex()
                    .items_center()
                    .gap(unit(12.))
                    .bg(tint(colors.ink, 0.04))
                    .hover(|el| el.bg(tint(colors.accent, 0.06)))
                    .child(icon(Icon::Folder, 16. * scale, colors.muted))
                    .child(info)
                    .child(action)
                    .child(
                        crate::theme::circle(
                            SharedString::from(format!("root-remove-{id}")),
                            "assets.remove_music_folder",
                            Icon::Trash,
                            32.,
                            colors.ink,
                        )
                        .glyph(16.)
                        .scaled(scale)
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
                crate::tf!(
                    "library.remove_tracks_belonging_only_to_this_folder_will_also_be_remov",
                    a0 = root.display_name
                )
            });
        let removing = self.remove.is_some();
        let remove_owner = cx.entity().downgrade();
        let confirmation = crate::confirmation::Confirmation::new(
            "library-root-remove",
            removing,
            crate::tr!("assets.remove_music_folder"),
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
                    .child(label(crate::tf!("library.music_folders", count = count))),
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
                    .child(icon(Icon::Folder, 44. * p.scale, colors.muted))
                    .child(div().mt(p.unit(16.)).child(label(if busy {
                        crate::tr!("library.reading_music_folders")
                    } else {
                        crate::tr!("library.no_music_folders_yet")
                    })))
                    .child(
                        div()
                            .mt(p.unit(4.))
                            .text_size(p.unit(12.))
                            .child(label(crate::tr!("library.audio_files_will_be_scanned_automatically_after_you_add_a_fold"))),
                    ),
            );
        } else {
            let scale = p.scale;
            let list = uniform_list(
                "library-roots",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    range
                        .map(|index| this.row(&rows[index], scale, window, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .h(p.unit((count as f32 * ROW_HEIGHT).min(MAX_LIST_HEIGHT)));
            body = body.child(div().relative().min_h_0().child(list).child(
                crate::controls::scrollbar("library-roots-scrollbar", &self.scroll, colors.ink),
            ));
        }
        body = body.child(
            ActionButton::labeled("root-add", crate::tr!("library.add_folder"), 36.)
                .icon(Icon::FolderPlus)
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
                crate::tr!("library.scan_local_folders_on_startup"),
                settings.scan_on_startup,
                true,
            ),
            (
                "root-watch-folders",
                crate::tr!("library.watch_for_file_changes"),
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
                    .child(div().text_color(rgb(tokens::ERROR)).child(label(error)))
                    .child(
                        ActionButton::labeled("root-retry", crate::tr!("cloud.retry"), 32.)
                            .icon(Icon::Refresh)
                            .scaled(p.scale)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    ),
            );
        }
        let popup = p
            .frame_with_description(
                crate::tr!("library.music_folders_310"),
                Some(crate::tr!("library.manage_scan_folders_and_automatic_syncing").into()),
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
                p.dialog(cx)
                    .focus_handle(self.focus.clone())
                    .layer(1, !removing)
                    .on_ok(|_, _, _| false)
                    .on_cancel(move |_, _, _| open && !removing)
                    .request_close(move |_, window, cx| {
                        // An admitted scan or removal keeps running; closing only drops
                        // this surface and its read-only subscription.
                        let _ = close_owner.update(cx, |this, cx| this.close(window, cx));
                    })
                    .popup(popup),
            )
            .child(confirmation)
    }
}

#[cfg(test)]
mod path_tests {
    use super::display_path;

    #[test]
    fn display_path_removes_verbatim_prefix_and_preserves_unc_root() {
        assert_eq!(display_path(r"\\?\C:\Music"), r"C:\Music");
        assert_eq!(
            display_path(r"\\?\UNC\server\share\Music"),
            r"\\server\share\Music"
        );
        assert_eq!(
            display_path(r"\??\UNC\server\share\Music"),
            r"\\server\share\Music"
        );
        assert_eq!(
            display_path(r"\\server\share\Music"),
            r"\\server\share\Music"
        );
    }
}

use super::*;
use crate::menu::{ContextMenuExt, DropdownMenu, MenuItem};
use crate::{
    assets::icon,
    controls::{ActionButton, tint},
    typography::label,
};
use gpui_kit::{component::Icon, prelude::FluentBuilder};
impl CloudView {
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
        let batch_disabled = self.tracks.is_empty() || self.mutation.is_some();
        div()
            .px(px(20.))
            .pt(px(8.))
            .pb(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .h(px(36.))
                    .mb(px(16.))
                    .flex()
                    .items_end()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::BOLD)
                            .child(label("我的云盘")),
                    )
                    .when(self.user.is_some() && self.count > 0, |el| {
                        el.child(self.summary(cx))
                    }),
            )
            .child(
                div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        ActionButton::labeled("cloud-play", "播放全部", "播放", 36.)
                            .tonal(colors.accent)
                            .round()
                            .glyph(18.)
                            .disabled(
                                self.tracks.is_empty()
                                    || self.loading
                                    || self.more
                                    || self.prepare.is_some(),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.play_all(cx))),
                    )
                    .child(
                        ActionButton::labeled("cloud-upload", "上传", "上传", 36.)
                            .round()
                            .glyph(18.)
                            .disabled(true),
                    )
                    .child(
                        crate::theme::circle("cloud-more", "更多", 36., colors.ink)
                            .glyph(18.)
                            .fill(0.12)
                            .hover_fill(0.18)
                            .disabled(self.user.is_none())
                            .dropdown_menu(move |menu, _, _| {
                                let view = view.clone();
                                let batch = view.clone();
                                menu.item(
                                    MenuItem::new("刷新缓存")
                                        .icon(Icon::empty().path("icons/next/refresh.svg"))
                                        .on_click(move |_, _, cx| {
                                            let _ = view.update(cx, |this, cx| this.refresh(cx));
                                        }),
                                )
                                .item(
                                    MenuItem::new("批量管理")
                                        .disabled(batch_disabled)
                                        .icon(Icon::empty().path("icons/next/list-checks.svg"))
                                        .on_click(move |_, _, cx| {
                                            let _ = batch.update(cx, |this, cx| {
                                                this.selection.enter();
                                                cx.notify();
                                            });
                                        }),
                                )
                            }),
                    )
                    .child(div().flex_1())
                    .child(crate::filter_input::filter_input(
                        "cloud-filter",
                        &self.input,
                        false,
                        window,
                        cx,
                    )),
            )
    }
    fn summary(&self, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        div()
            .mb(px(3.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(tint(colors.muted, 0.5))
            .child(icon("我的云盘", 14., colors.muted).opacity(0.5))
            .child(label(format!("共 {} 首", self.count)))
            .when(self.capacity > 0, |el| {
                el.child(
                    svg()
                        .path("icons/next/hard-drive.svg")
                        .size(px(14.))
                        .ml(px(12.))
                        .mr(px(4.))
                        .text_color(tint(colors.muted, 0.5)),
                )
                .child(
                    div()
                        .w(px(80.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(tint(colors.ink, 0.1))
                        .child(
                            div()
                                .w(relative(
                                    (self.used as f32 / self.capacity as f32).clamp(0., 1.),
                                ))
                                .h_full()
                                .rounded_full()
                                .bg(rgb(colors.accent)),
                        ),
                )
                .child(div().ml(px(4.)).text_size(px(12.)).child(format!(
                    "{} / {}",
                    format_bytes(self.used),
                    format_bytes(self.capacity)
                )))
            })
    }
    fn empty(&self, cx: &mut Context<Self>) -> Div {
        if self.user.is_some() && !self.loading && self.error.is_none() && !self.query.is_empty() {
            return crate::surface::no_matching_songs(cx);
        }
        let colors = crate::theme::colors(cx);
        let message = self.error.clone().unwrap_or_else(|| {
            if self.user.is_none() {
                "登录后才能查看云盘歌曲"
            } else if self.loading {
                "正在加载"
            } else {
                "云盘还是空的"
            }
            .into()
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_color(tint(colors.muted, 0.5))
                    .child(
                        icon("我的云盘", 48., colors.muted)
                            .opacity(0.15)
                            .mb(px(12.)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .child(label(message)),
                    )
                    .when(self.error.is_some(), |el| {
                        el.child(
                            ActionButton::labeled("cloud-retry", "重试", "刷新", 32.)
                                .mt(px(12.))
                                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                        )
                    }),
            )
    }
}

fn format_bytes(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}
impl Render for CloudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .child(self.picker.clone())
            .child(self.deletion_dialog(cx))
            .child(self.match_dialog(window, cx));
        if self.visible.is_empty() {
            return page.child(self.empty(cx));
        }
        let count = self.visible.len();
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        page.child(if self.selection.active {
            self.batch_toolbar(window, cx)
        } else {
            crate::track_row::heading(true, false, cx)
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(div().size_full().pr(px(6.)).child(self.scroll.render(
                    "cloud-list",
                    cx,
                    move |this, row, window, cx| {
                        if row == count {
                            return crate::paged_list::footer(
                                if this.loading {
                                    "正在加载"
                                } else if this.error.is_some() {
                                    "加载失败，点击重试"
                                } else {
                                    if this.more {
                                        "继续加载"
                                    } else {
                                        "没有更多了 ~"
                                    }
                                },
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                            .into_any_element();
                        }
                        let song = this.client.playback.lock().ok().and_then(|p| p.track_id);
                        if this.selection.active {
                            let selected = this.selected(&this.tracks[this.visible[row]]);
                            let toggle =
                                cx.listener(move |this, _, _, cx| this.toggle_row(row, cx));
                            return crate::online_track::presentation(
                                &this.tracks[this.visible[row]],
                                row,
                                song,
                                &this.client,
                                crate::online_track::PresentationOptions {
                                    show_album: true,
                                    metadata_links: false,
                                },
                                window,
                                cx,
                            )
                            .render_selection(Some(selected), window, cx, toggle)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(row, cx)))
                            .into_any_element();
                        }
                        let id = this.tracks[this.visible[row]].id.track();
                        let revision = this.account_revision;
                        let view = cx.entity().downgrade();
                        crate::online_track::row(
                            &this.tracks[this.visible[row]],
                            row,
                            true,
                            song,
                            &this.client,
                            window,
                            cx,
                        )
                        .context_menu(move |menu, _, cx| {
                            let busy = view
                                .read_with(cx, |this, _| {
                                    this.mutation.is_some() || this.matching.is_some()
                                })
                                .unwrap_or(true);
                            let view = view.clone();
                            menu.item(
                                MenuItem::new("匹配歌曲")
                                    .disabled(busy || id.is_none())
                                    .on_click(move |_, window, cx| {
                                        if let Some(id) = id {
                                            let _ = view.update(cx, |this, cx| {
                                                if this.account.read(cx).revision() == revision {
                                                    this.open_match(id, window, cx);
                                                }
                                            });
                                        }
                                    }),
                            )
                        })
                        .into_any_element()
                    },
                )))
                .child(
                    div().absolute().inset_0().child(
                        crate::controls::scrollbar(
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        )
                        .viewport_from_layout(),
                    ),
                ),
        )
    }
}

use super::RecentView;
use crate::menu::{DropdownMenu, MenuItem};
use crate::{assets::icon, controls::tint, theme::*, track_row::TrackRow};
use gpui_kit::{base::Button, component::Icon, prelude::FluentBuilder, *};

impl RecentView {
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let count = self.tracks.len();
        let view = cx.entity().downgrade();
        let disabled = count == 0 || self.loading;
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
                    .items_start()
                    .gap(px(16.))
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::BOLD)
                            .child("播放历史"),
                    )
                    .when(count > 0, |el| {
                        el.child(
                            div()
                                .mt(px(13.))
                                .line_height(px(20.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                                .child(
                                    icon("曲目数量", 14., crate::theme::colors(cx).muted)
                                        .opacity(0.5),
                                )
                                .child(format!("共 {count} 首")),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        Button::new("recent-play-all")
                            .disabled(disabled || self.prepare.is_some())
                            .h(px(36.))
                            .px(px(14.))
                            .rounded_full()
                            .bg(tint(crate::theme::colors(cx).accent, 0.16))
                            .text_color(rgb(crate::theme::colors(cx).accent))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .when(disabled || self.prepare.is_some(), |el| el.opacity(0.5))
                            .hover(|el| el.bg(tint(crate::theme::colors(cx).accent, 0.22)))
                            .child(icon("播放", 18., crate::theme::colors(cx).accent))
                            .child("播放全部")
                            .on_click(cx.listener(|this, _, _, cx| this.play(0, cx))),
                    )
                    .child(
                        circle("recent-more", "更多", 36., crate::theme::colors(cx).ink)
                            .disabled(disabled)
                            .glyph(18.)
                            .fill(0.12)
                            .hover_fill(0.18)
                            .dropdown_menu(move |menu, _, _| {
                                let view = view.clone();
                                menu.item(
                                    MenuItem::new("清空历史")
                                        .icon(Icon::empty().path("icons/next/trash.svg"))
                                        .on_click(move |_, window, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                this.restore_focus = window.focused(cx);
                                                this.confirm = true;
                                                window.focus(&this.confirm_focus, cx);
                                                cx.notify();
                                            });
                                        }),
                                )
                            }),
                    )
                    .child(div().flex_1())
                    .child(crate::filter_input::filter_input(
                        "recent-filter",
                        &self.input,
                        false,
                        window,
                        cx,
                    )),
            )
    }
    fn row(&self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.visible.get(row).and_then(|&i| self.tracks.get(i)) else {
            return crate::paged_list::footer("没有更多了 ~", cx).into_any_element();
        };
        let artwork = track
            .artwork_key()
            .and_then(|key| {
                self.client
                    .covers
                    .get(key, crate::track_row::cover_edge(cx), window)
            })
            .map(|image| {
                img(image)
                    .size(px(crate::track_row::cover_edge(cx)))
                    .rounded(px(8.))
                    .into_any_element()
            })
            .unwrap_or_else(|| cover(crate::track_row::cover_edge(cx), 8.).into_any_element());
        let play = cx.listener(move |this, _, _, cx| this.play(row, cx));
        TrackRow {
            like: crate::likes::for_track(
                ("recent-like", track.id),
                &self.client,
                track
                    .track_id
                    .map(crate::selection::TrackRef::Online)
                    .or_else(|| {
                        track
                            .media_id
                            .clone()
                            .map(crate::selection::TrackRef::Local)
                    }),
                28.,
                20.,
                crate::theme::colors(cx).accent,
            )
            .into_any_element(),
            id: ("recent-track", track.id).into(),
            number: row + 1,
            current: track.current(&self.playback),
            title: crate::typography::label(track.title().to_owned()).into_any_element(),
            subtitle: div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_w_0()
                .when_some(track.quality, |el, quality| {
                    el.child(crate::track_row::quality_tag(
                        quality,
                        crate::theme::colors(cx).muted,
                    ))
                })
                .child(div().truncate().child(crate::typography::label(
                    track.artist.clone().unwrap_or_else(|| "未知歌手".into()),
                )))
                .into_any_element(),
            album: Some(
                div()
                    .truncate()
                    .child(crate::typography::label(
                        track.album.clone().unwrap_or_else(|| "未知专辑".into()),
                    ))
                    .into_any_element(),
            ),
            artwork,
            duration: crate::model::timestamp(track.duration_secs.unwrap_or_default()),
            size: None,
        }
        .render(window, cx, play)
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if event.click_count() == 2 {
                this.play(row, cx);
            }
        }))
        .into_any_element()
    }
}

impl Render for RecentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::RECENT);
        self.scroll
            .sync(self.visible.len(), 1, px(crate::track_row::row_height(cx)));
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    div()
                        .px(px(20.))
                        .py(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(rgb(0xef4444))
                        .child(div().flex_1().child(error))
                        .child(
                            circle("recent-retry", "刷新", 32., crate::theme::colors(cx).ink)
                                .glyph(16.)
                                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                        ),
                )
            })
            .when(!self.visible.is_empty(), |el| {
                el.child(crate::track_row::heading(true, false, cx)).child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .pr(px(6.))
                        .child(
                            self.scroll
                                .render("recent-tracks", cx, |this, row, window, cx| {
                                    this.row(row, window, cx)
                                }),
                        )
                        .child(crate::controls::scrollbar(
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        ))
                        .when_some(self.current_row, |el, row| {
                            el.child(
                                div().absolute().right(px(26.)).bottom(px(20.)).child(
                                    circle(
                                        "recent-locate",
                                        "定位当前",
                                        40.,
                                        crate::theme::colors(cx).accent,
                                    )
                                    .glyph(20.)
                                    .bg(rgb(crate::theme::colors(cx).panel))
                                    .border_1()
                                    .border_color(tint(crate::theme::colors(cx).accent, 0.3))
                                    .shadow_lg()
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.scroll
                                                .handle
                                                .scroll_to_item(row, ScrollStrategy::Center);
                                            cx.notify();
                                        },
                                    )),
                                ),
                            )
                        }),
                )
            })
            .when(!self.tracks.is_empty() && self.visible.is_empty(), |el| {
                el.child(crate::surface::no_matching_songs(cx))
            })
            .when(self.tracks.is_empty(), |el| {
                el.child(
                    div().flex_1().flex().items_center().justify_center().child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                            .child(
                                icon("播放历史", 48., crate::theme::colors(cx).muted)
                                    .opacity(0.15)
                                    .mb(px(12.)),
                            )
                            .child(if self.loading {
                                "加载中…"
                            } else {
                                "还没有播放记录，先去随便听点什么吧"
                            }),
                    ),
                )
            })
            .map(|el| {
                let view = cx.entity().downgrade();
                el.child(crate::confirmation::Confirmation::new(
                    "history-clear",
                    self.confirm,
                    "清空播放历史",
                    "确认清空全部播放历史吗？此操作不可撤销！",
                    self.confirm_focus.clone(),
                    move |confirmed, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.confirm = false;
                            if let Some(focus) = this.restore_focus.take() {
                                window.focus(&focus, cx);
                            }
                            if confirmed {
                                this.clear_pending = true;
                                this.pump(cx);
                            }
                            cx.notify();
                        });
                    },
                ))
            })
    }
}

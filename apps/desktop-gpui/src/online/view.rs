use super::*;
use crate::menu::{DropdownMenu, MenuItem};
use crate::{
    controls::{ActionButton, standard, tint},
    theme::*,
};
use gpui_kit::{
    base::{Button, Dialog, motion},
    prelude::FluentBuilder,
};

impl OnlineView {
    fn actions(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let disabled = self.visible.is_empty()
            || self.route.is_some_and(|r| r.albums)
            || self.preparing
            || self
                .route
                .is_some_and(|r| r.kind == CollectionKind::Playlist)
                && self.more();
        let view = cx.entity().downgrade();
        div()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                ActionButton::labeled(
                    "online-play-all",
                    if self.preparing {
                        "准备播放…"
                    } else {
                        "播放全部"
                    },
                    "播放",
                    36.,
                )
                .tonal(crate::theme::colors(cx).accent)
                .round()
                .glyph(18.)
                .disabled(disabled)
                .on_click(cx.listener(|this, _, _, cx| this.play_all(false, cx))),
            )
            .child(
                ActionButton::labeled(
                    "online-subscribe",
                    if self
                        .detail
                        .as_ref()
                        .is_some_and(|d| d.subscribed == Some(true))
                    {
                        "取消收藏"
                    } else {
                        "收藏"
                    },
                    "喜欢",
                    36.,
                )
                .round()
                .glyph(18.)
                .disabled(self.subscription.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_subscription(cx))),
            )
            .child(
                circle("online-more", "更多", 36., crate::theme::colors(cx).ink)
                    .glyph(18.)
                    .fill(0.12)
                    .hover_fill(0.18)
                    .dropdown_menu(move |menu, _, _| {
                        let enqueue = view.clone();
                        let reload = view.clone();
                        let copy = view.clone();
                        menu.item(MenuItem::new("加入播放队列").disabled(disabled).on_click(
                            move |_, _, cx| {
                                let _ = enqueue.update(cx, |view, cx| view.play_all(true, cx));
                            },
                        ))
                        .item(MenuItem::new("复制链接").on_click(move |_, _, cx| {
                            let _ = copy.update(cx, |view, cx| {
                                if let Some(route) = view.route {
                                    let kind = match route.kind {
                                        CollectionKind::Album => "album",
                                        CollectionKind::Artist => "artist",
                                        CollectionKind::Playlist => "playlist",
                                    };
                                    cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                        "https://music.163.com/{kind}?id={}",
                                        route.id
                                    )));
                                }
                            });
                        }))
                        .separator()
                        .item(MenuItem::new("刷新").on_click(move |_, _, cx| {
                            let _ = reload.update(cx, |view, cx| view.reload(cx));
                        }))
                    }),
            )
            .child(div().flex_1())
            .child(crate::filter_input::filter_input(
                "online-filter",
                &self.input,
                self.route.is_some_and(|r| r.albums),
                window,
                cx,
            ))
    }
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(detail) = &self.detail else {
            return div();
        };
        let artist = self.route.is_some_and(|r| r.kind == CollectionKind::Artist);
        let mut fields = Vec::new();
        if !artist && !detail.entry.artist.is_empty() {
            fields.push(("艺术家", detail.entry.artist.clone()));
        }
        fields.push(("播放队列", format!("共 {} 首", detail.tracks.len())));
        if artist {
            fields.push(("专辑", format!("共 {} 张专辑", detail.albums.len())));
        }
        let duration = detail.duration;
        if duration > 0. {
            fields.push(("时长", format!("约 {}", crate::model::timestamp(duration))));
        }
        let description = (!artist).then(|| {
            div()
                .id("online-description")
                .flex_shrink_0()
                .line_height(px(20.))
                .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                .truncate()
                .cursor_pointer()
                .child(if detail.description.is_empty() {
                    "还没有描述哦~".to_owned()
                } else {
                    detail.description.clone()
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if this
                        .detail
                        .as_ref()
                        .is_some_and(|d| !d.description.is_empty())
                    {
                        this.restore_focus = window.focused(cx);
                        this.description_open = true;
                        window.focus(&this.description_focus, cx);
                        cx.notify();
                    }
                }))
                .into_any_element()
        });
        let badges = (!artist).then(|| {
            crate::detail_header::badges(
                "在线",
                if self.route.is_some_and(|r| r.kind == CollectionKind::Album) {
                    "专辑"
                } else {
                    "播放队列"
                },
                cx,
            )
            .into_any_element()
        });
        crate::detail_header::DetailHeader {
            title: detail.entry.name.clone(),
            artist,
            image: detail
                .entry
                .cover
                .as_ref()
                .and_then(|url| self.client.covers.get(url, 160., window)),
            collapsed: self.collapsed,
            description,
            metadata: crate::detail_header::metadata(fields, cx).into_any_element(),
            badges,
            actions: self.actions(window, cx).into_any_element(),
        }
        .render(window, cx)
        .when(artist, |el| el.child(self.tabs(window, cx)))
    }
    fn tabs(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let albums = self.route.is_some_and(|r| r.albums);
        let x = motion::transition(
            "online-artist-tab",
            if albums { 90. } else { 18. },
            standard(320),
            window,
            cx,
        );
        div()
            .relative()
            .h(px(44.))
            .flex()
            .gap(px(12.))
            .children(
                [("歌曲", false), ("专辑", true)]
                    .into_iter()
                    .map(|(label, tab)| {
                        Button::new(label)
                            .w(px(60.))
                            .h(px(40.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(16.))
                            .text_color(rgb(if albums == tab {
                                crate::theme::colors(cx).accent
                            } else {
                                crate::theme::colors(cx).muted
                            }))
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(mut route) = this.route {
                                    route.albums = tab;
                                    cx.emit(Navigate(Route::Online(route)));
                                }
                            }))
                    }),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(2.))
                    .left(px(x))
                    .w(px(24.))
                    .h(px(3.))
                    .rounded_full()
                    .bg(rgb(crate::theme::colors(cx).accent)),
            )
    }
    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(detail) = &self.detail else {
            return self.status(cx);
        };
        let albums = self.route.is_some_and(|r| r.albums);
        let album_column = self.route.is_some_and(|r| r.kind != CollectionKind::Album);
        let width = f32::from(window.viewport_size().width)
            - crate::theme::sidebar_width(
                window.viewport_size().width.into(),
                cx.global::<crate::preferences::Preferences>()
                    .collapsed_sidebar,
            )
            - 46.;
        let columns = ((width + 20.) / 160.).floor().max(1.) as usize;
        let edge = (width - (columns - 1) as f32 * 20.) / columns as f32;
        let count = if albums {
            detail.albums.len().div_ceil(columns)
        } else {
            self.visible.len()
        };
        if count == 0 {
            return self.status(cx);
        }
        self.scroll.sync(
            count,
            columns,
            px(if albums {
                edge + 96.
            } else {
                crate::track_row::row_height(cx)
            }),
        );
        let observer = self.scroll.observe(cx, |this, y, cx| {
            let collapsed = this.route.is_some_and(|r| r.albums) || y > px(10.);
            if this.collapsed != collapsed {
                this.collapsed = collapsed;
                cx.notify();
            }
        });
        div()
            .relative()
            .child(observer)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(!albums, |el| {
                el.child(crate::track_row::heading(album_column, false, cx))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .pr(px(6.))
                    .child(
                        self.scroll
                            .render("online-list", cx, move |this, row, window, cx| {
                                if row == count {
                                    if this.more() && !this.loading && this.error.is_none() {
                                        let view = cx.entity().downgrade();
                                        cx.defer(move |cx| {
                                            let _ = view.update(cx, |this, cx| this.load_more(cx));
                                        });
                                    }
                                    return crate::paged_list::footer(
                                        if this.loading {
                                            "加载中…"
                                        } else if this.error.is_some() {
                                            "加载失败，点击重试"
                                        } else if this.more() {
                                            "加载更多"
                                        } else {
                                            "没有更多了 ~"
                                        },
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                                    .into_any_element();
                                }
                                let Some(detail) = &this.detail else {
                                    return div().into_any_element();
                                };
                                if albums {
                                    div()
                                        .w_full()
                                        .h(px(edge + 96.))
                                        .px(px(20.))
                                        .grid()
                                        .grid_cols(columns as u16)
                                        .items_start()
                                        .gap(px(20.))
                                        .children(
                                            detail
                                                .albums
                                                .iter()
                                                .skip(row * columns)
                                                .take(columns)
                                                .map(|entry| {
                                                    let route = DetailRoute::from_entry(entry);
                                                    crate::cover_card::CoverCard {
                                                        id: ("artist-album", entry.key()).into(),
                                                        title: entry.name.clone(),
                                                        subtitle: entry
                                                            .track_count
                                                            .map(|n| format!("共 {n} 首"))
                                                            .unwrap_or_default(),
                                                        image: entry.cover.as_ref().and_then(
                                                            |url| {
                                                                this.client.covers.get(
                                                                    url,
                                                                    edge * 1.1,
                                                                    window,
                                                                )
                                                            },
                                                        ),
                                                        artist: false,
                                                        edge,
                                                    }
                                                    .render(window, cx)
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        if let Some(route) = route {
                                                            cx.emit(Navigate(Route::Online(route)))
                                                        }
                                                    }))
                                                }),
                                        )
                                        .into_any_element()
                                } else {
                                    crate::online_track::row(
                                        &detail.tracks[this.visible[row]],
                                        row,
                                        album_column,
                                        this.current_song,
                                        &this.client,
                                        window,
                                        cx,
                                    )
                                    .into_any_element()
                                }
                            })
                            .h_full(),
                    )
                    .child(crate::controls::scrollbar(
                        &self.scroll.handle,
                        crate::theme::colors(cx).ink,
                    )),
            )
    }
    fn status(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .text_color(tint(crate::theme::colors(cx).muted, 0.6))
            .child(if self.loading {
                "加载中…".to_owned()
            } else if let Some(error) = &self.error {
                error.clone()
            } else {
                "暂无歌曲".into()
            })
            .when(self.error.is_some(), |el| {
                el.child(
                    Button::new("retry-collection")
                        .px(px(14.))
                        .py(px(8.))
                        .rounded_full()
                        .bg(tint(crate::theme::colors(cx).accent, 0.16))
                        .cursor_pointer()
                        .child("重试")
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
            })
    }
    fn description(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.description_open {
            return div().into_any_element();
        }
        let view = cx.entity().downgrade();
        let text = self
            .detail
            .as_ref()
            .map(|d| d.description.clone())
            .unwrap_or_default();
        Dialog::new(cx)
            .focus_handle(self.description_focus.clone())
            .request_close(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.description_open = false;
                    if let Some(focus) = this.restore_focus.take() {
                        window.focus(&focus, cx);
                    }
                    cx.notify();
                });
            })
            .backdrop(div().size_full().bg(tint(0, 0.4)))
            .popup(
                div()
                    .w(px(520.).min(window.viewport_size().width - px(40.)))
                    .rounded(px(12.))
                    .bg(rgb(crate::theme::colors(cx).surface))
                    .shadow_xl()
                    .font(app_font(cx))
                    .text_color(rgb(crate::theme::colors(cx).ink))
                    .p(px(20.))
                    .relative()
                    .occlude()
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .mb(px(12.))
                            .child("简介"),
                    )
                    .child(
                        div()
                            .id("collection-description-text")
                            .max_h(window.viewport_size().height * 0.6)
                            .overflow_y_scroll()
                            .text_size(px(14.))
                            .line_height(px(24.))
                            .child(text),
                    )
                    .child(
                        div().absolute().top(px(12.)).right(px(12.)).child(
                            circle(
                                "close-description",
                                "关闭",
                                28.,
                                crate::theme::colors(cx).ink,
                            )
                            .glyph(16.)
                            .on_click(|_, window, cx| {
                                window
                                    .dispatch_action(Box::new(gpui_kit::base::actions::Cancel), cx)
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}
impl Render for OnlineView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .when_some(self.action_error.clone(), |el, error| {
                el.child(
                    div()
                        .px(px(20.))
                        .py(px(8.))
                        .text_color(rgb(0xef4444))
                        .child(error),
                )
            })
            .child(self.body(window, cx))
            .child(self.description(window, cx))
    }
}

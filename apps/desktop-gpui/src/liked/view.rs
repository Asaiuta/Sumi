use super::*;
use crate::menu::{DropdownMenu, MenuItem};
use crate::{
    assets::icon,
    controls::{ActionButton, standard, tint},
    navigation::{Navigate, Route},
    typography::label,
};
use gpui_kit::{
    base::{Button, motion},
    component::Icon,
    prelude::FluentBuilder,
};

impl LikedView {
    fn tabs(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let left = motion::transition(
            ("liked-tabs", "selection"),
            if self.online { 97. } else { 2. },
            standard(320),
            window,
            cx,
        );
        div()
            .w(px(192.))
            .h(px(36.))
            .flex_shrink_0()
            .relative()
            .flex()
            .items_center()
            .gap(px(4.))
            .p(px(2.))
            .rounded_full()
            .border_1()
            .border_color(tint(colors.ink, 0.15))
            .bg(tint(colors.ink, 0.03))
            .child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(2.))
                    .w(px(91.))
                    .h(px(30.))
                    .rounded_full()
                    .bg(tint(colors.accent, 0.12)),
            )
            .children([("本地", false), ("在线", true)].map(|(text, online)| {
                Button::new(text)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .cursor_pointer()
                    .font_weight(if self.online == online {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(label(text))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.select(online, window, cx)),
                    )
            }))
    }
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let count = if self.online {
            self.remote.len()
        } else {
            self.local.len()
        };
        let view = cx.entity().downgrade();
        let online = self.online;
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
                            .child(label("我喜欢的音乐")),
                    )
                    .when(count > 0, |el| {
                        el.child(
                            div()
                                .mt(px(13.))
                                .line_height(px(20.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(tint(colors.muted, 0.5))
                                .child(icon("曲目数量", 14., colors.muted).opacity(0.5))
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
                        ActionButton::labeled("liked-play", "播放全部", "播放", 36.)
                            .tonal(colors.accent)
                            .round()
                            .glyph(18.)
                            .disabled(self.visible.is_empty() || self.prepare.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.play(0, cx))),
                    )
                    .child(
                        crate::theme::circle("liked-more", "更多", 36., colors.ink)
                            .glyph(18.)
                            .fill(0.12)
                            .hover_fill(0.18)
                            .dropdown_menu(move |menu, _, _| {
                                let view = view.clone();
                                let refresh = view.clone();
                                menu.when(online, |menu| {
                                    menu.item(
                                        MenuItem::new("刷新缓存")
                                            .icon(Icon::empty().path("icons/next/refresh.svg"))
                                            .on_click(move |_, _, cx| {
                                                let _ =
                                                    refresh.update(cx, |this, cx| this.reload(cx));
                                            }),
                                    )
                                })
                                .item(
                                    MenuItem::new("批量管理")
                                        .icon(Icon::empty().path("icons/next/list-checks.svg"))
                                        .on_click(move |_, _, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                if !this.visible.is_empty() {
                                                    this.selection.enter();
                                                    cx.notify();
                                                }
                                            });
                                        }),
                                )
                            }),
                    )
                    .child(div().flex_1())
                    .child(crate::filter_input::filter_input(
                        "liked-filter",
                        &self.input,
                        false,
                        window,
                        cx,
                    ))
                    .child(self.tabs(window, cx)),
            )
    }
    fn local_row(&self, row: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.catalog.library.tracks[self.visible[row]];
        let colors = crate::theme::colors(cx);
        let current = self
            .client
            .playback
            .lock()
            .is_ok_and(|p| p.media_id.as_deref() == Some(t.media_id.as_str()));
        let link = |id: ElementId, text: String, route: Route, cx: &mut Context<Self>| {
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .hover(|el| el.opacity(0.7))
                .child(label(text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.selection.active {
                        this.toggle_row(row, cx);
                    } else {
                        cx.emit(Navigate(route.clone()));
                    }
                }))
        };
        let play = cx.listener(move |this, _, _, cx| {
            if this.selection.active {
                this.toggle_row(row, cx);
            } else {
                this.play(row, cx);
            }
        });
        crate::track_row::TrackRow {
            id: ("liked-track", t.track_key).into(),
            number: row + 1,
            current,
            title: label(t.label().to_owned()).into_any_element(),
            subtitle: div()
                .flex()
                .items_center()
                .gap(px(4.))
                .when_some(t.quality(), |el, q| {
                    el.child(crate::track_row::quality_tag(q, colors.muted))
                })
                .child(link(
                    ("liked-artist", t.track_key).into(),
                    crate::local_catalog::artist(t).into(),
                    Route::Artist(crate::local_catalog::artist(t).into()),
                    cx,
                ))
                .into_any_element(),
            album: Some(
                link(
                    ("liked-album", t.track_key).into(),
                    crate::local_catalog::album(t).into(),
                    Route::Album(crate::local_catalog::album(t).into()),
                    cx,
                )
                .into_any_element(),
            ),
            artwork: crate::cover_image::zoomed(
                self.client
                    .covers
                    .get(&t.media_id, crate::track_row::cover_edge(cx), window),
                false,
                crate::track_row::cover_edge(cx),
                8.,
                1.,
            )
            .into_any_element(),
            like: crate::likes::button(
                ("liked-like", t.track_key),
                &self.client,
                Some(&t.media_id),
                28.,
                20.,
                colors.accent,
            )
            .into_any_element(),
            duration: crate::model::timestamp(t.duration_secs.unwrap_or_default()),
            size: None,
        }
        .render_selection(
            self.selection
                .active
                .then(|| self.selection.contains(&self.row_id(row))),
            window,
            cx,
            play,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if this.selection.active {
                this.toggle_row(row, cx);
            } else if event.click_count() == 2 {
                this.play(row, cx);
            }
        }))
        .into_any_element()
    }
    fn empty(&self, cx: &App) -> Div {
        if !self.query.is_empty()
            && !self.loading
            && self.error.is_none()
            && if self.online {
                self.user.is_some()
            } else {
                self.likes.ready && self.likes.error.is_none()
            }
        {
            return crate::surface::no_matching_songs(cx);
        }
        let colors = crate::theme::colors(cx);
        let message = if let Some(error) =
            self.error
                .as_ref()
                .or(self.likes.error.as_ref().filter(|_| !self.online))
        {
            error.as_str()
        } else if self.online && self.user.is_none() {
            "登录后才能查看在线喜欢的音乐"
        } else if self.loading || (!self.online && !self.likes.ready) {
            "正在加载"
        } else if self.online {
            "还没有喜欢的在线歌曲"
        } else {
            "还没有收藏的本地歌曲，点击歌曲右侧的红心试试"
        };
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
                        svg()
                            .path("icons/next/heart.svg")
                            .size(px(48.))
                            .text_color(tint(colors.muted, 0.15))
                            .mb(px(12.)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .child(label(message.to_owned())),
                    ),
            )
    }
}
impl Render for LikedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.visible.len();
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .child(self.picker.clone())
            .child(self.deletion_dialog(cx));
        if count == 0 || (self.online && self.user.is_none()) {
            return page.child(self.empty(cx));
        }
        page.child(if self.selection.active {
            self.batch_toolbar(window, cx)
        } else {
            crate::track_row::heading(true, false, cx)
        })
        .child(
            div().flex_1().min_h_0().pr(px(6.)).child(
                self.scroll
                    .render("liked-list", cx, move |this, row, window, cx| {
                        if row == count {
                            return crate::paged_list::footer("没有更多了 ~", cx)
                                .into_any_element();
                        }
                        if this.online {
                            let song = this.client.playback.lock().ok().and_then(|p| p.ncm_song_id);
                            if this.selection.active {
                                let selected = this.selection.contains(&this.row_id(row));
                                let toggle =
                                    cx.listener(move |this, _, _, cx| this.toggle_row(row, cx));
                                return crate::online_track::presentation(
                                    &this.remote[this.visible[row]],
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
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.toggle_row(row, cx)),
                                )
                                .into_any_element();
                            }
                            crate::online_track::row(
                                &this.remote[this.visible[row]],
                                row,
                                true,
                                song,
                                &this.client,
                                window,
                                cx,
                            )
                        } else {
                            this.local_row(row, window, cx)
                        }
                    })
                    .h_full(),
            ),
        )
    }
}

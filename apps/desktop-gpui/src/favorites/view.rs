use super::*;
use crate::{
    assets::icon,
    controls::{ActionButton, standard, tint},
    navigation::Route,
    online::data::{CollectionKind, DetailRoute},
    typography::label,
};
use gpui_kit::{
    base::{Button, motion},
    prelude::FluentBuilder,
};

impl FavoritesView {
    fn heading(&self, opacity: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let selected = data::KINDS
            .iter()
            .position(|kind| *kind == self.selected_kind)
            .unwrap_or(0);
        let left = motion::transition(
            "favorites-tab",
            14. + selected as f32 * 64.,
            standard(320),
            window,
            cx,
        );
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
                            .child(label("我的收藏")),
                    )
                    .when(self.user.is_some(), |el| {
                        el.child(
                            div()
                                .mb(px(3.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .opacity(opacity)
                                .text_color(tint(colors.muted, 0.5))
                                .child(icon(self.kind.icon(), 14., colors.muted).opacity(0.5))
                                .child(label(format!(
                                    "共 {} {}",
                                    self.items.len(),
                                    match self.kind {
                                        Kind::Playlist => "个歌单",
                                        Kind::Album => "张专辑",
                                        _ => "位歌手",
                                    }
                                ))),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .h(px(36.))
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .absolute()
                            .left(px(left))
                            .bottom(px(2.))
                            .w(px(24.))
                            .h(px(3.))
                            .rounded_full()
                            .bg(rgb(colors.accent)),
                    )
                    .children(data::KINDS.into_iter().enumerate().map(|(i, kind)| {
                        Button::new(("favorites-tab", i))
                            .w(px(52.))
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(rgb(if kind == self.selected_kind {
                                colors.accent
                            } else {
                                colors.muted
                            }))
                            .child(label(kind.label()))
                            .on_click(cx.listener(move |this, _, _, cx| this.select(kind, cx)))
                    })),
            )
    }
    fn empty(&self, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let alpha = if self.user.is_none() { 0.6 } else { 0.5 };
        let message = self.error.clone().unwrap_or_else(|| {
            if self.user.is_none() {
                "登录后才能查看收藏的内容"
            } else if self.loading {
                "正在加载"
            } else {
                "还没有收藏的内容"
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
                    .text_color(tint(colors.muted, alpha))
                    .child(
                        svg()
                            .path("icons/next/heart.svg")
                            .size(px(48.))
                            .mb(px(12.))
                            .text_color(tint(colors.muted, alpha * 0.3)),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .child(label(message)),
                    )
                    .when(self.error.is_some(), |el| {
                        el.child(
                            ActionButton::labeled("favorites-retry", "重试", "刷新", 32.)
                                .mt(px(12.))
                                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                        )
                    }),
            )
    }
}
impl Render for FavoritesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let leaving = self.selected_kind != self.kind;
        let opacity = motion::transition_with_status(
            "favorites-content",
            if leaving { 0. } else { 1. },
            crate::controls::ease(150),
            window,
            cx,
        );
        if leaving
            && matches!(
                opacity.status,
                motion::MotionStatus::Idle | motion::MotionStatus::Finished
            )
        {
            self.commit_kind(cx);
            window.request_animation_frame();
        }
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(opacity.value, window, cx));
        if self.items.is_empty() {
            return page.child(self.empty(cx).opacity(opacity.value));
        }
        let viewport = f32::from(window.viewport_size().width);
        let collapsed = cx
            .global::<crate::preferences::Preferences>()
            .collapsed_sidebar;
        let width = viewport - crate::theme::sidebar_width(viewport, collapsed) - 46.;
        let artist = self.kind == Kind::Artist;
        let columns = ((width + 20.) / if artist { 140. } else { 160. })
            .floor()
            .max(1.) as usize;
        let edge = (width - (columns - 1) as f32 * 20.) / columns as f32;
        let rows = self.items.len().div_ceil(columns);
        self.scroll
            .sync_padded(rows, columns, px(edge + 96.), px(8.), px(20.));
        page.child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .opacity(opacity.value)
                .child(div().size_full().pr(px(6.)).child(self.scroll.render(
                    "favorites-list",
                    cx,
                    move |this, row, window, cx| {
                        if row == rows {
                            if this.more && !this.loading && this.error.is_none() {
                                let view = cx.entity().downgrade();
                                cx.defer(move |cx| {
                                    let _ = view.update(cx, |this, cx| this.load_more(cx));
                                });
                            }
                            return crate::paged_list::footer(
                                if this.loading {
                                    "正在加载"
                                } else if this.error.is_some() {
                                    "加载失败，点击重试"
                                } else if this.more {
                                    "加载更多"
                                } else {
                                    "没有更多了 ~"
                                },
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                            .into_any_element();
                        }
                        div()
                            .w_full()
                            .h(px(edge + 96.))
                            .px(px(20.))
                            .grid()
                            .grid_cols(columns as u16)
                            .items_start()
                            .gap(px(20.))
                            .children(this.items.iter().skip(row * columns).take(columns).map(
                                |entry| {
                                    let kind = match entry.kind {
                                        Kind::Artist => CollectionKind::Artist,
                                        Kind::Album => CollectionKind::Album,
                                        _ => CollectionKind::Playlist,
                                    };
                                    let route = DetailRoute::new(kind, entry.id);
                                    crate::cover_card::CoverCard {
                                        id: ("favorite-cover", entry.id).into(),
                                        title: entry.name.clone(),
                                        subtitle: if entry.kind == Kind::Playlist {
                                            entry
                                                .track_count
                                                .map(|count| format!("共 {count} 首"))
                                                .unwrap_or_default()
                                        } else {
                                            entry.artist.clone()
                                        },
                                        image: entry.cover.as_ref().and_then(|cover| {
                                            this.client.covers.get(cover, edge * 1.1, window)
                                        }),
                                        artist,
                                        edge,
                                    }
                                    .render(window, cx)
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| cx.emit(Navigate(Route::Online(route))),
                                    ))
                                },
                            ))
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

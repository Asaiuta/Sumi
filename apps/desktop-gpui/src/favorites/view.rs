use super::*;
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, BarTabs, tint},
    navigation::Route,
    online::data::{DetailRoute, collection_key},
    typography::label,
};
use gpui_kit::{base::motion, prelude::FluentBuilder};
use sumi_application::application::{catalog::CollectionKind, ncm::favorites_page::KINDS};

impl FavoritesView {
    fn heading(&self, opacity: f32, cx: &mut Context<Self>) -> Div {
        let colors = crate::theme::colors(cx);
        let view = cx.entity().downgrade();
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
                            .child(label(crate::tr!("assets.favorites"))),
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
                                .child(
                                    icon(crate::ncm::kind_icon(self.kind), 14., colors.muted)
                                        .opacity(0.5),
                                )
                                .child(label(crate::tf!(
                                    "favorites.chinese",
                                    a0 = self.items.len(),
                                    a1 = match self.kind {
                                        Kind::Playlist => crate::tr!("favorites.playlists"),
                                        Kind::Album => crate::tr!("favorites.albums"),
                                        _ => crate::tr!("favorites.artists"),
                                    }
                                ))),
                        )
                    }),
            )
            .child(
                BarTabs::new(
                    "favorites-tabs",
                    KINDS.into_iter().map(crate::ncm::kind_label),
                    KINDS
                        .iter()
                        .position(|kind| *kind == self.selected_kind)
                        .unwrap_or(0),
                )
                .on_change(move |index, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(kind) = KINDS.get(index) {
                            this.select(*kind, cx);
                        }
                    });
                }),
            )
    }
    fn empty(&self, cx: &mut Context<Self>) -> Div {
        let failed = self.error.is_some();
        let message = self.error.clone().unwrap_or_else(|| {
            if self.user.is_none() {
                crate::tr!("favorites.sign_in_to_see_your_favorites")
            } else if self.loading {
                crate::tr!("cloud.loading")
            } else {
                crate::tr!("favorites.no_favorites_yet")
            }
            .into()
        });
        let content = div().child(label(message)).when(failed, |el| {
            el.child(
                ActionButton::labeled("favorites-retry", crate::tr!("cloud.retry"), 32.)
                    .icon(Icon::Refresh)
                    .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
            )
        });
        crate::surface::state(Some(Icon::Heart), content, failed, cx)
    }
}
impl Render for FavoritesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::render_probe::record(crate::render_probe::FAVORITES);
        let leaving = self.selected_kind != self.kind;
        let opacity = motion::transition_with_status(
            "favorites-content",
            if leaving { 0. } else { 1. },
            crate::controls::ease(150),
            window,
            cx,
        );
        let frame_epoch = self.shared_anchors.frame_epoch();
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                canvas(
                    move |_, _, _| {
                        frame_epoch.advance();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(self.heading(opacity.value, cx));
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
        let observer = self.scroll.observe(cx, |this, y, cx| {
            let remaining = this.scroll.handle.max_offset().y - y;
            if this.active
                && this.more
                && !this.loading
                && this.error.is_none()
                && remaining <= px(44.)
            {
                this.load_more(cx);
            }
        });
        page.child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .opacity(opacity.value)
                .child(observer)
                .child(div().size_full().pr(px(6.)).child(self.scroll.render(
                    "favorites-list",
                    cx,
                    move |this, row, window, cx| {
                        if row == rows {
                            return crate::paged_list::footer(
                                if this.loading {
                                    crate::tr!("cloud.loading")
                                } else if this.error.is_some() {
                                    crate::tr!("cloud.could_not_load_click_to_retry")
                                } else if this.more {
                                    crate::tr!("favorites.load_more")
                                } else {
                                    crate::tr!("cloud.no_more")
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
                                |collection| {
                                    let route = DetailRoute::from_collection(collection);
                                    let key =
                                        crate::shared_cover::key_for_catalog_collection(collection);
                                    let anchor = this.shared_anchor(&key);
                                    crate::cover_card::CoverCard {
                                        id: ("favorite-cover", collection_key(collection)).into(),
                                        title: collection.title.clone(),
                                        subtitle: if collection.id.kind()
                                            == CollectionKind::Playlist
                                        {
                                            collection
                                                .track_count
                                                .map(|count| {
                                                    crate::tf!("daily.songs", count = count)
                                                })
                                                .unwrap_or_default()
                                        } else {
                                            collection
                                                .related_artists
                                                .iter()
                                                .map(|artist| artist.name.as_str())
                                                .collect::<Vec<_>>()
                                                .join(" / ")
                                        },
                                        image: collection.artwork_url.as_ref().and_then(|cover| {
                                            if artist {
                                                this.client.covers.get_artist(
                                                    cover,
                                                    edge * 1.1,
                                                    window,
                                                )
                                            } else {
                                                this.client.covers.get(cover, edge * 1.1, window)
                                            }
                                        }),
                                        artist,
                                        edge,
                                    }
                                    .render_shared(anchor, window, cx)
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| {
                                            if let Some(route) = route {
                                                cx.emit(Navigate(Route::ncm_collection(route)))
                                            }
                                        },
                                    ))
                                },
                            ))
                            .into_any_element()
                    },
                )))
                .child(
                    div().absolute().inset_0().child(
                        crate::controls::scrollbar(
                            "favorites-scrollbar",
                            &self.scroll.handle,
                            crate::theme::colors(cx).ink,
                        )
                        .viewport_from_layout(),
                    ),
                ),
        )
    }
}

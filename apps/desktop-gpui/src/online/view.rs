use super::*;
use crate::assets::Icon;
use crate::menu::MenuItem;
use crate::theme::tokens;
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
        let catalog = self.route.as_ref().is_some_and(CollectionRoute::is_catalog);
        let disabled = self.visible.is_empty()
            || self.route.as_ref().is_some_and(CollectionRoute::albums)
            || self.prepare.is_some()
            || !catalog
                && self
                    .route
                    .as_ref()
                    .is_some_and(|r| r.kind() == CollectionKind::Playlist)
                && self.more();
        let view = cx.entity().downgrade();
        let owned = self.owned_playlist().is_some();
        let collection_link = self.route.as_ref().and_then(super::data::collection_url);
        div()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                ActionButton::labeled(
                    "online-play-all",
                    if self.prepare.is_some() {
                        crate::tr!("online.preparing_playback")
                    } else {
                        crate::tr!("cloud.play_all")
                    },
                    36.,
                )
                .icon(Icon::Play)
                .tonal(crate::theme::colors(cx).accent)
                .round()
                .glyph(18.)
                .disabled(disabled)
                .on_click(cx.listener(|this, _, _, cx| this.play_all(false, cx))),
            )
            .when(!catalog, |el| {
                el.child(
                    ActionButton::labeled(
                        "online-subscribe",
                        if self
                            .detail
                            .as_ref()
                            .and_then(|detail| detail.ncm.as_ref())
                            .is_some_and(|ncm| ncm.subscribed == Some(true))
                        {
                            crate::tr!("online.unsubscribe")
                        } else {
                            crate::tr!("online.subscribe")
                        },
                        36.,
                    )
                    .icon(Icon::Heart)
                    .round()
                    .glyph(18.)
                    .disabled(self.subscription.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_subscription(cx))),
                )
            })
            .child(
                circle(
                    "online-more",
                    "assets.more",
                    Icon::MoreHorizontal,
                    36.,
                    crate::theme::colors(cx).ink,
                )
                .glyph(18.)
                .fill(0.12)
                .hover_fill(0.18)
                .dropdown_menu(move |menu, _, _| {
                    let enqueue = view.clone();
                    let reload = view.clone();
                    let batch = view.clone();
                    let rename = view.clone();
                    let delete = view.clone();
                    let mut menu = menu.item(
                        MenuItem::new(crate::tr!("cloud.batch_manage"))
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                let _ = batch.update(cx, |this, cx| {
                                    this.selection.enter();
                                    cx.notify();
                                });
                            }),
                    );
                    if owned {
                        menu = menu
                            .item(
                                MenuItem::new(crate::tr!("online.rename_playlist")).on_click(
                                    move |_, window, cx| {
                                        let _ = rename.update(cx, |this, cx| {
                                            this.open_playlist_editor(
                                                editor::Intent::Rename,
                                                window,
                                                cx,
                                            )
                                        });
                                    },
                                ),
                            )
                            .item(
                                MenuItem::new(crate::tr!("library.delete_playlist")).on_click(
                                    move |_, window, cx| {
                                        let _ = delete.update(cx, |this, cx| {
                                            this.open_playlist_editor(
                                                editor::Intent::Delete,
                                                window,
                                                cx,
                                            )
                                        });
                                    },
                                ),
                            )
                            .separator();
                    }
                    let mut menu = menu.item(
                        MenuItem::new(crate::tr!("library.add_to_play_queue"))
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                let _ = enqueue.update(cx, |view, cx| view.play_all(true, cx));
                            }),
                    );
                    if let Some(url) = collection_link.as_ref() {
                        let url = url.clone();
                        menu = menu.item(MenuItem::new(crate::tr!("online.copy_link")).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                            },
                        ));
                    }
                    menu.separator()
                        .item(MenuItem::new(crate::tr!("assets.refresh")).on_click(
                            move |_, _, cx| {
                                let _ = reload.update(cx, |view, cx| view.reload(cx));
                            },
                        ))
                }),
            )
            .child(div().flex_1())
            .child(crate::filter_input::filter_input(
                "online-filter",
                &self.input,
                self.route.as_ref().is_some_and(CollectionRoute::albums),
                window,
                cx,
            ))
    }
    fn heading(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(detail) = &self.detail else {
            return div();
        };
        let artist = self
            .route
            .as_ref()
            .is_some_and(|route| route.kind() == CollectionKind::Artist);
        let mut fields = Vec::new();
        let artists = detail
            .collection
            .related_artists
            .iter()
            .map(|artist| artist.name.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        if !artist && !artists.is_empty() {
            fields.push((Icon::Mic, artists));
        }
        fields.push((
            Icon::ListMusic,
            crate::tf!(
                "cloud.tracks",
                a0 = detail
                    .collection
                    .track_count
                    .unwrap_or(detail.tracks.len() as u64)
            ),
        ));
        if artist {
            let album_count = self.route.as_ref().and_then(|route| {
                if route.is_catalog() {
                    detail.collection.album_count.or_else(|| {
                        (route.albums()
                            && !detail.has_more(
                                sumi_application::application::catalog::CollectionSection::Albums,
                            ))
                        .then_some(detail.albums.len() as u64)
                    })
                } else {
                    Some(detail.albums.len() as u64)
                }
            });
            if let Some(album_count) = album_count {
                fields.push((Icon::Disc, crate::tf!("library.albums", a0 = album_count)));
            }
        }
        let duration = detail
            .tracks
            .iter()
            .map(|track| track.duration_secs.unwrap_or_default())
            .sum::<f64>();
        if duration > 0. {
            fields.push((
                Icon::Hourglass,
                crate::tf!("library.about", a0 = crate::formatting::timestamp(duration)),
            ));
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
                    crate::tr!("library.no_description_yet").to_owned()
                } else {
                    detail.description.clone()
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    if this
                        .detail
                        .as_ref()
                        .is_some_and(|d| !d.description.is_empty())
                    {
                        this.description_restore.capture(window, cx);
                        this.description_open = true;
                        window.focus(&this.description_focus, cx);
                        cx.notify();
                    }
                }))
                .into_any_element()
        });
        let badges = (!artist).then(|| {
            crate::detail_header::badges(
                Icon::Globe,
                if self
                    .route
                    .as_ref()
                    .is_some_and(|route| route.kind() == CollectionKind::Album)
                {
                    Icon::Disc
                } else {
                    Icon::ListMusic
                },
                cx,
            )
            .into_any_element()
        });
        crate::detail_header::DetailHeader {
            title: detail.collection.title.clone(),
            artist,
            image: detail
                .collection
                .artwork_url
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
        let albums = self.route.as_ref().is_some_and(CollectionRoute::albums);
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
                [
                    (crate::tr!("library.songs"), false),
                    (crate::tr!("account.albums"), true),
                ]
                .into_iter()
                .map(|(label, tab)| {
                    Button::new(("online-artist-tab", usize::from(tab)))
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
                            if let Some(mut route) = this.route.clone() {
                                route.set_albums(tab);
                                cx.emit(Navigate(super::data::navigation_route(route)));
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
        let albums = self.route.as_ref().is_some_and(CollectionRoute::albums);
        let album_column = self
            .route
            .as_ref()
            .is_some_and(|route| route.kind() != CollectionKind::Album);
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
        if albums {
            self.scroll.sync(count, columns, px(edge + 96.));
        } else {
            self.scroll.sync_sections(
                count,
                px(crate::track_row::row_height(cx)),
                &self.album_layout.headers,
            );
        }
        let observer = self.scroll.observe(cx, |this, y, cx| {
            let collapsed = this.route.as_ref().is_some_and(CollectionRoute::albums) || y > px(10.);
            if this.collapsed != collapsed {
                this.collapsed = collapsed;
                cx.notify();
            }
        });
        let current_song = if albums {
            None
        } else {
            self.client.state.snapshot().playback.track_id
        };
        div()
            .relative()
            .child(observer)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(!albums, |el| {
                el.child(if self.selection.active {
                    self.batch_toolbar(window, cx)
                } else {
                    crate::track_row::heading_with(
                        album_column,
                        false,
                        crate::track_sort::trigger(self.sort_scope(), true, Self::filter, cx),
                        cx,
                    )
                })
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
                                            crate::tr!("account.loading")
                                        } else if this.error.is_some() {
                                            crate::tr!("cloud.could_not_load_click_to_retry")
                                        } else if this.more() {
                                            crate::tr!("favorites.load_more")
                                        } else {
                                            crate::tr!("cloud.no_more")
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
                                                    let route = CollectionRoute::from_catalog(
                                                        entry.clone(),
                                                        false,
                                                    );
                                                    crate::cover_card::CoverCard {
                                                        id: (
                                                            "artist-album",
                                                            super::data::collection_key(entry),
                                                        )
                                                            .into(),
                                                        title: entry.title.clone(),
                                                        subtitle: entry
                                                            .track_count
                                                            .map(|n| {
                                                                crate::tf!("online.tracks", n = n)
                                                            })
                                                            .unwrap_or_default(),
                                                        image: entry.artwork_url.as_ref().and_then(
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
                                                        cx.emit(Navigate(
                                                            super::data::navigation_route(
                                                                route.clone(),
                                                            ),
                                                        ))
                                                    }))
                                                }),
                                        )
                                        .into_any_element()
                                } else {
                                    let track =
                                        this.track_row(row, album_column, current_song, window, cx);
                                    this.album_layout.wrap(row, track, cx)
                                }
                            })
                            .h_full(),
                    )
                    .child(crate::controls::scrollbar(
                        "online-scrollbar",
                        &self.scroll.handle,
                        crate::theme::colors(cx).ink,
                    )),
            )
    }
    fn status(&self, cx: &mut Context<Self>) -> Div {
        let failed = self.error.is_some();
        let message = self
            .error
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                if self.loading {
                    crate::tr!("account.loading").to_owned()
                } else {
                    crate::tr!("online.no_songs").to_owned()
                }
            });
        let content = div()
            .child(crate::typography::label(message))
            .when(failed, |el| {
                el.child(
                    ActionButton::labeled("retry-collection", crate::tr!("cloud.retry"), 32.)
                        .icon(Icon::Refresh)
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
            });
        crate::surface::state(Some(Icon::Globe), content, failed, cx)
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
                    this.description_restore.restore_if_owned_by(
                        &this.description_focus,
                        window,
                        cx,
                    );
                    cx.notify();
                });
            })
            .backdrop(div().size_full().bg(tint(tokens::BLACK, 0.4)))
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
                            .child(crate::tr!("online.about")),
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
                                "account.close",
                                Icon::Close,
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
            .child(self.row_actions.clone())
            .child(self.body(window, cx))
            .child(self.description(window, cx))
            .child(self.editor.clone())
    }
}

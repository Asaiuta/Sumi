use super::*;
use crate::menu::ContextMenuExt;
use crate::menu::MenuItem;
use crate::{
    assets::{Icon, icon},
    controls::{ActionButton, standard, tint},
    navigation::{Navigate, Route},
    typography::label,
};
use gpui_kit::{
    base::{Button, motion},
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
            .children(
                [
                    (crate::tr!("assets.local"), false),
                    (crate::tr!("assets.online"), true),
                ]
                .map(|(text, online)| {
                    Button::new(("liked-tab", usize::from(online)))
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
                }),
            )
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
                            .child(label(crate::tr!("assets.liked_songs"))),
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
                                .child(icon(Icon::Music, 14., colors.muted).opacity(0.5))
                                .child(crate::tf!("daily.songs", count = count)),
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
                        ActionButton::labeled("liked-play", crate::tr!("cloud.play_all"), 36.)
                            .icon(Icon::Play)
                            .tonal(colors.accent)
                            .round()
                            .glyph(18.)
                            .disabled(self.visible.is_empty() || self.prepare.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.play(0, cx))),
                    )
                    .child(
                        crate::theme::circle(
                            "liked-more",
                            "assets.more",
                            Icon::MoreHorizontal,
                            36.,
                            colors.ink,
                        )
                        .glyph(18.)
                        .fill(0.12)
                        .hover_fill(0.18)
                        .dropdown_menu(move |menu, _, _| {
                            let view = view.clone();
                            let refresh = view.clone();
                            menu.when(online, |menu| {
                                menu.item(
                                    MenuItem::new(crate::tr!("cloud.refresh_cache"))
                                        .icon(Icon::Refresh)
                                        .on_click(move |_, _, cx| {
                                            let _ = refresh.update(cx, |this, cx| this.reload(cx));
                                        }),
                                )
                            })
                            .item(
                                MenuItem::new(crate::tr!("cloud.batch_manage"))
                                    .icon(Icon::ListChecks)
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
        let menu_catalog = self.catalog.library.clone();
        let index = self.visible[row];
        let actions = self.row_actions.downgrade();
        let client = self.client.clone();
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
        let artist = link(
            ("liked-artist", crate::local_track::element_key(t.track_key)).into(),
            crate::local_catalog::artist(t).into(),
            Route::Artist(crate::local_catalog::artist(t).into()),
            cx,
        )
        .into_any_element();
        let album = Some(
            link(
                ("liked-album", crate::local_track::element_key(t.track_key)).into(),
                crate::local_catalog::album(t).into(),
                Route::Album(crate::local_catalog::album(t).into()),
                cx,
            )
            .into_any_element(),
        );
        crate::local_track::presentation(
            t,
            &self.client,
            crate::local_track::Options {
                id: ("liked-track", crate::local_track::element_key(t.track_key)).into(),
                number: row + 1,
                current,
                size: false,
            },
            artist,
            album,
            window,
            cx,
        )
        .render_selection(
            self.selection.active.then(|| self.row_selected(row)),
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
        .context_menu(move |menu, _, cx| {
            let target = crate::list_actions::Target::local(&menu_catalog.tracks[index]);
            crate::list_actions::menu(menu, target, client.clone(), actions.clone(), cx)
        })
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
        let error_text = self
            .error
            .as_ref()
            .or(self.likes.error.as_ref().filter(|_| !self.online))
            .map(ToString::to_string);
        let message = if let Some(error) = error_text.as_deref() {
            error
        } else if self.online && self.user.is_none() {
            crate::tr!("liked.sign_in_to_view_your_online_liked_songs")
        } else if self.loading || (!self.online && !self.likes.ready) {
            crate::tr!("cloud.loading")
        } else if self.online {
            crate::tr!("liked.no_liked_online_tracks_yet")
        } else {
            crate::tr!("liked.no_liked_local_songs_yet_click_the_heart_next_to_a_song_to_add")
        };
        let failed = error_text.is_some();
        let content = div().child(label(message.to_owned()));
        crate::surface::state(Some(Icon::Heart), content, failed, cx)
    }
}
impl Render for LikedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.visible.len();
        let current_song = (self.online && count > 0)
            .then(|| {
                self.client
                    .playback
                    .lock()
                    .ok()
                    .and_then(|playback| playback.track_id)
            })
            .flatten();
        self.scroll
            .sync(count, 1, px(crate::track_row::row_height(cx)));
        let page = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.heading(window, cx))
            .child(self.row_actions.clone())
            .child(self.picker.clone())
            .child(self.deletion_dialog(cx));
        if count == 0 || (self.online && self.user.is_none()) {
            return page.child(self.empty(cx));
        }
        page.child(if self.selection.active {
            self.batch_toolbar(window, cx)
        } else {
            crate::track_row::heading_with(
                true,
                false,
                crate::track_sort::trigger(self.sort_scope(), self.online, Self::filter, cx),
                cx,
            )
        })
        .child(
            div().flex_1().min_h_0().pr(px(6.)).child(
                self.scroll
                    .render("liked-list", cx, move |this, row, window, cx| {
                        if row == count {
                            return crate::paged_list::footer(crate::tr!("cloud.no_more"), cx)
                                .into_any_element();
                        }
                        if this.online {
                            let id = this.remote[this.visible[row]].id.track();
                            let view = cx.entity().downgrade();
                            let actions = this.row_actions.downgrade();
                            let client = this.client.clone();
                            let activate = cx.listener(move |this, _, _, cx| {
                                if this.selection.active {
                                    this.toggle_row(row, cx);
                                } else if let Some(id) = this.remote[this.visible[row]].id.track() {
                                    this.client.play_online(id);
                                }
                            });
                            let row_element = crate::online_track::presentation(
                                &this.remote[this.visible[row]],
                                row,
                                current_song,
                                &this.client,
                                crate::online_track::PresentationOptions {
                                    show_album: true,
                                    metadata_links: !this.selection.active,
                                },
                                window,
                                cx,
                            )
                            .render_selection(
                                this.selection.active.then(|| this.row_selected(row)),
                                window,
                                cx,
                                activate,
                            );
                            crate::online_track::selection_or_double_click(
                                row_element,
                                cx,
                                |this| this.selection.active,
                                move |this, cx| this.toggle_row(row, cx),
                                move |this, _| {
                                    if let Some(id) = this.remote[this.visible[row]].id.track() {
                                        this.client.play_online(id);
                                    }
                                },
                            )
                            .context_menu(move |menu, _, cx| {
                                let target = view
                                    .read_with(cx, |this, _| {
                                        this.visible
                                            .get(row)
                                            .and_then(|&index| this.remote.get(index))
                                            .filter(|entry| entry.id.track() == id)
                                            .map(crate::list_actions::Target::online)
                                    })
                                    .ok()
                                    .flatten();
                                let Some(target) = target else {
                                    return menu;
                                };
                                crate::list_actions::menu(
                                    menu,
                                    target,
                                    client.clone(),
                                    actions.clone(),
                                    cx,
                                )
                            })
                            .into_any_element()
                        } else {
                            this.local_row(row, window, cx)
                        }
                    })
                    .h_full(),
            ),
        )
    }
}

use super::RecentView;
use crate::menu::ContextMenuExt;
use crate::menu::MenuItem;
use crate::theme::tokens;
use crate::{
    assets::{Icon, icon},
    controls::tint,
    theme::*,
    track_row::TrackRow,
};
use gpui_kit::{base::Button, prelude::FluentBuilder, *};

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
                            .child(crate::tr!("assets.play_history")),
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
                                    icon(Icon::Music, 14., crate::theme::colors(cx).muted)
                                        .opacity(0.5),
                                )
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
                            .child(icon(Icon::Play, 18., crate::theme::colors(cx).accent))
                            .child(crate::tr!("cloud.play_all"))
                            .on_click(cx.listener(|this, _, _, cx| this.play(0, cx))),
                    )
                    .child(
                        circle(
                            "recent-more",
                            "assets.more",
                            Icon::MoreHorizontal,
                            36.,
                            crate::theme::colors(cx).ink,
                        )
                        .disabled(disabled)
                        .glyph(18.)
                        .fill(0.12)
                        .hover_fill(0.18)
                        .dropdown_menu(move |menu, _, _| {
                            let view = view.clone();
                            menu.item(
                                MenuItem::new(crate::tr!("recent.clear_history"))
                                    .icon(Icon::Trash)
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            this.restore_focus.capture(window, cx);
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
            return crate::paged_list::footer(crate::tr!("cloud.no_more"), cx).into_any_element();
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
        let actions = self.row_actions.downgrade();
        let client = self.client.clone();
        let view = cx.entity().downgrade();
        let track_id = track.id;
        let current = track.current(&self.client.state.snapshot().playback);
        let play = cx.listener(move |this, _, _, cx| {
            if let Some(scope) = this.client.row_play_scope(current, cx) {
                this.play_row(row, scope, cx);
            }
        });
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
            current: track.current(&self.snapshot.playback),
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
                .child(
                    div().truncate().child(crate::typography::label(
                        track
                            .artist
                            .clone()
                            .unwrap_or_else(|| crate::tr!("recent.unknown_artist").into()),
                    )),
                )
                .into_any_element(),
            album: Some(
                div()
                    .truncate()
                    .child(crate::typography::label(
                        track
                            .album
                            .clone()
                            .unwrap_or_else(|| crate::tr!("library.unknown_album").into()),
                    ))
                    .into_any_element(),
            ),
            artwork,
            duration: crate::formatting::timestamp(track.duration_secs.unwrap_or_default()),
            size: None,
        }
        .render(window, cx, play)
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if event.click_count() == 2 {
                this.play(row, cx);
            }
        }))
        .context_menu(move |menu, _, cx| {
            let target = view
                .read_with(cx, |this, _| {
                    let track = this
                        .visible
                        .get(row)
                        .and_then(|&i| this.tracks.get(i))
                        .filter(|track| track.id == track_id)?;
                    let (source_path, is_cue_track) = track
                        .source_path
                        .split_once(sumi_application::cue_sheet::VIRTUAL_SOURCE_MARKER)
                        .map_or((track.source_path.as_str(), false), |(path, _)| {
                            (path, true)
                        });
                    let target = crate::list_actions::Target {
                        title: track.title().into(),
                        artist: track.artist.clone().unwrap_or_default(),
                        artwork_key: track.artwork_key().map(str::to_owned),
                        item: track
                            .track_id
                            .map(crate::selection::TrackRef::Online)
                            .or_else(|| {
                                track
                                    .media_id
                                    .clone()
                                    .filter(|id| {
                                        this.client
                                            .state
                                            .snapshot()
                                            .catalog
                                            .collections
                                            .media_indices
                                            .contains_key(id)
                                    })
                                    .map(crate::selection::TrackRef::Local)
                            }),
                        path: std::path::Path::new(source_path)
                            .is_absolute()
                            .then(|| source_path.to_owned()),
                        playlist: None,
                        online: track.track_id.map(|id| {
                            use sumi_application::application::catalog::{
                                CatalogTrack, CollectionReference,
                            };
                            let mut online = CatalogTrack::unresolved(id);
                            online.title = track.title().into();
                            online.artists = track
                                .artist
                                .iter()
                                .map(|name| CollectionReference {
                                    id: None,
                                    name: name.clone(),
                                })
                                .collect();
                            online.album = track.album.as_ref().map(|name| CollectionReference {
                                id: None,
                                name: name.clone(),
                            });
                            online.duration_secs = track.duration_secs;
                            online.artwork_url = track.external_artwork_url.clone();
                            online
                        }),
                        can_edit_metadata: crate::metadata_editor::supports_file(
                            &track.source_path,
                        ),
                        can_delete_file: !is_cue_track,
                    };
                    Some(target)
                })
                .ok()
                .flatten();
            let Some(target) = target else {
                return menu;
            };
            crate::list_actions::menu(menu, target, client.clone(), actions.clone(), cx)
        })
        .into_any_element()
    }
}

impl RecentView {
    fn empty_surface(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.tracks.is_empty() {
            return None;
        }
        let failed = self.error.is_some();
        let content = if let Some(error) = self.error.clone() {
            div().child(crate::typography::label(error)).child(
                crate::controls::ActionButton::labeled(
                    "recent-retry",
                    crate::tr!("cloud.retry"),
                    32.,
                )
                .icon(Icon::Refresh)
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
        } else {
            div().child(if self.loading {
                crate::tr!("account.loading")
            } else {
                crate::tr!("recent.no_playback_history_yet_play_something_to_get_started")
            })
        };
        Some(crate::surface::state(Some(Icon::History), content, failed, cx).into_any_element())
    }

    fn error_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let error = self.error.clone().filter(|_| !self.tracks.is_empty())?;
        Some(
            div()
                .px(px(20.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(rgb(tokens::ERROR))
                .child(div().flex_1().child(error))
                .child(
                    circle(
                        "recent-retry",
                        "assets.refresh",
                        Icon::Refresh,
                        32.,
                        crate::theme::colors(cx).ink,
                    )
                    .glyph(16.)
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
                .into_any_element(),
        )
    }

    fn track_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
                "recent-scrollbar",
                &self.scroll.handle,
                crate::theme::colors(cx).ink,
            ))
            .when_some(self.current_row, |el, row| {
                el.child(
                    div().absolute().right(px(26.)).bottom(px(20.)).child(
                        circle(
                            "recent-locate",
                            "assets.locate_current_track",
                            Icon::Locate,
                            40.,
                            crate::theme::colors(cx).accent,
                        )
                        .glyph(20.)
                        .bg(rgb(crate::theme::colors(cx).panel))
                        .border_1()
                        .border_color(tint(crate::theme::colors(cx).accent, 0.3))
                        .shadow_lg()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.scroll
                                .handle
                                .scroll_to_item(row, ScrollStrategy::Center);
                            cx.notify();
                        })),
                    ),
                )
            })
            .into_any_element()
    }

    fn clear_confirmation(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "history-clear",
            self.confirm,
            crate::tr!("recent.clear_play_history"),
            crate::tr!("recent.clear_all_play_history_this_cannot_be_undone"),
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.confirm = false;
                    this.restore_focus
                        .restore_if_owned_by(&this.confirm_focus, window, cx);
                    if confirmed {
                        this.clear_pending = true;
                        this.pump(cx);
                    }
                    cx.notify();
                });
            },
        )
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
            .child(self.row_actions.clone())
            .when_some(self.error_banner(cx), |el, banner| el.child(banner))
            .when(!self.visible.is_empty(), |el| {
                el.child(crate::track_row::heading_with(
                    true,
                    false,
                    crate::track_sort::trigger("history", true, Self::filter, cx),
                    cx,
                ))
                .child(self.track_list(cx))
            })
            .when(!self.tracks.is_empty() && self.visible.is_empty(), |el| {
                el.child(crate::surface::no_matching_songs(cx))
            })
            .when_some(self.empty_surface(cx), |el, state| el.child(state))
            .child(self.clear_confirmation(cx))
    }
}

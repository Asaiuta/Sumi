//! Shared online track presentation for search and provider detail views.
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    client::Client,
    controls::tint,
    navigation::{Navigate, Route},
    ncm::Entry,
    online::data::{CollectionKind, DetailRoute},
    theme::*,
    track_row::{TrackRow, quality_tag as tag},
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::sync::Arc;
use sumi_app::TrackId;
pub struct PresentationOptions {
    pub show_album: bool,
    pub metadata_links: bool,
}

pub fn selection_or_double_click<T: 'static>(
    row: Stateful<Div>,
    cx: &mut Context<T>,
    is_selecting: impl Fn(&T) -> bool + 'static,
    select: impl Fn(&mut T, &mut Context<T>) + 'static,
    play: impl Fn(&mut T, &mut Context<T>) + 'static,
) -> Stateful<Div> {
    row.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
        if is_selecting(this) {
            select(this, cx);
        } else if event.click_count() == 2 {
            play(this, cx);
        }
    }))
}

pub fn on_double_click<T: 'static>(
    row: Stateful<Div>,
    cx: &mut Context<T>,
    play: impl Fn(&mut T, &mut Context<T>) + 'static,
) -> Stateful<Div> {
    row.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
        if event.click_count() == 2 {
            play(this, cx);
        }
    }))
}

pub fn row<T: EventEmitter<Navigate> + 'static>(
    entry: &Entry,
    index: usize,
    show_album: bool,
    current_song: Option<TrackId>,
    client: &Arc<Client>,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Stateful<Div> {
    let Some(id) = entry.id.track() else {
        return div().id(("online-song", crate::ncm::entry_key(entry)));
    };
    let play_client = client.clone();
    let double_client = client.clone();
    on_double_click(
        presentation(
            entry,
            index,
            current_song,
            client,
            PresentationOptions {
                show_album,
                metadata_links: true,
            },
            window,
            cx,
        )
        .render(window, cx, move |_, _, _| play_client.play_online(id)),
        cx,
        move |_, _| double_client.play_online(id),
    )
}

pub fn presentation<T: EventEmitter<Navigate> + 'static>(
    entry: &Entry,
    index: usize,
    current_song: Option<TrackId>,
    client: &Arc<Client>,
    options: PresentationOptions,
    window: &Window,
    cx: &mut Context<T>,
) -> TrackRow {
    let PresentationOptions {
        show_album,
        metadata_links,
    } = options;
    let key = crate::ncm::entry_key(entry);
    let artwork = entry
        .cover
        .as_ref()
        .and_then(|url| {
            client
                .covers
                .get(url, crate::track_row::cover_edge(cx), window)
        })
        .map(|image| {
            img(image)
                .size(px(crate::track_row::cover_edge(cx)))
                .rounded(px(8.))
                .into_any_element()
        })
        .unwrap_or_else(|| cover(crate::track_row::cover_edge(cx), 8.).into_any_element());
    TrackRow {
        like: entry
            .id
            .track()
            .map(|id| {
                crate::online_likes::button(
                    ("online-like", key),
                    client,
                    id,
                    28.,
                    20.,
                    crate::theme::colors(cx).accent,
                )
                .into_any_element()
            })
            .unwrap_or_else(|| div().into_any_element()),
        id: ElementId::from(("online-song", key)),
        number: index + 1,
        current: current_song.is_some() && current_song == entry.id.track(),
        title: div()
            .flex()
            .items_baseline()
            .gap(px(6.))
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .child(crate::typography::label(entry.name.clone())),
            )
            .when(entry.cloud, |el| {
                el.child(
                    crate::assets::icon(Icon::Cloud, 14., crate::theme::colors(cx).muted)
                        .opacity(0.6)
                        .flex_shrink_0()
                        .self_center(),
                )
            })
            .when(!entry.alias.is_empty(), |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(16.))
                        .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                        .child(crate::typography::label(format!("({})", entry.alias))),
                )
            })
            .into_any_element(),
        subtitle: div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(4.))
            .when_some(entry.quality.as_deref(), |el, quality| {
                el.child(tag(
                    quality.to_owned(),
                    if quality == "HQ" {
                        crate::theme::colors(cx).muted
                    } else {
                        tokens::WARNING
                    },
                ))
            })
            .when(entry.vip, |el| el.child(tag("VIP", tokens::ERROR)))
            .when(
                entry
                    .id
                    .track()
                    .is_some_and(|id| crate::downloads::downloaded(id, cx)),
                |el| {
                    el.child(tag(
                        crate::tr!("online_track.downloaded"),
                        crate::theme::colors(cx).muted,
                    ))
                },
            )
            .when(entry.artists.is_empty(), |el| {
                el.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(crate::typography::label(entry.artist.clone())),
                )
            })
            .children(entry.artists.iter().enumerate().map(|(i, (id, name))| {
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .when(i > 0, |el| el.child(" / "))
                    .child(link(
                        ("track-artist", *id).into(),
                        name.clone(),
                        metadata_links.then(|| DetailRoute::new(CollectionKind::Artist, *id)),
                        cx,
                    ))
            }))
            .into_any_element(),
        album: show_album.then(|| {
            link(
                ("track-album", key).into(),
                entry.album.clone(),
                entry
                    .album_id
                    .filter(|_| metadata_links)
                    .map(|id| DetailRoute::new(CollectionKind::Album, id)),
                cx,
            )
            .into_any_element()
        }),
        artwork,
        duration: crate::model::timestamp(entry.duration),
        size: None,
    }
}

fn link<T: EventEmitter<Navigate> + 'static>(
    id: ElementId,
    text: String,
    route: Option<DetailRoute>,
    cx: &mut Context<T>,
) -> Stateful<Div> {
    div()
        .id(id)
        .min_w_0()
        .truncate()
        .child(crate::typography::label(text))
        .when_some(route, |el, route| {
            el.cursor_pointer()
                .hover(|s| s.opacity(0.7))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(Navigate(Route::Online(route)));
                }))
        })
}

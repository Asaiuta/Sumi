//! Shared online track presentation for search and provider detail views.
use crate::assets::Icon;
use crate::theme::tokens;
use crate::{
    controls::tint,
    navigation::{Navigate, Route},
    online::data::DetailRoute,
    service_adapter::Client,
    theme::*,
    track_row::{TrackRow, quality_tag as tag},
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::sync::Arc;
use sumi_application::{
    TrackId,
    application::catalog::{CatalogCollection, CatalogTrack, CollectionReference, Provider},
};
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

pub fn presentation<T: EventEmitter<Navigate> + 'static>(
    entry: &CatalogTrack,
    index: usize,
    current_song: Option<TrackId>,
    client: &Arc<Client>,
    options: PresentationOptions,
    window: &mut Window,
    cx: &mut Context<T>,
) -> TrackRow {
    let PresentationOptions {
        show_album,
        metadata_links,
    } = options;
    let list_quality = match &entry.ncm {
        Some(facts) => facts.list_quality_label.as_deref().or_else(|| {
            entry
                .quality_label
                .as_deref()
                .filter(|quality| matches!(*quality, "Hi-Res" | "Lossless" | "HQ" | "MQ" | "LQ"))
        }),
        None => entry.quality_label.as_deref(),
    };
    let key = crate::ncm::track_key(entry.id);
    let artwork = entry
        .artwork_url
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
        like: crate::online_likes::button(
            ("online-like", key),
            client,
            entry.id,
            28.,
            20.,
            crate::theme::colors(cx).accent,
        )
        .into_any_element(),
        id: ElementId::from(("online-song", key)),
        number: index + 1,
        current: current_song.is_some() && current_song == Some(entry.id),
        title: div()
            .flex()
            .items_baseline()
            .gap(px(6.))
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .child(crate::typography::label(entry.title.clone())),
            )
            .when(entry.ncm.as_ref().is_some_and(|facts| facts.cloud), |el| {
                el.child(
                    crate::assets::icon(Icon::Cloud, 14., crate::theme::colors(cx).muted)
                        .opacity(0.6)
                        .flex_shrink_0()
                        .self_center(),
                )
            })
            .when(
                entry
                    .ncm
                    .as_ref()
                    .is_some_and(|facts| !facts.alias.is_empty()),
                |el| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(16.))
                            .text_color(tint(crate::theme::colors(cx).muted, 0.6))
                            .child(crate::typography::label(format!(
                                "({})",
                                entry.ncm.as_ref().map_or("", |facts| facts.alias.as_str())
                            ))),
                    )
                },
            )
            .into_any_element(),
        subtitle: div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(4.))
            .when_some(list_quality, |el, quality| {
                el.child(tag(
                    if quality == "MQ" { "SQ" } else { quality }.to_owned(),
                    if matches!(quality, "Hi-Res" | "Lossless") {
                        tokens::WARNING
                    } else {
                        crate::theme::colors(cx).muted
                    },
                ))
            })
            .when(entry.ncm.as_ref().is_some_and(|facts| facts.vip), |el| {
                el.child(tag("VIP", tokens::ERROR))
            })
            .when(crate::downloads::downloaded(entry.id, cx), |el| {
                el.child(tag(
                    crate::tr!("online_track.downloaded"),
                    crate::theme::colors(cx).muted,
                ))
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .children(entry.artists.iter().enumerate().map(|(i, artist)| {
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .when(i > 0, |el| {
                                el.child(div().px(px(2.)).opacity(0.5).child("/"))
                            })
                            .child(link(
                                ("track-artist", i).into(),
                                artist.name.clone(),
                                metadata_links.then(|| reference_route(artist)).flatten(),
                                cx,
                            ))
                    })),
            )
            .into_any_element(),
        album: show_album.then(|| {
            link(
                ("track-album", key).into(),
                entry.album_name().to_owned(),
                entry
                    .album
                    .as_ref()
                    .filter(|_| metadata_links)
                    .and_then(reference_route),
                cx,
            )
            .into_any_element()
        }),
        artwork,
        duration: crate::formatting::timestamp(entry.duration_secs.unwrap_or_default()),
        size: None,
    }
}

fn link<T: EventEmitter<Navigate> + 'static>(
    id: ElementId,
    text: String,
    route: Option<Route>,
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
                    cx.emit(Navigate(route.clone()));
                }))
        })
}

pub(crate) fn subtitle(track: &CatalogTrack) -> String {
    [track.artist_names(), track.album_name().to_owned()]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(crate) fn reference_route(reference: &CollectionReference) -> Option<Route> {
    let id = reference.id.as_ref()?;
    let collection = CatalogCollection {
        id: id.clone(),
        title: reference.name.clone(),
        related_artists: vec![],
        artwork_url: None,
        track_count: None,
        album_count: None,
    };
    if id.provider() == Provider::Ncm {
        return DetailRoute::from_collection(&collection).map(Route::Online);
    }
    Some(Route::CatalogCollection(collection, false))
}

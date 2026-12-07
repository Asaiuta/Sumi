//! Local metadata/artwork construction shared by library and liked lists.
use crate::{
    local_catalog::{Track, TrackPresentation as _},
    service_adapter::Client,
    track_row::TrackRow,
};
use gpui_kit::{prelude::FluentBuilder, *};
pub struct Options {
    pub id: ElementId,
    pub number: usize,
    pub current: bool,
    pub size: bool,
}

/// GPUI's keyed elements use `u64`. Preserve the database ID's bits only at
/// this rendering boundary while all queue and catalog operations keep `i64`.
pub(crate) fn element_key(id: i64) -> u64 {
    id as u64
}
pub fn presentation(
    track: &Track,
    client: &std::sync::Arc<Client>,
    options: Options,
    artist: AnyElement,
    album: Option<AnyElement>,
    window: &mut Window,
    cx: &App,
) -> TrackRow {
    let colors = crate::theme::colors(cx);
    TrackRow {
        id: options.id,
        number: options.number,
        current: options.current,
        title: crate::typography::label(track.label().to_owned()).into_any_element(),
        subtitle: div()
            .flex()
            .items_center()
            .gap(px(4.))
            .when_some(track.quality(), |el, q| {
                el.child(crate::track_row::quality_tag(q, colors.muted))
            })
            .child(artist)
            .into_any_element(),
        album,
        artwork: crate::cover_image::zoomed(
            client
                .covers
                .get(&track.media_id, crate::track_row::cover_edge(cx), window),
            false,
            crate::track_row::cover_edge(cx),
            8.,
            1.,
        )
        .into_any_element(),
        like: crate::likes::button(
            ("local-like", element_key(track.track_key)),
            client,
            Some(&track.media_id),
            28.,
            20.,
            colors.accent,
        )
        .into_any_element(),
        duration: crate::formatting::timestamp(track.duration_secs.unwrap_or_default()),
        size: options.size.then(|| {
            track
                .size_bytes
                .map(crate::formatting::format_bytes)
                .unwrap_or_default()
        }),
    }
}

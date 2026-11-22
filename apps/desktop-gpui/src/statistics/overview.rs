use super::StatisticsView;
use crate::{assets::icon_path, controls::tint, typography::label};
use crate::{
    navigation::{Navigate, Route},
    surface::{card, hover_card},
};
use gpui_kit::{prelude::FluentBuilder, *};

impl StatisticsView {
    pub(super) fn overview(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let collections = self
            .client
            .catalog
            .lock()
            .ok()
            .map(|c| c.collections.clone());
        let duration = self.summary.duration_minutes;
        let bytes = self.library.total_size_bytes as f64;
        let values = [
            (
                self.library.total_count.to_string(),
                "",
                None,
                crate::tr!("library.songs"),
                crate::tr!("assets.library"),
                Some(Route::Library),
            ),
            (
                collections
                    .as_ref()
                    .map_or(0, |c| c.albums.len())
                    .to_string(),
                "",
                None,
                crate::tr!("account.albums"),
                crate::tr!("account.albums"),
                Some(Route::Albums),
            ),
            (
                collections
                    .as_ref()
                    .map_or(0, |c| c.artists.len())
                    .to_string(),
                "",
                None,
                crate::tr!("assets.artists"),
                crate::tr!("account.artists"),
                Some(Route::Artists),
            ),
            (
                (duration / 60).to_string(),
                "h",
                Some((duration % 60).to_string()),
                crate::tr!("assets.total_duration"),
                crate::tr!("assets.total_duration"),
                None,
            ),
            (
                format!(
                    "{:.1}",
                    bytes
                        / if bytes < 1073741824. {
                            1048576.
                        } else {
                            1073741824.
                        }
                ),
                if bytes < 1073741824. { "MB" } else { "GB" },
                None,
                crate::tr!("statistics.total_size"),
                crate::tr!("assets.library_size"),
                None,
            ),
        ];
        let columns = if width >= 1024. {
            5
        } else if width >= 768. {
            3
        } else {
            2
        };
        div()
            .grid()
            .grid_cols(columns)
            .gap(px(20.))
            .children(values.into_iter().enumerate().map(
                |(i, (value, unit, second, title, glyph, route))| {
                    let element = if route.is_some() {
                        hover_card(("stat-overview", i), window, cx).0
                    } else {
                        card(cx).id(("stat-overview", i))
                    };
                    element
                        .relative()
                        .overflow_hidden()
                        .px(px(16.))
                        .py(px(12.))
                        .h(px(78.))
                        .child(
                            div()
                                .absolute()
                                .right(px(-8.))
                                .bottom(px(-12.))
                                .child(
                                    svg()
                                        .path(icon_path(glyph).unwrap_or("icons/next/music.svg"))
                                        .size(px(72.))
                                        .text_color(rgb(crate::theme::colors(cx).accent))
                                        .with_transformation(Transformation::rotate(radians(
                                            -14_f32.to_radians(),
                                        ))),
                                )
                                .opacity(0.2),
                        )
                        .child(
                            div()
                                .relative()
                                .flex()
                                .items_baseline()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(30.))
                                        .line_height(px(30.))
                                        .font_weight(FontWeight::BOLD)
                                        .child(value),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                                        .child(unit),
                                )
                                .when_some(second, |el, value| {
                                    el.child(
                                        div()
                                            .text_size(px(30.))
                                            .line_height(px(30.))
                                            .font_weight(FontWeight::BOLD)
                                            .child(value),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .text_color(tint(crate::theme::colors(cx).muted, 0.7))
                                            .child("m"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .relative()
                                .mt(px(4.))
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(tint(crate::theme::colors(cx).muted, 0.5))
                                .child(label(title)),
                        )
                        .when_some(route, |el, route| {
                            el.on_click(
                                cx.listener(move |_, _, _, cx| cx.emit(Navigate(route.clone()))),
                            )
                        })
                },
            ))
    }
}

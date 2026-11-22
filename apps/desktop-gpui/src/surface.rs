//! Shared SCard surfaces and hover shadows.
use crate::controls::{standard, tint};
use crate::theme::tokens;
use gpui_kit::{base::motion, *};

/// Song-list filtering has the same empty presentation on every destination.
pub fn no_matching_songs(cx: &App) -> Div {
    let muted = crate::theme::colors(cx).muted;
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
                .gap(px(8.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(tint(muted, 0.4))
                .child(crate::assets::icon("assets.no_matching_songs", 32., muted).opacity(0.4))
                .child(crate::typography::label(crate::tr!(
                    "assets.no_matching_songs"
                ))),
        )
}

pub fn no_songs(loading: bool, cx: &App) -> Div {
    let muted = crate::theme::colors(cx).muted;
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
                .gap(px(16.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(tint(muted, 0.2))
                .child(crate::assets::icon("assets.tracks", 48., muted).opacity(0.08))
                .child(if loading {
                    crate::tr!("account.loading")
                } else {
                    crate::tr!("online.no_songs")
                }),
        )
}

pub fn card(cx: &App) -> Div {
    div()
        .min_w_0()
        .rounded(px(12.))
        .border_1()
        .border_color(tint(crate::theme::colors(cx).accent, 0.2))
        .bg(rgb(crate::theme::colors(cx).panel))
}

/// Next's hoverable SCard changes only its shadow. Share its progress with
/// the listening artwork overlay so the card owns exactly one hover listener.
pub fn hover_card(
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> (Stateful<Div>, f32) {
    let id = id.into();
    let hover = window.use_keyed_state((id.clone(), "hover"), cx, |_, _| false);
    let amount = motion::transition(
        (id.clone(), "hover-fill"),
        if *hover.read(cx) { 1. } else { 0. },
        standard(200),
        window,
        cx,
    );
    let element = card(cx)
        .id(id)
        .shadow(vec![
            BoxShadow {
                inset: false,
                color: tint(tokens::BLACK, amount * 0.1),
                offset: point(px(0.), px(4. * amount)),
                blur_radius: px(6. * amount),
                spread_radius: px(-amount),
            },
            BoxShadow {
                inset: false,
                color: tint(tokens::BLACK, amount * 0.1),
                offset: point(px(0.), px(2. * amount)),
                blur_radius: px(4. * amount),
                spread_radius: px(-2. * amount),
            },
        ])
        .relative()
        .cursor_pointer()
        .on_hover(move |value, _, cx| {
            hover.update(cx, |hover, cx| {
                *hover = *value;
                cx.notify()
            })
        });
    (element, amount)
}

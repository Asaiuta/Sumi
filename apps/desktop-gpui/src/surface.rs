//! Shared page states, cards, and hover shadows.
use crate::controls::{standard, tint};
use crate::theme::tokens;
use gpui_kit::{base::motion, prelude::FluentBuilder, *};
use std::{cell::Cell, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ContentState {
    Loading,
    Empty,
    Error,
    Results,
}

impl ContentState {
    pub fn opacity(self, window: &mut Window, cx: &mut App) -> f32 {
        const DURATION: Duration = Duration::from_millis(150);
        let clock = cx.background_executor().now();
        let state = window.use_keyed_state("page-content-fade", cx, |_, _| Cell::new((self, None)));
        let state = state.read(cx);
        if cx.reduce_motion() {
            state.set((self, None));
            return 1.;
        }
        let (previous, mut started) = state.get();
        if previous != self {
            started = Some(clock);
            state.set((self, started));
        }
        let Some(started) = started else {
            return 1.;
        };
        let elapsed = clock.saturating_duration_since(started);
        if elapsed >= DURATION {
            state.set((self, None));
            return 1.;
        }
        window.request_animation_frame();
        motion::Easing::CubicBezier {
            x1: 0.25,
            y1: 0.1,
            x2: 0.25,
            y2: 1.,
        }
        .sample(elapsed.as_secs_f32() / DURATION.as_secs_f32())
    }
}

/// Shared page-state frame. Route views own state selection and content.
pub fn state(icon: Option<crate::assets::Icon>, content: Div, failed: bool, cx: &App) -> Div {
    let muted = crate::theme::colors(cx).muted;
    let color = if failed { tokens::ERROR } else { muted };
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(tint(color, if failed { 1. } else { 0.5 }))
        .when_some(icon, |el, icon| {
            el.child(crate::assets::icon(icon, 48., color).opacity(if failed {
                0.55
            } else {
                0.15
            }))
        })
        .child(
            content
                .w_full()
                .max_w(px(560.))
                .min_w_0()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .text_center(),
        )
}

/// Song-list filtering has the same empty presentation on every destination.
pub fn no_matching_songs(cx: &App) -> Div {
    state(
        Some(crate::assets::Icon::SearchX),
        div().child(crate::typography::label(crate::tr!(
            "assets.no_matching_songs"
        ))),
        false,
        cx,
    )
}

pub fn no_songs(loading: bool, cx: &App) -> Div {
    if loading {
        return self::loading(crate::tr!("account.loading"), cx);
    }
    state(
        Some(crate::assets::Icon::Music),
        div().child(crate::tr!("online.no_songs")),
        false,
        cx,
    )
}

pub fn loading(message: &'static str, cx: &App) -> Div {
    use gpui_component::{Sizable, spinner::Spinner};

    let spinner = Spinner::new()
        .icon(gpui_component::Icon::default().path("icons/next/loading.svg"))
        .with_size(px(36.))
        .color(tint(crate::theme::colors(cx).accent, 0.7))
        .ease(|progress| progress);
    state(
        None,
        div()
            .child(spinner)
            .child(crate::typography::label(message)),
        false,
        cx,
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

pub fn hover_target(hovered: bool, rest: f32, active: f32, selected: Option<f32>) -> f32 {
    selected.unwrap_or(if hovered { active } else { rest })
}

pub fn hover_progress(
    state_id: ElementId,
    transition_id: ElementId,
    values: std::ops::RangeInclusive<f32>,
    selected: Option<f32>,
    milliseconds: u64,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<bool>, f32) {
    let hover = window.use_keyed_state(state_id, cx, |_, _| false);
    let amount = motion::transition(
        transition_id,
        hover_target(*hover.read(cx), *values.start(), *values.end(), selected),
        standard(milliseconds),
        window,
        cx,
    );
    (hover, amount)
}

pub fn set_hover(hover: &Entity<bool>, value: bool, cx: &mut App) {
    hover.update(cx, |hover, cx| {
        *hover = value;
        cx.notify();
    });
}

/// Next's hoverable SCard changes only its shadow. Share its progress with
/// the listening artwork overlay so the card owns exactly one hover listener.
pub fn hover_card(
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> (Stateful<Div>, f32) {
    let id = id.into();
    let (hover, amount) = hover_progress(
        (id.clone(), "hover").into(),
        (id.clone(), "hover-fill").into(),
        0. ..=1.,
        None,
        200,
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
        .on_hover(move |value, _, cx| set_hover(&hover, *value, cx));
    (element, amount)
}

#[cfg(test)]
mod hover_tests {
    use super::hover_target;

    #[test]
    fn selected_value_takes_priority_over_transient_hover() {
        assert_eq!(hover_target(false, 0., 0.05, Some(0.1)), 0.1);
        assert_eq!(hover_target(true, 0., 0.05, Some(0.1)), 0.1);
        assert_eq!(hover_target(true, 0., 0.05, None), 0.05);
        assert_eq!(hover_target(false, 0., 0.05, None), 0.);
    }
}

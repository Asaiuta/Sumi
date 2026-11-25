//! Reference tooltip timing and paint, with GPUI collision-aware positioning.
use crate::controls::tint;
use crate::theme::tokens;
use gpui_kit::{
    base::{
        Placement, Positioner,
        motion::{Easing, Presence, Transition},
    },
    *,
};
use std::time::Duration;

#[derive(Default)]
struct HintState {
    bounds: Bounds<Pixels>,
    visible: bool,
    delay: Option<Task<()>>,
}

pub fn hint<E>(
    id: impl Into<ElementId>,
    trigger: E,
    label: impl Into<SharedString>,
    placement: Placement,
    window: &mut Window,
    cx: &mut App,
) -> E
where
    E: StatefulInteractiveElement + ParentElement,
{
    let label = label.into();
    hint_lazy(id, trigger, move || label.clone(), placement, window, cx)
}

pub fn hint_lazy<E>(
    id: impl Into<ElementId>,
    trigger: E,
    label: impl FnOnce() -> SharedString,
    placement: Placement,
    window: &mut Window,
    cx: &mut App,
) -> E
where
    E: StatefulInteractiveElement + ParentElement,
{
    let id = id.into();
    let state = window.use_keyed_state((id.clone(), "tooltip"), cx, |_, _| HintState::default());
    let visible = state.read(cx).visible;
    let bounds = state.read(cx).bounds;
    let presence = Presence::new((id, "tooltip-presence"), visible)
        .transition(
            Transition::new(Duration::from_millis(200)).easing(Easing::CubicBezier {
                x1: 0.16,
                y1: 1.,
                x2: 0.3,
                y2: 1.,
            }),
        )
        .sample(window, cx);
    let hover = state.clone();
    let pressed = state.clone();
    trigger
        .on_hover(move |hovered, _, cx| {
            hover.update(cx, |state, cx| {
                state.delay = None;
                if *hovered {
                    state.delay = Some(cx.spawn(async move |state, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        let _ = state.update(cx, |state, cx| {
                            state.visible = true;
                            cx.notify();
                        });
                    }));
                } else {
                    state.visible = false;
                }
                cx.notify();
            });
        })
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            pressed.update(cx, |state, cx| {
                state.delay = None;
                state.visible = false;
                cx.notify();
            });
        })
        .child(
            canvas(
                move |bounds, _, cx| state.update(cx, |state, _| state.bounds = bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .children(presence.should_render().then(|| {
            deferred(
                Positioner::side(bounds)
                    .placement(placement)
                    .offset(px(12.))
                    .margin(px(12.))
                    .child(
                        div()
                            .id("tooltip-content")
                            .relative()
                            .top(px(6. * (1. - presence.progress)))
                            .opacity(presence.progress)
                            .role(Role::Tooltip)
                            .font(crate::theme::app_font(cx))
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(rgb(crate::theme::colors(cx).ink))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(crate::theme::colors(cx).bright))
                            .shadow(vec![
                                BoxShadow {
                                    inset: false,
                                    color: tint(tokens::BLACK, 0.1),
                                    offset: point(px(0.), px(10.)),
                                    blur_radius: px(15.),
                                    spread_radius: px(-3.),
                                },
                                BoxShadow {
                                    inset: false,
                                    color: tint(tokens::BLACK, 0.1),
                                    offset: point(px(0.), px(4.)),
                                    blur_radius: px(6.),
                                    spread_radius: px(-4.),
                                },
                            ])
                            .child(crate::typography::label(label())),
                    ),
            )
            .with_priority(200)
        }))
}

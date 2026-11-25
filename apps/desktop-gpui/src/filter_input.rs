//! Next's shared list filter: expanding focus, clear action and native text input.
use crate::{
    assets::{Icon, icon},
    controls::{standard, tint},
};
use gpui_kit::{base::motion, component::input::InputState, prelude::FluentBuilder, *};

pub fn filter_input(
    id: &'static str,
    input: &Entity<InputState>,
    disabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let focus = input.read(cx).focus_handle(cx);
    let focused = !disabled && focus.is_focused(window);
    let hover = window.use_keyed_state((ElementId::from(id), "hover"), cx, |_, _| false);
    let hovered = !disabled && *hover.read(cx);
    let width = motion::transition(
        (id, "width"),
        if focused { 224. } else { 160. },
        standard(250),
        window,
        cx,
    );
    let fill = motion::transition(
        (id, "fill"),
        if focused {
            0.08
        } else if hovered {
            0.10
        } else {
            0.03
        },
        standard(250),
        window,
        cx,
    );
    let ring = motion::transition(
        (id, "ring"),
        if focused { 0.2 } else { 0. },
        standard(250),
        window,
        cx,
    );
    let clear = input.clone();
    let visible = !disabled && !input.read(cx).value().is_empty();
    div()
        .id(id)
        .w(px(width))
        .h(px(36.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded_full()
        .border_1()
        .border_color(if focused {
            rgb(crate::theme::colors(cx).accent).into()
        } else {
            tint(
                crate::theme::colors(cx).ink,
                if hovered { 0.25 } else { 0.15 },
            )
        })
        // GPUI paints an outer shadow behind the entire quad. An opaque surface
        // prevents the focus ring from darkening the translucent input interior.
        .bg(rgb(crate::theme::colors(cx).page)
            .blend(tint(crate::theme::colors(cx).ink, fill).into()))
        .shadow(vec![BoxShadow {
            color: tint(crate::theme::colors(cx).accent, ring),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: false,
        }])
        .when(disabled, |el| el.opacity(0.5))
        .on_key_down(|event, window, cx| {
            if event.keystroke.key == "escape" {
                window.blur(cx);
                cx.stop_propagation();
            }
        })
        .child(icon(Icon::Search, 16., crate::theme::colors(cx).muted).opacity(0.4))
        .child(
            div().flex_1().min_w_0().child(
                crate::text_input::TextInput::new(input)
                    .disabled(disabled)
                    .appearance(false)
                    .p_0()
                    .text_size(px(14.)),
            ),
        )
        .when(visible, |el| {
            el.child(
                div()
                    .id("clear")
                    .flex_shrink_0()
                    .cursor_pointer()
                    .child(icon(Icon::Close, 14., crate::theme::colors(cx).muted).opacity(0.5))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        // This is a user edit: replace_all emits Change and
                        // preserves Undo; set_value is a silent model reset.
                        clear.update(cx, |state, cx| state.replace_all("", window, cx));
                        window.focus(&focus, cx);
                    }),
            )
        })
        .on_hover(move |value, _, cx| {
            hover.update(cx, |hover, cx| {
                *hover = *value;
                cx.notify();
            })
        })
}

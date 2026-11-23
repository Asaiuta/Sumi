//! Controlled native choice field. GPUI owns accessibility/focus; this module
//! owns the reference's trigger, option geometry and reversible motion.
use crate::controls::{standard, tint};
use gpui_kit::{
    base::{
        Button, Popup, Select,
        actions::{Confirm, SelectDown, SelectUp},
        motion::{self, Presence},
    },
    prelude::FluentBuilder,
    *,
};
use std::rc::Rc;

type Changed = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Gap between the trigger and its options.
const OFFSET: f32 = 4.;
const POPUP_PADDING: f32 = 4.;
const POPUP_MAX_HEIGHT: f32 = 280.;
const OPTION_HEIGHT: f32 = 34.;
const INLINE_OPTION_HEIGHT: f32 = 32.;

struct State {
    open: bool,
    hovered: bool,
    active: usize,
    trigger: FocusHandle,
    content: FocusHandle,
    scroll: ScrollHandle,
    trigger_bounds: crate::popup::TriggerBounds,
}
impl State {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.trigger.focus(window, cx);
        cx.notify();
    }
}

#[derive(IntoElement)]
pub struct SelectField {
    id: &'static str,
    label: &'static str,
    options: Vec<SharedString>,
    selected: usize,
    scale: f32,
    width: f32,
    inline_label: Option<&'static str>,
    changed: Option<Changed>,
    disabled: bool,
}
impl SelectField {
    pub fn new(
        id: &'static str,
        label: &'static str,
        options: &[impl AsRef<str>],
        selected: usize,
    ) -> Self {
        assert!(!options.is_empty());
        Self {
            id,
            label,
            options: options
                .iter()
                .map(|text| SharedString::from(text.as_ref().to_owned()))
                .collect(),
            selected: selected.min(options.len() - 1),
            scale: 1.,
            width: 200.,
            inline_label: None,
            changed: None,
            disabled: false,
        }
    }
    pub fn on_change(mut self, changed: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.changed = Some(Rc::new(changed));
        self
    }
    pub fn scaled(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    pub fn inline(mut self, label: &'static str) -> Self {
        self.inline_label = Some(label);
        self
    }
}
impl RenderOnce for SelectField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let unit = |value| px(value * self.scale);
        let state =
            window.use_keyed_state((ElementId::from(self.id), "select"), cx, |_, cx| State {
                open: false,
                hovered: false,
                active: self.selected,
                trigger: cx.focus_handle(),
                content: cx.focus_handle(),
                scroll: ScrollHandle::new(),
                trigger_bounds: Default::default(),
            });
        let colors = crate::theme::colors(cx);
        let inline = self.inline_label.is_some();
        let open = state.read(cx).open && !self.disabled;
        let active = state.read(cx).active;
        let border = motion::transition(
            (self.id, "border"),
            if open {
                tint(colors.accent, 1.)
            } else {
                tint(colors.ink, if state.read(cx).hovered { 0.5 } else { 0.2 })
            },
            standard(250),
            window,
            cx,
        );
        let ring = motion::transition(
            (self.id, "ring"),
            if open { 0.25 } else { 0. },
            standard(250),
            window,
            cx,
        );
        let rotation = motion::transition(
            (self.id, "chevron"),
            if open { 0.5 } else { 0. },
            standard(200),
            window,
            cx,
        );
        let presence = Presence::new((self.id, "options"), open)
            .transition(standard(150))
            .sample(window, cx);
        let hover = state.clone();
        let click = state.clone();
        let selected = self.selected;
        let mut trigger = Button::new((ElementId::from(self.id), "trigger"))
            .disabled(self.disabled)
            .when(self.disabled, |el| el.opacity(0.5))
            .w_full()
            .h(unit(34.))
            .px(unit(12.))
            .rounded(unit(8.))
            .border_1()
            .border_color(border)
            .bg(tint(colors.bright, 0.4))
            .cursor_pointer()
            .text_size(unit(14.))
            .line_height(unit(20.))
            .text_color(rgb(colors.ink))
            .flex()
            .items_center()
            .justify_between()
            .gap(unit(8.))
            .shadow(vec![BoxShadow {
                inset: false,
                color: tint(colors.accent, ring),
                offset: point(unit(0.), unit(0.)),
                blur_radius: unit(0.),
                spread_radius: unit(2.),
            }])
            .on_hover(move |value, _, cx| {
                hover.update(cx, |state, cx| {
                    state.hovered = *value;
                    cx.notify();
                })
            })
            .on_click(move |_, window, cx| {
                click.update(cx, |state, cx| {
                    if state.open {
                        state.close(window, cx);
                    } else {
                        state.open = true;
                        state.active = selected;
                        state.scroll.scroll_to_item(selected);
                        state.content.focus(window, cx);
                        cx.notify();
                    }
                });
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(crate::typography::label(
                        self.inline_label
                            .map(SharedString::from)
                            .unwrap_or_else(|| self.options[selected].clone()),
                    )),
            )
            .child(
                svg()
                    .path("icons/next/chevron-down.svg")
                    .size(unit(14.))
                    .text_color(tint(colors.muted, 0.5))
                    .with_transformation(Transformation::rotate(percentage(rotation))),
            );
        if inline {
            trigger = trigger
                .w_auto()
                .h(unit(20.))
                .p_0()
                .border_0()
                .bg(transparent_black())
                .shadow_none()
                .gap(unit(4.))
                .text_color(tint(
                    colors.muted,
                    if state.read(cx).hovered { 1. } else { 0.7 },
                ));
        }
        let change_open = state.clone();
        let confirm = state.clone();
        let changed = self.changed.clone();
        let trigger_bounds = state.read(cx).trigger_bounds.clone();
        let mut popup = Popup::new((ElementId::from(self.id), "popup"), trigger)
            .offset(unit(OFFSET))
            .flip()
            .on_position({
                let trigger_bounds = trigger_bounds.clone();
                move |_, trigger| {
                    trigger_bounds.set(trigger);
                }
            });
        if presence.should_render() {
            let dismiss = state.clone();
            let up = state.clone();
            let down = state.clone();
            let count = self.options.len();
            let commit = state.clone();
            let on_commit = self.changed.clone();
            let mut content = div()
                .id((ElementId::from(self.id), "options-content"))
                .role(Role::ListBox)
                .track_focus(&state.read(cx).content)
                .key_context("Select")
                .w(unit(if inline { 120. } else { self.width }))
                .p(unit(POPUP_PADDING))
                .rounded(unit(if inline { 8. } else { 12. }))
                .bg(rgb(colors.bright))
                .shadow_lg()
                .occlude()
                .flex()
                .flex_col()
                .max_h(unit(POPUP_MAX_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&state.read(cx).scroll)
                .opacity(presence.progress)
                .relative()
                .top(unit(-4. * (1. - presence.progress)))
                .on_action(move |_: &Confirm, window, cx| {
                    let index = commit.read(cx).active;
                    commit.update(cx, |s, cx| s.close(window, cx));
                    if let Some(changed) = &on_commit {
                        changed(index, window, cx);
                    }
                    cx.stop_propagation();
                })
                .on_mouse_down_out(move |event, window, cx| {
                    if !trigger_bounds.contains(event.position) {
                        dismiss.update(cx, |s, cx| s.close(window, cx))
                    }
                })
                .on_action(move |_: &SelectUp, _, cx| {
                    up.update(cx, |s, cx| {
                        s.active = (s.active + count - 1) % count;
                        s.scroll.scroll_to_item(s.active);
                        cx.notify();
                    });
                    cx.stop_propagation();
                })
                .on_action(move |_: &SelectDown, _, cx| {
                    down.update(cx, |s, cx| {
                        s.active = (s.active + 1) % count;
                        s.scroll.scroll_to_item(s.active);
                        cx.notify();
                    });
                    cx.stop_propagation();
                });
            for (index, label) in self.options.iter().enumerate() {
                let hover = state.clone();
                let click = state.clone();
                let changed = self.changed.clone();
                let fill = motion::transition(
                    (ElementId::from((self.id, index)), "fill"),
                    if active == index { 0.08 } else { 0. },
                    standard(200),
                    window,
                    cx,
                );
                content = content.child(
                    div()
                        .id((self.id, index))
                        .role(Role::ListBoxOption)
                        .aria_selected(index == selected)
                        .when(index == active, |el| el.aria_active_descendant())
                        .h(unit(if inline {
                            INLINE_OPTION_HEIGHT
                        } else {
                            OPTION_HEIGHT
                        }))
                        .flex_shrink_0()
                        .px(unit(if inline { 10. } else { 12. }))
                        .rounded(unit(6.))
                        .flex()
                        .items_center()
                        .gap(unit(8.))
                        .cursor_pointer()
                        .bg(tint(colors.ink, fill))
                        .text_size(unit(14.))
                        .line_height(unit(20.))
                        .text_color(rgb(if index == selected {
                            colors.accent
                        } else {
                            colors.ink
                        }))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(crate::typography::label(label.clone())),
                        )
                        .when(index == selected, |el| {
                            el.child(
                                svg()
                                    .path("icons/next/check.svg")
                                    .size(unit(14.))
                                    .text_color(rgb(colors.accent)),
                            )
                        })
                        .on_hover(move |hovered, _, cx| {
                            if *hovered {
                                hover.update(cx, |s, cx| {
                                    s.active = index;
                                    cx.notify();
                                });
                            }
                        })
                        .on_click(move |_, window, cx| {
                            click.update(cx, |s, cx| s.close(window, cx));
                            if let Some(changed) = &changed {
                                changed(index, window, cx);
                            }
                            cx.stop_propagation();
                        }),
                );
            }
            popup = popup.content(content);
        }
        Select::new(self.id)
            .disabled(self.disabled)
            .when(!inline, |el| el.w(unit(self.width)))
            .open(open)
            .focus_handle(&state.read(cx).trigger)
            .content_focus_handle(&state.read(cx).content)
            .accessibility_label(self.label)
            .accessibility_value(self.options[selected].clone())
            .on_open_change(move |open, _, cx| {
                change_open.update(cx, |s, cx| {
                    s.open = open;
                    if open {
                        s.active = selected;
                    }
                    cx.notify();
                })
            })
            .on_confirm(move |window, cx| {
                let index = confirm.read(cx).active;
                confirm.update(cx, |s, cx| s.close(window, cx));
                if let Some(changed) = &changed {
                    changed(index, window, cx);
                }
            })
            .child(popup)
    }
}

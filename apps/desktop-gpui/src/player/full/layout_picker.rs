use super::*;
use crate::{controls::reveal, modal::FocusRestore, popup::TriggerBounds};
use gpui_kit::base::{Button, Popup};

pub(in crate::player) struct LayoutPicker {
    open: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    trigger_bounds: TriggerBounds,
}

impl LayoutPicker {
    pub fn new(cx: &mut App) -> Self {
        Self {
            open: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            trigger_bounds: TriggerBounds::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn reset(&mut self) {
        self.open = false;
        self.restore = FocusRestore::default();
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut App) {
        if !self.open {
            return;
        }
        self.open = false;
        let owns_focus = self.focus.contains_focused(window, cx);
        if let Some(previous) = self.restore.take_if(owns_focus) {
            window.focus(&previous, cx);
        } else if owns_focus {
            window.blur(cx);
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut App) {
        if self.open {
            self.dismiss(window, cx);
        } else {
            self.restore.capture(window, cx);
            self.open = true;
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn render(
        &self,
        selected: PlayerLayout,
        ink: u32,
        window: &mut Window,
        cx: &mut Context<PlayerView>,
    ) -> Popup {
        let open = self.open;
        let presence = Presence::new("full-layout-picker-reveal", open)
            .transition(reveal(open))
            .sample(window, cx);
        let trigger = div()
            .relative()
            .child(
                cover_button(
                    "full-layout",
                    "player.layout",
                    Icon::LayoutTemplate,
                    40.,
                    ink,
                )
                .glyph(20.)
                .fill(if open { 0.12 } else { 0. })
                .on_click(cx.listener(|player, _, window, cx| {
                    player.layout_picker.toggle(window, cx);
                    cx.notify();
                })),
            )
            .child(self.trigger_bounds.measure());
        Popup::new("full-layout-picker", trigger)
            .anchor(Anchor::TopRight)
            .offset(px(8.))
            .when(presence.should_render(), |popup| {
                popup.content(self.content(
                    selected,
                    ink,
                    presence.progress,
                    window.scale_factor(),
                    cx,
                ))
            })
    }

    fn content(
        &self,
        selected: PlayerLayout,
        ink: u32,
        progress: f32,
        scale: f32,
        cx: &Context<PlayerView>,
    ) -> impl IntoElement {
        let open = self.open;
        let label = crate::tr!("player.layout");
        div()
            .id("full-layout-picker-content")
            .relative()
            .top(px(6. * (1. - progress)))
            .opacity(progress)
            .when(open, |panel| {
                panel
                    .role(Role::Dialog)
                    .key_context("Dialog")
                    .track_focus(&self.focus)
                    .tab_group()
                    .occlude()
                    .on_mouse_down_out(cx.listener(|player, event: &MouseDownEvent, window, cx| {
                        if !player.layout_picker.trigger_bounds.contains(event.position) {
                            player.layout_picker.dismiss(window, cx);
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(|player, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            player.layout_picker.dismiss(window, cx);
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
            })
            .w(px(282.))
            .p(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(tokens::GLASS_BORDER)
            .bg(tokens::cover_glass(scale))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(17.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(ink))
                    .child(crate::typography::label(label)),
            )
            .child(
                div()
                    .id("full-layout-options")
                    .role(Role::RadioGroup)
                    .aria_label(label)
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(
                        PlayerLayout::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(index, layout)| {
                                card(index, layout, layout == selected, ink)
                                    .disabled(!open)
                                    .on_click(cx.listener(move |player, _, window, cx| {
                                        if !player.layout_picker.is_open() {
                                            return;
                                        }
                                        player.layout_picker.dismiss(window, cx);
                                        crate::preferences::change(cx, |p| {
                                            p.player_layout = layout
                                        });
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
    }
}

fn card(index: usize, layout: PlayerLayout, selected: bool, ink: u32) -> Button {
    let label = match layout {
        PlayerLayout::Classic => crate::tr!("player.layout_classic"),
        PlayerLayout::FullCover => crate::tr!("player.layout_full_cover"),
        PlayerLayout::FullLyric => crate::tr!("player.layout_full_lyric"),
        PlayerLayout::Apple => crate::tr!("player.layout_apple"),
    };
    Button::new(("full-layout-option", index))
        .role(Role::RadioButton)
        .aria_selected(selected)
        .accessibility_label(label)
        .w(px(124.))
        .flex_shrink_0()
        .flex_col()
        .p(px(6.))
        .gap(px(6.))
        .rounded(px(12.))
        .cursor_pointer()
        .when(selected, |el| el.bg(tint(ink, 0.14)))
        .when(!selected, |el| {
            el.hover(move |style| style.bg(tint(ink, 0.08)))
        })
        .focus_visible(move |style| style.bg(tint(ink, if selected { 0.22 } else { 0.12 })))
        .child(preview(layout, selected, ink))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(12.))
                .text_color(tint(ink, if selected { 1. } else { 0.6 }))
                .child(crate::typography::label(label)),
        )
}

fn preview(layout: PlayerLayout, selected: bool, ink: u32) -> Div {
    let cover = match layout {
        PlayerLayout::Classic => Some(
            div()
                .absolute()
                .left(px(13.))
                .top(px(17.))
                .size(px(33.))
                .rounded(px(6.))
                .bg(tint(ink, 0.45)),
        ),
        PlayerLayout::FullCover => Some(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(66.))
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(tint(ink, 0.45), 0.4),
                    linear_color_stop(tint(ink, 0.), 1.),
                )),
        ),
        PlayerLayout::Apple => Some(
            div()
                .absolute()
                .left(px(15.))
                .top(px(15.))
                .w(px(26.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(div().size(px(26.)).rounded(px(2.)).bg(tint(ink, 0.45)))
                .child(div().w_full().h(px(2.)).rounded_full().bg(tint(ink, 0.3)))
                .child(div().w(px(16.)).h(px(2.)).rounded_full().bg(tint(ink, 0.3))),
        ),
        PlayerLayout::FullLyric => None,
    };
    let lyrics_width = if layout == PlayerLayout::FullLyric {
        88.
    } else {
        40.
    };
    div()
        .relative()
        .w(px(112.))
        .h(px(70.))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(tint(ink, if selected { 0.6 } else { 0.15 }))
        .bg(tint(ink, 0.08))
        .children(cover)
        .child(
            div()
                .absolute()
                .top(px(24.))
                .right(px(11.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children([(0.7, 0.3), (1., 0.7), (0.85, 0.3)].map(|(width, alpha)| {
                    div()
                        .w(px(lyrics_width * width))
                        .h(px(4.))
                        .rounded_full()
                        .bg(tint(ink, alpha))
                })),
        )
}

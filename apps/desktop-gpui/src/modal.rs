//! Shared Next modal geometry and presentation; callers own content and decisions.
use crate::assets::Icon;
use crate::controls::{ActionButton, reveal, tint};
use crate::theme::tokens;
use gpui_kit::{
    base::{
        actions::Cancel,
        motion::{Easing, Presence, Transition},
    },
    *,
};
use std::time::Duration;

#[derive(Default)]
pub struct FocusRestore {
    restore: Option<FocusHandle>,
    pending: Option<FocusHandle>,
}

impl FocusRestore {
    pub fn capture(&mut self, window: &Window, cx: &App) {
        self.restore = window.focused(cx);
        self.pending = None;
    }

    pub fn restore_if(&mut self, condition: bool, window: &mut Window, cx: &mut App) {
        if let Some(focus) = self.take_if(condition) {
            window.focus(&focus, cx);
        }
    }

    pub fn restore_if_owned_by(&mut self, owner: &FocusHandle, window: &mut Window, cx: &mut App) {
        self.restore_if(owner.contains_focused(window, cx), window, cx);
    }

    pub fn take_if(&mut self, condition: bool) -> Option<FocusHandle> {
        let restore = self.restore.take()?;
        condition.then_some(restore)
    }

    pub fn defer(&mut self) {
        if let Some(restore) = self.restore.take() {
            self.pending = Some(restore);
        }
    }

    pub fn restore_pending_if_owned_by(
        &mut self,
        owner: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.restore_pending_if(owner.contains_focused(window, cx), window, cx);
    }

    pub fn restore_pending_if(&mut self, condition: bool, window: &mut Window, cx: &mut App) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        if condition {
            window.focus(&pending, cx);
        }
    }

    pub fn clear_pending(&mut self) {
        self.pending = None;
    }
}

pub struct Presentation {
    pub visible: bool,
    pub opacity: f32,
    pub backdrop: f32,
    pub scale: f32,
}

impl Presentation {
    pub fn sample(id: &'static str, open: bool, window: &mut Window, cx: &mut App) -> Self {
        let surface = Presence::new((id, "surface"), open)
            .transition(reveal(open))
            .sample(window, cx);
        let backdrop = Presence::new((id, "backdrop"), open)
            .transition(if open {
                Transition::new(Duration::from_millis(200)).easing(Easing::CubicBezier {
                    x1: 0.,
                    y1: 0.,
                    x2: 0.58,
                    y2: 1.,
                })
            } else {
                reveal(false)
            })
            .sample(window, cx);
        Self {
            visible: surface.should_render() || backdrop.should_render(),
            opacity: surface.progress,
            backdrop: backdrop.progress,
            // Bound glyph-cache identities while retaining exact settled geometry.
            scale: if surface.progress == 1. {
                1.
            } else {
                ((0.96 + 0.04 * surface.progress) * 2048.).round() / 2048.
            },
        }
    }
    pub fn unit(&self, value: f32) -> Pixels {
        px(value * self.scale)
    }
    pub fn dialog(&self, cx: &mut App) -> gpui_kit::base::Dialog {
        gpui_kit::base::Dialog::new(cx)
            .backdrop_hitbox(Div::block_mouse_except_window_drag)
            .backdrop(
                div()
                    .size_full()
                    .bg(tint(tokens::BLACK, 0.4 * self.backdrop)),
            )
    }

    /// Shared animated surface, including dialogs with custom headers or placement.
    /// Content uses this same presentation's units and control scale.
    pub fn surface(&self, width: f32, window: &Window, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let width = width.min(f32::from(window.viewport_size().width) - 32.);
        div()
            .font(crate::theme::app_font(cx))
            .w(self.unit(width))
            .max_h(self.unit(f32::from(window.viewport_size().height) * 0.85))
            .rounded(self.unit(12.))
            .border(self.unit(1.))
            .border_color(tint(colors.border, 0.3))
            .bg(rgb(colors.surface))
            .text_color(rgb(colors.ink))
            .text_size(self.unit(14.))
            .line_height(self.unit(20.))
            .shadow_xl()
            .opacity(self.opacity)
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
    }

    pub fn frame(
        &self,
        title: impl Into<SharedString>,
        width: f32,
        busy: bool,
        window: &Window,
        cx: &App,
    ) -> Div {
        self.frame_with_description(title, None, width, busy, window, cx)
    }

    pub fn frame_with_description(
        &self,
        title: impl Into<SharedString>,
        description: Option<SharedString>,
        width: f32,
        busy: bool,
        window: &Window,
        cx: &App,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let unit = |v| self.unit(v);
        self.surface(width, window, cx)
            .child(
                div()
                    .flex_shrink_0()
                    .px(unit(20.))
                    .pr(unit(48.))
                    .pt(unit(16.))
                    .pb(unit(12.))
                    .text_size(unit(18.))
                    .line_height(unit(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(crate::typography::label(title))
                    .children(description.map(|description| {
                        div()
                            .mt(unit(4.))
                            .text_size(unit(12.))
                            .line_height(unit(16.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(tint(colors.ink, 0.5))
                            .child(crate::typography::label(description))
                    })),
            )
            .child(self.dismiss_button(busy, cx))
    }
    pub fn dismiss_button(&self, busy: bool, cx: &App) -> Div {
        div()
            .absolute()
            .right(self.unit(12.))
            .top(self.unit(12.))
            .child(
                crate::theme::circle(
                    "modal-dismiss",
                    "account.close",
                    Icon::Close,
                    32.,
                    crate::theme::colors(cx).ink,
                )
                .glyph(16.)
                .scaled(self.scale)
                .disabled(busy)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(Cancel), cx)),
            )
    }
    pub fn footer(&self) -> Div {
        div()
            .flex_shrink_0()
            .px(self.unit(20.))
            .pt(self.unit(12.))
            .pb(self.unit(16.))
            .flex()
            .justify_end()
            .gap(self.unit(8.))
    }
    pub fn cancel(&self, busy: bool) -> ActionButton {
        ActionButton::labeled("modal-cancel", crate::tr!("account.cancel"), 36.)
            .fill(0.05)
            .hover_fill(0.1)
            .scaled(self.scale)
            .disabled(busy)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(Cancel), cx))
    }
}

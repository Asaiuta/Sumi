//! Controlled confirmation with retained exit content and native focus semantics.
use crate::{controls::ActionButton, modal::Presentation};
use gpui_kit::{
    base::{Dialog, actions::Confirm},
    *,
};

type Decision = Box<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Confirmation {
    id: &'static str,
    open: bool,
    busy: bool,
    width: f32,
    accent: u32,
    title: SharedString,
    message: SharedString,
    focus: FocusHandle,
    layer: usize,
    topmost: bool,
    close: Decision,
}
impl Confirmation {
    pub fn new(
        id: &'static str,
        open: bool,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        focus: FocusHandle,
        close: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            open,
            busy: false,
            width: 460.,
            accent: 0xef4444,
            title: title.into(),
            message: message.into(),
            focus,
            layer: 0,
            topmost: true,
            close: Box::new(close),
        }
    }
    /// Stack this prompt above a dialog that stays mounted behind it.
    pub fn layer(mut self, index: usize, topmost: bool) -> Self {
        self.layer = index;
        self.topmost = topmost;
        self
    }
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    pub fn warning(mut self) -> Self {
        self.width = 420.;
        self.accent = 0xf59e0b;
        self
    }
}
impl RenderOnce for Confirmation {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let retained = window.use_keyed_state((ElementId::from(self.id), "copy"), cx, |_, _| {
            (self.title.clone(), self.message.clone())
        });
        if self.open {
            retained.update(cx, |copy, _| *copy = (self.title, self.message));
        }
        let presentation = Presentation::sample(self.id, self.open, window, cx);
        if !presentation.visible {
            return div().into_any_element();
        }
        let (title, message) = retained.read(cx).clone();
        let colors = crate::theme::colors(cx);
        let open = self.open;
        let busy = self.busy;
        Dialog::new(cx)
            .focus_handle(self.focus)
            .layer(self.layer, self.topmost)
            .on_ok(move |_, _, _| open && !busy)
            .on_cancel(move |_, _, _| open && !busy)
            .request_close(self.close)
            .backdrop(presentation.backdrop())
            .popup(
                presentation
                    .frame(title, self.width, busy, window, cx)
                    .child(
                        div()
                            .px(presentation.unit(20.))
                            .text_color(rgb(colors.muted))
                            .child(crate::typography::label(message)),
                    )
                    .child(
                        presentation
                            .footer()
                            .child(presentation.cancel(busy).fill(0.12).hover_fill(0.18))
                            .child(
                                ActionButton::labeled("confirm", "确认", "", 36.)
                                    .solid(self.accent, 0xffffff)
                                    .scaled(presentation.scale)
                                    .disabled(busy)
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(
                                            Box::new(Confirm { secondary: false }),
                                            cx,
                                        )
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }
}

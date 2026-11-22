//! A single application-level transient notice, positioned above the player.
use crate::controls::tint;
use crate::theme::tokens;
use gpui_kit::{
    base::motion::{Presence, Transition},
    prelude::FluentBuilder,
    *,
};
use std::time::Duration;

pub struct Feedback(pub Entity<Notice>);
impl Global for Feedback {}
pub struct Notice {
    message: crate::i18n::Message,
    open: bool,
    error: bool,
    timer: Option<Task<()>>,
}
pub fn init(cx: &mut App) {
    let view = cx.new(|_| Notice {
        message: String::new().into(),
        open: false,
        error: false,
        timer: None,
    });
    cx.set_global(Feedback(view));
}
pub fn show(message: impl Into<crate::i18n::Message>, error: bool, cx: &mut App) {
    let view = cx.global::<Feedback>().0.clone();
    view.update(cx, |view, cx| {
        view.message = message.into();
        view.open = true;
        view.error = error;
        view.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                this.open = false;
                cx.notify();
            });
        }));
        cx.notify();
    });
}
impl Render for Notice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = Presence::new("notice", self.open)
            .transition(Transition::new(Duration::from_millis(200)))
            .sample(window, cx);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_end()
            .justify_center()
            .pb(px(96.))
            .when(presence.should_render(), |el| {
                el.child(
                    div()
                        .max_w(window.viewport_size().width - px(40.))
                        .px(px(16.))
                        .py(px(10.))
                        .relative()
                        .top(px(8. * (1. - presence.progress)))
                        .opacity(presence.progress)
                        .rounded(px(8.))
                        .border_1()
                        .border_color(tint(crate::theme::colors(cx).border, 0.3))
                        .bg(rgb(crate::theme::colors(cx).panel))
                        .shadow_lg()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .child(
                            div()
                                .size(px(16.))
                                .rounded_full()
                                .bg(rgb(if self.error {
                                    tokens::ERROR
                                } else {
                                    tokens::SUCCESS
                                }))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(crate::assets::icon(
                                    if self.error {
                                        "account.close"
                                    } else {
                                        "close.confirm"
                                    },
                                    11.,
                                    tokens::WHITE,
                                )),
                        )
                        .child(self.message.to_string()),
                )
            })
    }
}

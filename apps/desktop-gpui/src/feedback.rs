//! A single application-level transient notice, positioned above the player.
use crate::assets::Icon;
use crate::controls::tint;
use crate::theme::tokens;
use gpui_kit::{
    base::motion::{Presence, Transition},
    prelude::FluentBuilder,
    *,
};
use std::time::Duration;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const MAX_PENDING_ERRORS: usize = 32;

#[derive(Default)]
struct Pending {
    messages: VecDeque<crate::i18n::Message>,
    overflow: usize,
}

/// Worker failures have their own bounded inbox. Playback snapshots never
/// acknowledge, clear, or overwrite these receipts.
#[derive(Clone)]
pub struct Inbox {
    pending: Arc<Mutex<Pending>>,
    updates: crate::updates::Updates,
}
impl Inbox {
    pub fn new(updates: crate::updates::Updates) -> Self {
        Self {
            pending: Arc::default(),
            updates,
        }
    }
    pub fn report(&self, message: crate::i18n::Message) {
        let mut pending = self.pending.lock().expect("feedback inbox poisoned");
        if pending.messages.len() < MAX_PENDING_ERRORS {
            pending.messages.push_back(message);
        } else {
            log::warn!("Feedback inbox full: {message}");
            pending.overflow = pending.overflow.saturating_add(1);
        }
        drop(pending);
        self.updates.publish(crate::updates::FEEDBACK);
    }
    fn take(&self) -> Option<crate::i18n::Message> {
        let mut pending = self.pending.lock().expect("feedback inbox poisoned");
        if let Some(message) = pending.messages.pop_front() {
            Some(message)
        } else if pending.overflow > 0 {
            let count = std::mem::take(&mut pending.overflow);
            Some(crate::tm!("feedback.additional_errors", count = count))
        } else {
            None
        }
    }
}

pub struct Feedback(pub Entity<Notice>);
impl Global for Feedback {}
pub struct Notice {
    message: crate::i18n::Message,
    open: bool,
    error: bool,
    timer: Option<Task<()>>,
    visible: bool,
    inbox: Option<Inbox>,
    _updates: Option<Task<()>>,
    _visibility: Vec<Subscription>,
}
pub fn init(cx: &mut App) {
    let view = cx.new(|_| Notice {
        message: String::new().into(),
        open: false,
        error: false,
        timer: None,
        visible: true,
        inbox: None,
        _updates: None,
        _visibility: vec![],
    });
    cx.set_global(Feedback(view));
}
pub fn connect(inbox: Inbox, window: &mut Window, cx: &mut App) {
    cx.global::<Feedback>().0.clone().update(cx, |view, cx| {
        let updates = inbox.updates.subscribe(crate::updates::FEEDBACK);
        view.inbox = Some(inbox);
        view.visible = crate::visibility::is_visible(window, cx);
        view._updates = Some(crate::updates::observe(updates, cx, |view, cx| {
            view.pump(cx)
        }));
        view._visibility = crate::visibility::observe(window, cx, |view, visible, cx| {
            view.visible = visible;
            view.timer = None;
            if visible && view.open {
                view.arm(cx);
            } else {
                view.pump(cx);
            }
        });
        view.pump(cx);
    });
}
pub fn show(message: impl Into<crate::i18n::Message>, error: bool, cx: &mut App) {
    let view = cx.global::<Feedback>().0.clone();
    view.update(cx, |view, cx| {
        view.message = message.into();
        view.open = true;
        view.error = error;
        view.arm(cx);
        cx.notify();
    });
}
impl Notice {
    fn pump(&mut self, cx: &mut Context<Self>) {
        if self.visible
            && !self.open
            && let Some(message) = self.inbox.as_ref().and_then(Inbox::take)
        {
            self.message = message;
            self.error = true;
            self.open = true;
            self.arm(cx);
            cx.notify();
        }
    }
    fn arm(&mut self, cx: &mut Context<Self>) {
        self.timer = self.visible.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = this.update(cx, |this, cx| {
                    this.open = false;
                    this.timer = None;
                    this.pump(cx);
                    cx.notify();
                });
            })
        });
    }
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
                                    if self.error { Icon::Close } else { Icon::Check },
                                    11.,
                                    tokens::WHITE,
                                )),
                        )
                        .child(self.message.to_string()),
                )
            })
    }
}

#[cfg(feature = "native-probe")]
pub(crate) fn probe_report(index: u8, cx: &mut App) {
    let notice = cx.global::<Feedback>().0.read(cx);
    notice
        .inbox
        .as_ref()
        .expect("connected inbox")
        .report(format!("Native feedback fixture {index}").into());
}
#[cfg(feature = "native-probe")]
pub(crate) fn probe_snapshot(cx: &App) -> serde_json::Value {
    let notice = cx.global::<Feedback>().0.read(cx);
    let pending = notice.inbox.as_ref().unwrap().pending.lock().unwrap();
    serde_json::json!({"open": notice.open, "visible": notice.visible,
        "message": notice.message.to_string(), "pending": pending.messages.len(),
        "timer": notice.timer.is_some(), "overflow": pending.overflow})
}

#[cfg(test)]
mod tests {
    use super::{Inbox, MAX_PENDING_ERRORS};
    #[test]
    fn worker_receipts_survive_delayed_consumption_and_report_overflow() {
        let inbox = Inbox::new(crate::updates::Updates::default());
        for index in 0..MAX_PENDING_ERRORS + 3 {
            inbox.report(format!("failure {index}").into());
        }
        for index in 0..MAX_PENDING_ERRORS {
            assert_eq!(
                inbox.take().unwrap().to_string(),
                format!("failure {index}")
            );
        }
        let overflow = inbox.take().unwrap();
        assert!(
            overflow
                .render(crate::i18n::Locale::English)
                .contains("3 additional")
        );
        assert!(overflow.render(crate::i18n::Locale::Chinese).contains('3'));
        assert!(inbox.take().is_none());
        inbox.report("after overflow".into());
        assert_eq!(inbox.take().unwrap().to_string(), "after overflow");
    }
}

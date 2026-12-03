//! Native measurement adapter. Excluded from ordinary builds.
use super::*;

pub(crate) fn report(index: u8, cx: &mut App) {
    let notice = cx.global::<Feedback>().0.read(cx);
    notice
        .inbox
        .as_ref()
        .expect("connected inbox")
        .report(format!("Native feedback fixture {index}").into());
}

pub(crate) fn snapshot(cx: &App) -> serde_json::Value {
    let notice = cx.global::<Feedback>().0.read(cx);
    let pending = notice.inbox.as_ref().unwrap().pending.lock().unwrap();
    serde_json::json!({"open": notice.open, "visible": notice.visible,
        "message": notice.message.to_string(), "pending": pending.messages.len(),
        "timer": notice.timer.is_some(), "overflow": pending.overflow})
}

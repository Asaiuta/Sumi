//! Track-bound AB editing. The service owns looping; this view only reads receipts.
use crate::theme::tokens;
use crate::{
    client::{Client, Command},
    controls::{ActionButton, tint, toggle_scaled_with_off_track_opacity},
    modal::Presentation,
    typography::label,
};
use gpui_kit::{base::Dialog, prelude::FluentBuilder, *};
use std::sync::Arc;
use sumi_app::application::playback::{AbLoopAction, AbLoopMode, PlaybackSnapshot};

#[derive(Default)]
struct Lane {
    epoch: u64,
    running: Option<u64>,
}
impl Lane {
    fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
    fn start(&mut self) -> Option<u64> {
        if self.running.is_some() {
            return None;
        }
        self.running = Some(self.epoch);
        Some(self.epoch)
    }
    fn finish(&mut self, epoch: u64) -> bool {
        if self.running != Some(epoch) {
            return false;
        }
        self.running = None;
        self.epoch == epoch
    }
}

pub(super) struct AbLoopDialog {
    client: Arc<Client>,
    open: bool,
    visible: bool,
    dismissed: bool,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    value: Option<PlaybackSnapshot>,
    error: Option<crate::i18n::Message>,
    lane: Lane,
    refresh_pending: bool,
    request: Option<Task<()>>,
    updates: Option<Task<()>>,
    _visibility: Vec<Subscription>,
}
impl AbLoopDialog {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            client,
            open: false,
            visible: crate::visibility::is_visible(window, cx),
            dismissed: false,
            focus: cx.focus_handle(),
            restore: None,
            value: None,
            error: None,
            lane: Lane::default(),
            refresh_pending: false,
            request: None,
            updates: None,
            _visibility: crate::visibility::observe(window, cx, |this, visible, cx| {
                this.visible = visible;
                this.stop_reading();
                if this.open && visible {
                    this.subscribe(cx);
                }
            }),
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.open = true;
        self.visible = crate::visibility::is_visible(window, cx);
        self.dismissed = false;
        self.error = None;
        self.restore = window.focused(cx);
        self.focus.focus(window, cx);
        self.subscribe(cx);
        cx.notify();
    }
    fn subscribe(&mut self, cx: &mut Context<Self>) {
        if self.updates.is_some() {
            return;
        }
        let updates = self.client.updates.subscribe(crate::updates::OUTPUT);
        let _ = updates.try_recv();
        self.updates = Some(cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        }));
        self.refresh(cx);
    }
    fn stop_reading(&mut self) {
        self.updates = None;
        self.lane.invalidate();
        self.value = None;
        self.refresh_pending = false;
        // An accepted mutation still runs; reopening cannot start a second one.
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.stop_reading();
        if let Some(restore) = self.restore.take() {
            restore.focus(window, cx);
        }
        cx.notify();
    }
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
        }
        self.dismissed = true;
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.open || !self.visible {
            return;
        }
        self.lane.invalidate();
        self.refresh_pending = true;
        self.start(None, cx);
        cx.notify();
    }
    fn change(
        &mut self,
        epoch: u64,
        generation: u64,
        action: AbLoopAction,
        cx: &mut Context<Self>,
    ) {
        if !self.open
            || !self.visible
            || epoch != self.lane.epoch
            || self.error.is_some()
            || self.lane.running.is_some()
            || self.refresh_pending
            || self
                .value
                .as_ref()
                .is_none_or(|s| s.ab_loop.generation != generation)
        {
            return;
        }
        self.start(Some((generation, action)), cx);
    }
    fn start(&mut self, change: Option<(u64, AbLoopAction)>, cx: &mut Context<Self>) {
        let Some(epoch) = self.lane.start() else {
            return;
        };
        self.refresh_pending = false;
        self.error = None;
        let app = self.client.services.clone();
        let mutation = change.is_some();
        let work = cx.background_executor().spawn(async move {
            let result = async {
                let ticket = match change {
                    Some((generation, action)) => {
                        app.playback().update_ab_loop(generation, action)?
                    }
                    None => app.playback().snapshot()?,
                };
                ticket.result().await
            }
            .await;
            result.map_err(|error| crate::i18n::error(&error))
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                let current = this.lane.finish(epoch);
                if mutation {
                    this.client.send(Command::Refresh);
                }
                if current && this.open && this.visible {
                    match result {
                        Ok(value) => this.value = Some(value),
                        Err(error) => this.error = Some(error),
                    }
                }
                if this.refresh_pending && this.open && this.visible {
                    this.start(None, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn action(
        &self,
        id: &'static str,
        title: &'static str,
        action: AbLoopAction,
        disabled: bool,
        p: &Presentation,
        cx: &Context<Self>,
    ) -> ActionButton {
        let owner = cx.entity().downgrade();
        let epoch = self.lane.epoch;
        let generation = self.value.as_ref().map_or(0, |s| s.ab_loop.generation);
        ActionButton::labeled(id, title, "", 32.)
            .scaled(p.scale)
            .fill(match action {
                AbLoopAction::SetA(_) | AbLoopAction::SetB(_) => 0.05,
                AbLoopAction::ClearA | AbLoopAction::ClearB => 0.,
                _ => 0.12,
            })
            .disabled(disabled)
            .on_click(move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| this.change(epoch, generation, action, cx));
            })
    }
    fn body(&self, p: &Presentation, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let mut body = div()
            .id("ab-loop-body")
            .px(p.unit(20.))
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(p.unit(16.));
        let Some(snapshot) = &self.value else {
            return body
                .child(label(self.error.clone().unwrap_or_else(|| {
                    crate::tr!("player.reading_ab_loop").into()
                })))
                .into_any_element();
        };
        let state = &snapshot.ab_loop;
        let available =
            snapshot.file_path.is_some() && snapshot.duration.is_finite() && snapshot.duration > 0.;
        let busy = self.lane.running.is_some() || self.refresh_pending || self.error.is_some();
        let valid = matches!((state.a, state.b), (Some(a), Some(b)) if a.is_finite() && b.is_finite() && b > a);
        let owner = cx.entity().downgrade();
        let epoch = self.lane.epoch;
        let generation = state.generation;
        let wait_for_end = snapshot.sleep_timer.enabled && snapshot.sleep_timer.wait_track_end;
        let toggle_disabled = busy || !available || (!state.enabled && (!valid || wait_for_end));
        let toggle = toggle_scaled_with_off_track_opacity(
            "ab-loop-enabled",
            crate::tr!("player.enable_loop"),
            state.enabled,
            p.scale,
            0.17,
            window,
            cx,
        )
        .disabled(toggle_disabled)
        .when(toggle_disabled, |el| el.opacity(0.5))
        .on_change(move |enabled, _, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.change(epoch, generation, AbLoopAction::SetEnabled(enabled), cx);
            });
        });
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(label(crate::tr!("player.enable_loop")))
                        .child(
                            div()
                                .text_size(p.unit(12.))
                                .text_color(rgb(colors.muted))
                                .line_height(p.unit(16.))
                                .child(label(crate::tr!(
                                    "player.set_both_a_and_b_points_with_b_greater_than_a"
                                ))),
                        ),
                )
                .child(toggle),
        );
        for (is_a, point, ids) in [
            (
                true,
                state.a,
                ["ab-capture-a", "ab-minus-a", "ab-plus-a", "ab-clear-a"],
            ),
            (
                false,
                state.b,
                ["ab-capture-b", "ab-minus-b", "ab-plus-b", "ab-clear-b"],
            ),
        ] {
            let set = |value| {
                if is_a {
                    AbLoopAction::SetA(value)
                } else {
                    AbLoopAction::SetB(value)
                }
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(8.))
                    .py(p.unit(12.))
                    .px(p.unit(16.))
                    .rounded(p.unit(8.))
                    .bg(rgb(colors.bright))
                    .border_1()
                    .border_color(tint(colors.accent, 0.2))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .child(label(if is_a {
                                crate::tr!("player.point_a")
                            } else {
                                crate::tr!("player.point_b")
                            }))
                            .child(
                                div()
                                    .text_color(rgb(colors.accent))
                                    .text_size(p.unit(16.))
                                    .line_height(p.unit(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(label(format_point(point))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(p.unit(6.))
                            .child(self.action(
                                ids[0],
                                crate::tr!("player.set_current"),
                                if is_a {
                                    AbLoopAction::CaptureA
                                } else {
                                    AbLoopAction::CaptureB
                                },
                                busy || !available,
                                p,
                                cx,
                            ))
                            .child(self.action(
                                ids[1],
                                "-0.1s",
                                set((point.unwrap_or(0.) - 0.1).max(0.)),
                                busy || !available || point.is_none(),
                                p,
                                cx,
                            ))
                            .child(self.action(
                                ids[2],
                                "+0.1s",
                                set((point.unwrap_or(0.) + 0.1).min(snapshot.duration.max(0.))),
                                busy || !available || point.is_none(),
                                p,
                                cx,
                            ))
                            .child(self.action(
                                ids[3],
                                crate::tr!("player.clear"),
                                if is_a {
                                    AbLoopAction::ClearA
                                } else {
                                    AbLoopAction::ClearB
                                },
                                busy || point.is_none(),
                                p,
                                cx,
                            )),
                    ),
            );
        }
        let invalid = state.a.is_some() && state.b.is_some() && !valid;
        let hint = if wait_for_end {
            Some(crate::tr!(
                "player.turn_off_stop_after_the_current_track_to_enable_ab_loop"
            ))
        } else if !available {
            Some(crate::tr!("player.no_audio_source_is_available_to_loop"))
        } else if invalid {
            Some(crate::tr!("player.b_must_be_later_than_a_loop_disabled"))
        } else {
            match state.mode {
                AbLoopMode::Preparing => Some(crate::tr!("player.preparing_the_first_loop_cache")),
                AbLoopMode::SourceSeek => Some(crate::tr!(
                    "player.this_range_cannot_stay_cached_each_loop_needs_a_seek_and_may_b"
                )),
                AbLoopMode::Inactive | AbLoopMode::Resident => None,
            }
        };
        if let Some(hint) = hint {
            body = body.child(
                div()
                    .text_size(p.unit(12.))
                    .line_height(p.unit(16.))
                    .text_color(rgb(if invalid {
                        tokens::WARNING
                    } else {
                        colors.muted
                    }))
                    .when(invalid, |el| el.px(p.unit(4.)))
                    .child(label(hint)),
            );
        }
        if let Some(error) = self
            .error
            .clone()
            .or_else(|| state.error.as_ref().map(crate::i18n::error))
        {
            body = body.child(label(crate::tf!("player.ab_loop", error = error)));
        }
        body.into_any_element()
    }
}

pub(super) fn format_point(point: Option<f64>) -> String {
    let Some(value) = point.filter(|value| value.is_finite() && *value >= 0.) else {
        return "--:--.-".into();
    };
    let tenths = (value * 10.).floor() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

impl Render for AbLoopDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("ab-loop", self.open, window, cx);
        if !p.visible || self.dismissed {
            return div().absolute();
        }
        let body = self.body(&p, window, cx);
        let footer = p
            .footer()
            .when(self.error.is_some(), |el| {
                el.child(
                    ActionButton::labeled("ab-loop-retry", crate::tr!("cloud.retry"), "", 36.)
                        .scaled(p.scale)
                        .disabled(self.lane.running.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
            })
            .child(
                ActionButton::labeled("ab-loop-close", crate::tr!("account.close"), "", 36.)
                    .scaled(p.scale)
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            );
        let view = cx.entity().downgrade();
        let open = self.open;
        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .backdrop(p.backdrop())
                .popup(
                    p.frame(crate::tr!("player.a_b_loop"), 440., false, window, cx)
                        .child(body)
                        .child(footer),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Lane, format_point};
    #[test]
    fn close_reopen_and_transport_invalidation_keep_one_running_request() {
        let mut lane = Lane::default();
        let old = lane.start().unwrap();
        lane.invalidate();
        lane.invalidate();
        assert!(lane.start().is_none());
        assert!(!lane.finish(old));
        let current = lane.start().unwrap();
        assert!(!lane.finish(old));
        assert_eq!(lane.running, Some(current));
        assert!(lane.finish(current));
    }
    #[test]
    fn point_labels_floor_tenths_without_padded_minutes_and_reject_invalid_values() {
        assert_eq!(format_point(Some(59.96)), "0:59.9");
        assert_eq!(format_point(Some(60.)), "1:00.0");
        assert_eq!(format_point(Some(0.1)), "0:00.1");
        for point in [None, Some(f64::NAN), Some(-1.), Some(f64::INFINITY)] {
            assert_eq!(format_point(point), "--:--.-");
        }
    }
}

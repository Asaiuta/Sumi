//! Timer drafts are local; one typed commit arms the application-owned deadline.
use crate::theme::tokens;
use crate::{
    controls::{ActionButton, tint, toggle_scaled},
    modal::{FocusRestore, Presentation},
    preferences::{self, Preferences},
    service_adapter::Client,
    service_config::{CommitOutcome, Configuration, ServiceConfig},
    typography::label,
    value_slider::{NumericSlider, NumericSliderEvent, SliderFill, SliderStyle},
};
use anyhow::Result;
use gpui_kit::{prelude::FluentBuilder, *};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use sumi_application::application::{
    AppServices,
    playback::{PlaybackSnapshot, SleepTimerSnapshot},
};

const PRESETS: [u16; 7] = [10, 20, 30, 45, 60, 90, 120];

#[derive(Clone)]
struct TimerData {
    timer: SleepTimerSnapshot,
    ab_enabled: bool,
}
impl From<PlaybackSnapshot> for TimerData {
    fn from(value: PlaybackSnapshot) -> Self {
        Self {
            timer: value.sleep_timer,
            ab_enabled: value.ab_loop.enabled,
        }
    }
}
#[derive(Clone, Copy)]
enum Edit {
    Start { minutes: u16, wait: bool },
    Cancel,
}
impl Configuration for TimerData {
    type Change = Edit;
    const TOPIC: u32 = crate::updates::OUTPUT;
    async fn load(app: &AppServices) -> Result<Self> {
        Ok(app.playback().snapshot()?.result().await?.into())
    }
    async fn commit(&self, app: &AppServices, edit: Edit) -> Result<Self> {
        let (duration, wait) = match edit {
            Edit::Start { minutes, wait } => {
                (Some(Duration::from_secs(u64::from(minutes) * 60)), wait)
            }
            Edit::Cancel => (None, false),
        };
        Ok(app
            .playback()
            .set_sleep_timer(self.timer.revision, duration, wait)?
            .result()
            .await?
            .into())
    }
    fn apply(&mut self, _: &Edit) {
        // Arming/cancelling a deadline is an explicit action, not a display draft.
    }
    fn same_field(_: &Edit, _: &Edit) -> bool {
        true
    }
}

pub(super) struct SleepTimerDialog {
    open: bool,
    visible: bool,
    dismissed: bool,
    applying: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    service_config: Entity<ServiceConfig<TimerData>>,
    slider: Entity<NumericSlider>,
    minutes: u16,
    wait: bool,
    countdown: Option<Task<()>>,
    _observation: Subscription,
    _commit: Subscription,
    _slider: Subscription,
    _visibility: Vec<Subscription>,
}
impl SleepTimerDialog {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service_config = cx.new(|_| ServiceConfig::<TimerData>::new(client));
        let slider = cx.new(|cx| {
            let mut slider =
                NumericSlider::new(1. / 179., crate::tr!("player.sleep_timer_duration"), cx);
            slider.set_fill(SliderFill::Start, cx);
            slider
        });
        let slider_events = cx.subscribe(&slider, |this, _, event, cx| {
            if let NumericSliderEvent::Change(ratio) | NumericSliderEvent::Release(ratio) = event {
                this.minutes = minutes_from_ratio(*ratio);
                cx.notify();
            }
        });
        let observation = cx.observe_in(
            &service_config,
            window,
            |this, service_config, _window, cx| {
                let service_config = service_config.read(cx);
                if service_config.value().is_some_and(|value| value.ab_enabled) {
                    this.wait = false;
                }
                if this.open && this.visible {
                    this.schedule(cx);
                    cx.notify();
                }
            },
        );
        let commit = cx.subscribe_in(
            &service_config,
            window,
            |this, _, outcome: &CommitOutcome, window, cx| {
                if this.applying {
                    this.applying = false;
                    if matches!(outcome, CommitOutcome::Succeeded) && this.open {
                        this.close(window, cx);
                    } else if this.open && this.visible {
                        this.schedule(cx);
                        cx.notify();
                    }
                }
            },
        );
        let visibility = crate::visibility::observe(window, cx, |this, visible, cx| {
            this.visible = visible;
            if this.open && visible {
                this.service_config
                    .update(cx, |service_config, cx| service_config.refresh(cx));
                this.schedule(cx);
            } else {
                this.suspend(cx);
            }
        });
        Self {
            open: false,
            visible: crate::visibility::is_visible(window, cx),
            dismissed: false,
            applying: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            service_config,
            slider,
            minutes: 30,
            wait: false,
            countdown: None,
            _observation: observation,
            _commit: commit,
            _slider: slider_events,
            _visibility: visibility,
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        let prefs = cx.global::<Preferences>();
        self.minutes = prefs.sleep_timer_minutes;
        self.wait = prefs.sleep_timer_wait_track_end;
        self.open = true;
        self.dismissed = false;
        self.applying = false;
        self.visible = crate::visibility::is_visible(window, cx);
        self.restore.capture(window, cx);
        self.focus.focus(window, cx);
        self.slider
            .update(cx, |slider, cx| slider.set_active(true, cx));
        self.service_config
            .update(cx, |service_config, cx| service_config.refresh(cx));
        self.schedule(cx);
        cx.notify();
    }
    fn suspend(&mut self, cx: &mut Context<Self>) {
        self.countdown = None;
        self.service_config
            .update(cx, |service_config, _| service_config.suspend());
        self.slider
            .update(cx, |slider, cx| slider.set_active(false, cx));
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.applying = false;
        self.suspend(cx);
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
        }
        self.dismissed = true;
        cx.notify();
    }
    fn schedule(&mut self, cx: &mut Context<Self>) {
        let active = self.open
            && self.visible
            && self
                .service_config
                .read(cx)
                .value()
                .is_some_and(|value| value.timer.deadline.is_some());
        if !active {
            self.countdown = None;
            return;
        }
        if self.countdown.is_some() {
            return;
        }
        self.countdown = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
    }
    fn submit(&mut self, start: bool, cx: &mut Context<Self>) {
        if self.service_config.read(cx).disabled() || self.applying {
            return;
        }
        let edit = if start {
            let (minutes, wait) = (self.minutes, self.wait);
            preferences::change(cx, |prefs| {
                prefs.sleep_timer_minutes = minutes;
                prefs.sleep_timer_wait_track_end = wait;
            });
            self.applying = true;
            Edit::Start { minutes, wait }
        } else {
            Edit::Cancel
        };
        self.service_config
            .update(cx, |service_config, cx| service_config.change(edit, cx));
        cx.notify();
    }
    fn body(
        &mut self,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let service_config = self.service_config.read(cx);
        let value = service_config.value().cloned();
        let disabled = service_config.disabled() || self.applying;
        let error = service_config.error().cloned().or_else(|| {
            value
                .as_ref()
                .and_then(|value| value.timer.error.as_ref().map(crate::i18n::error))
        });
        let mut body = div()
            .px(p.unit(20.))
            .min_h_0()
            .flex()
            .flex_col()
            .gap(p.unit(20.));
        if let Some(error) = error {
            body = body.child(label(crate::tf!("player.sleep_timer_523", error = error)));
        }
        let Some(value) = value else {
            return body
                .child(label(crate::tr!("player.reading_timer_status")))
                .into_any_element();
        };
        if value.timer.enabled {
            let remaining = if value.timer.pending_end {
                crate::tr!("player.waiting_for_the_current_track_to_end").into()
            } else {
                countdown(value.timer.deadline, Instant::now())
            };
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(p.unit(12.))
                    .rounded(p.unit(8.))
                    .bg(tint(colors.accent, 0.08))
                    .border_1()
                    .border_color(tint(colors.accent, 0.15))
                    .child(label(crate::tr!("player.time_left")))
                    .child(
                        div()
                            .text_size(p.unit(16.))
                            .line_height(p.unit(24.))
                            .text_color(rgb(colors.accent))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(remaining),
                    ),
            );
        }
        let mut presets = div().flex().gap(p.unit(6.));
        for minutes in PRESETS {
            presets = presets.child(
                div().flex_1().min_w_0().child(
                    ActionButton::labeled(
                        ("timer-preset", usize::from(minutes)),
                        &minutes.to_string(),
                        32.,
                    )
                    .scaled(p.scale)
                    .w_full()
                    .fill(0.05)
                    .when(self.minutes == minutes, |button| {
                        button.tonal(colors.accent)
                    })
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.minutes = minutes;
                        cx.notify();
                    })),
                ),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(p.unit(8.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(label(crate::tr!("assets.duration")))
                        .child(
                            div()
                                .text_size(p.unit(12.))
                                .text_color(rgb(colors.muted))
                                .child(label(crate::tr!("player.minutes"))),
                        ),
                )
                .child(presets),
        );
        self.slider.update(cx, |slider, cx| {
            slider.set_active(self.open && self.visible, cx);
            slider.configure(
                (f32::from(self.minutes) - 1.) / 179.,
                SliderStyle {
                    ink: colors.accent,
                    track: tint(colors.ink, 0.15),
                    height: 14. * p.scale,
                    rail: 4. * p.scale,
                    thumb: 14. * p.scale,
                    vertical: false,
                },
                disabled,
                window,
                cx,
            );
        });
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(p.unit(8.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(label(crate::tr!("player.custom")))
                        .child(
                            div()
                                .text_color(rgb(colors.accent))
                                .child(label(crate::tf!("player.min", a0 = self.minutes))),
                        ),
                )
                .child(self.slider.clone()),
        );
        let wait_disabled = disabled || value.ab_enabled;
        let owner = cx.entity().downgrade();
        body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(label(crate::tr!("player.wait_for_current_song_to_finish")))
                        .child(
                            div()
                                .text_size(p.unit(12.))
                                .line_height(p.unit(16.))
                                .text_color(rgb(colors.muted))
                                .child(label(if value.ab_enabled {
                                    crate::tr!("player.unavailable_while_ab_loop_is_on")
                                } else {
                                    crate::tr!("player.when_time_is_up_finish_the_current_track_before_stopping")
                                })),
                        ),
                )
                .child(
                    toggle_scaled(
                        "timer-wait-end",
                        crate::tr!("player.wait_for_current_song_to_finish"),
                        self.wait,
                        p.scale,
                        window,
                        cx,
                    )
                    .disabled(wait_disabled)
                    .when(wait_disabled, |el| el.opacity(0.5))
                    .on_change(move |value, _, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.wait = value;
                            cx.notify();
                        });
                    }),
                ),
        )
        .into_any_element()
    }
}

fn minutes_from_ratio(ratio: f32) -> u16 {
    if ratio.is_finite() {
        (1. + 179. * ratio.clamp(0., 1.)).round() as u16
    } else {
        30
    }
}
fn countdown(deadline: Option<Instant>, now: Instant) -> String {
    let seconds = deadline.map_or(0, |at| {
        at.saturating_duration_since(now).as_secs_f64().ceil() as u64
    });
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}
impl Render for SleepTimerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("sleep-timer", self.open, window, cx);
        if !p.visible || self.dismissed {
            return div().absolute();
        }
        let service_config = self.service_config.read(cx);
        let enabled = service_config
            .value()
            .is_some_and(|value| value.timer.enabled);
        let blocked = service_config
            .value()
            .is_some_and(|value| value.ab_enabled && self.wait);
        let disabled = service_config.disabled() || self.applying;
        let failed = service_config.error().is_some();
        let body = self.body(&p, window, cx);
        let footer = p
            .footer()
            .when(failed, |el| {
                el.child(
                    ActionButton::labeled("timer-retry", crate::tr!("cloud.retry"), 36.)
                        .scaled(p.scale)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.service_config
                                .update(cx, |service_config, cx| service_config.retry(cx))
                        })),
                )
            })
            .when(enabled, |el| {
                el.child(
                    ActionButton::labeled("timer-cancel", crate::tr!("player.turn_off"), 36.)
                        .scaled(p.scale)
                        .tonal(tokens::ERROR)
                        .fill(0.08)
                        .hover_fill(0.12)
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(false, cx))),
                )
            })
            .child(
                ActionButton::labeled(
                    "timer-apply",
                    if enabled {
                        crate::tr!("player.update")
                    } else {
                        crate::tr!("player.enable")
                    },
                    36.,
                )
                .scaled(p.scale)
                .primary()
                .disabled(disabled || blocked)
                .on_click(cx.listener(|this, _, _, cx| this.submit(true, cx))),
            );
        let owner = cx.entity().downgrade();
        let open = self.open;
        div().absolute().child(
            p.dialog(cx)
                .focus_handle(self.focus.clone())
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.close(window, cx));
                })
                .popup(
                    p.frame(crate::tr!("player.sleep_timer"), 420., false, window, cx)
                        .child(body)
                        .child(footer),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{countdown, minutes_from_ratio};
    use std::time::{Duration, Instant};
    #[test]
    fn duration_labels_keep_the_full_last_second_and_slider_minutes_are_bounded() {
        let now = Instant::now();
        assert_eq!(
            countdown(Some(now + Duration::from_millis(59001)), now),
            "01:00"
        );
        assert_eq!(countdown(Some(now - Duration::from_secs(1)), now), "00:00");
        assert_eq!(
            countdown(Some(now + Duration::from_secs(7200)), now),
            "2:00:00"
        );
        for minutes in 1..=180 {
            assert_eq!(
                minutes_from_ratio((f32::from(minutes) - 1.) / 179.),
                minutes
            );
        }
        assert_eq!(minutes_from_ratio(f32::NAN), 30);
    }
}

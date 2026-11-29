//! Normalized numeric slider events; consumers own preview sessions and persistence.
use super::{SliderStyle, primitive};
use crate::controls::tint;
use crate::theme::tokens;
use gpui_kit::{
    base::slider::{SliderEvent, SliderState},
    prelude::FluentBuilder,
    *,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumericSliderEvent {
    Change(f32),
    Release(f32),
    /// A live preview was interrupted. Consumers must cancel their preview session.
    Cancel,
}

#[derive(Default)]
struct Interaction {
    previewing: bool,
    gesture: u64,
}

impl Interaction {
    fn change(&mut self, value: f32) -> NumericSliderEvent {
        if !self.previewing {
            self.gesture = self.gesture.wrapping_add(1);
        }
        self.previewing = true;
        NumericSliderEvent::Change(normalized(value))
    }

    fn release(&mut self, value: f32) -> Option<NumericSliderEvent> {
        std::mem::take(&mut self.previewing).then(|| NumericSliderEvent::Release(normalized(value)))
    }

    fn cancel(&mut self) -> Option<NumericSliderEvent> {
        std::mem::take(&mut self.previewing).then_some(NumericSliderEvent::Cancel)
    }

    fn is_cancelled_gesture(&self, gesture: u64) -> bool {
        !self.previewing && self.gesture == gesture
    }
}

fn normalized(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0., 1.)
    } else {
        0.5
    }
}

/// A centered, normalized slider using the same native track and thumb as transport.
///
/// `Change` is a transient preview and `Release` is an explicit final value. Hiding,
/// disabling or deactivating an ongoing interaction emits `Cancel`, never `Release`.
/// The owner calls `set_active(false, cx)` before removing the control from a dialog;
/// dropping a view cannot deliver a cancellation event to an already dropped owner.
pub struct NumericSlider {
    state: Entity<SliderState>,
    focus: FocusHandle,
    style: SliderStyle,
    fill: super::SliderFill,
    label: SharedString,
    interaction: Interaction,
    active: bool,
    visible: bool,
    disabled: bool,
    window: Option<AnyWindowHandle>,
    _lifecycle: Vec<Subscription>,
    _events: Subscription,
}

impl EventEmitter<NumericSliderEvent> for NumericSlider {}

impl NumericSlider {
    pub fn set_label(&mut self, label: &'static str, cx: &mut Context<Self>) {
        if self.label.as_ref() != label {
            self.label = label.into();
            cx.notify();
        }
    }

    /// `step` is in 0..=1 units; for whole dB use 1/24 (preamp) or 1/30 (band).
    pub fn new(step: f32, label: &'static str, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(step)
                .default_value(0.5)
        });
        let events = cx.subscribe(&state, |this, _, event, cx| {
            if !this.active || !this.visible || this.disabled {
                this.cancel(cx);
                return;
            }
            let event = match event {
                SliderEvent::Change(value) => Some(this.interaction.change(value.end())),
                SliderEvent::Release(value) => this.interaction.release(value.end()),
                SliderEvent::Cancel => {
                    this.cancel(cx);
                    None
                }
            };
            if let Some(event) = event {
                cx.emit(event);
                cx.notify();
            }
        });
        Self {
            state,
            focus: cx.focus_handle().tab_stop(true),
            style: SliderStyle {
                ink: 0,
                track: tint(tokens::BLACK, 0.25),
                height: 160.,
                rail: 5.,
                thumb: 16.,
                vertical: true,
            },
            label: label.into(),
            fill: super::SliderFill::Center,
            interaction: Interaction::default(),
            active: true,
            visible: false,
            disabled: false,
            window: None,
            _lifecycle: Vec::new(),
            _events: events,
        }
    }

    pub fn set_fill(&mut self, fill: super::SliderFill, cx: &mut Context<Self>) {
        if self.fill != fill {
            self.fill = fill;
            cx.notify();
        }
    }

    /// All dimensions are supplied in logical pixels, after the owner's UI scaling.
    /// External values are ignored during a gesture so service echoes cannot move it.
    pub fn configure(
        &mut self,
        value: f32,
        style: SliderStyle,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.window = Some(window.window_handle());
        if self._lifecycle.is_empty() {
            self.visible = crate::visibility::is_visible(window, cx);
            self._lifecycle = crate::visibility::observe(window, cx, |this, visible, cx| {
                this.visible = visible;
                if !visible {
                    this.cancel(cx);
                }
                cx.notify();
            });
            self._lifecycle
                .push(cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() {
                        this.cancel_with_window(Some(window), cx);
                    }
                }));
        }
        if self.style != style || self.disabled != disabled {
            self.style = style;
            self.disabled = disabled;
            cx.notify();
        }
        if disabled {
            self.cancel_with_window(Some(window), cx);
        }
        let value = normalized(value);
        if !self.interaction.previewing && self.state.read(cx).value().end() != value {
            self.state
                .update(cx, |state, cx| state.set_value(value, window, cx));
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            if !active {
                self.cancel(cx);
            }
            cx.notify();
        }
    }

    /// End ownership without committing. The last value remains until configured.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.cancel_with_window(None, cx);
    }

    fn cancel_with_window(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.state.update(cx, |state, _| state.cancel_drag());
        if let Some(event) = self.interaction.cancel() {
            if let Some(window) = window {
                cx.stop_active_drag(window);
                window.release_pointer();
            } else if let Some(window) = self.window {
                // Visibility/set_active may run while the window is borrowed. End
                // GPUI ownership after this effect cycle, unless a new gesture on
                // this slider has superseded the cancelled one in the same cycle.
                let owner = cx.entity();
                let gesture = self.interaction.gesture;
                cx.defer(move |cx| {
                    if owner.read_with(cx, |this, _| this.interaction.is_cancelled_gesture(gesture))
                    {
                        let _ = window.update(cx, |_, window, cx| {
                            cx.stop_active_drag(window);
                            window.release_pointer();
                        });
                    }
                });
            }
            cx.emit(event);
            cx.notify();
        }
    }
}

impl Render for NumericSlider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.visible = crate::visibility::is_visible(window, cx);
        if !self.active || !self.visible {
            self.cancel_with_window(Some(window), cx);
            return div().id("numeric-slider");
        }
        div()
            .id("numeric-slider")
            .w_full()
            .h(px(self.style.height))
            .cursor_pointer()
            .when(self.disabled, |el| el.cursor_not_allowed())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.disabled || !this.active || !this.visible {
                    return;
                }
                let state = this.state.read(cx);
                let step = state.accessibility_step();
                let delta = match event.keystroke.key.as_str() {
                    "up" | "right" => step,
                    "down" | "left" => -step,
                    "pageup" => step * 10.,
                    "pagedown" => -step * 10.,
                    "home" => state.min_value() - state.value().end(),
                    "end" => state.max_value() - state.value().end(),
                    _ => return,
                };
                this.state.update(cx, |state, cx| {
                    state.step_thumb(false, delta, window, cx);
                });
                cx.stop_propagation();
            }))
            .child(
                primitive::render(
                    &self.state,
                    primitive::Appearance {
                        style: self.style,
                        ratio: self.state.read(cx).value().end(),
                        thumb: self.style.thumb,
                        fill: self.fill,
                        disabled: self.disabled,
                        label: self.label.clone(),
                        vertical_bleed: self.style.rail * 0.4,
                        overlay: None,
                        horizontal_thumb_x: None,
                    },
                    |_, _, _| {},
                )
                .when(!self.disabled, |slider| slider.track_focus(&self.focus)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Interaction, NumericSliderEvent, normalized};
    use gpui_kit::base::slider::SliderState;

    #[test]
    fn interrupted_preview_has_one_cancel_no_late_commit_and_can_restart() {
        let mut interaction = Interaction::default();
        assert_eq!(interaction.cancel(), None);
        assert_eq!(interaction.release(0.5), None);
        let mut events = vec![interaction.change(0.75), interaction.change(1.)];
        events.extend(interaction.cancel());
        events.extend(interaction.cancel());
        events.extend(interaction.release(1.));
        events.push(interaction.change(0.25));
        events.extend(interaction.release(0.25));
        events.extend(interaction.release(0.25));
        assert_eq!(
            events,
            [
                NumericSliderEvent::Change(0.75),
                NumericSliderEvent::Change(1.),
                NumericSliderEvent::Cancel,
                NumericSliderEvent::Change(0.25),
                NumericSliderEvent::Release(0.25),
            ]
        );
        assert!(!interaction.previewing);
    }

    #[test]
    fn deferred_cancel_cannot_end_a_new_gesture_even_after_its_release() {
        let mut interaction = Interaction::default();
        interaction.change(0.75);
        let cancelled = interaction.gesture;
        assert_eq!(interaction.cancel(), Some(NumericSliderEvent::Cancel));
        assert!(interaction.is_cancelled_gesture(cancelled));
        interaction.change(0.25);
        assert!(!interaction.is_cancelled_gesture(cancelled));
        assert_eq!(
            interaction.release(0.25),
            Some(NumericSliderEvent::Release(0.25))
        );
        assert!(!interaction.is_cancelled_gesture(cancelled));
    }

    #[test]
    fn normalized_values_keep_center_and_reject_nonfinite_input() {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(normalized(value), 0.5);
        }
        assert_eq!(normalized(-1.), 0.);
        assert_eq!(normalized(2.), 1.);
        for steps in [24., 30.] {
            let state = SliderState::new()
                .min(0.)
                .max(1.)
                .step(1. / steps)
                .default_value(0.5);
            assert_eq!(state.value().end(), 0.5);
            assert_eq!(state.percentage().end, 0.5);
        }
    }
}

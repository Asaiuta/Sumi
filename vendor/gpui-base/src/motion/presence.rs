use std::time::Duration;

use gpui::{App, ElementId, Window};

use super::{MotionStatus, Transition, TransitionId, ValueTransition, sample_transition};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresencePhase {
    Entering,
    Present,
    Exiting,
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresenceSample {
    pub phase: PresencePhase,
    pub progress: f32,
    pub status: MotionStatus,
}

impl PresenceSample {
    pub const fn should_render(self) -> bool {
        !matches!(self.phase, PresencePhase::Absent)
    }
}

pub struct Presence {
    id: TransitionId,
    present: bool,
    transition: Transition,
}

impl Presence {
    pub fn new(id: impl Into<TransitionId>, present: bool) -> Self {
        Self {
            id: id.into(),
            present,
            transition: Transition::new(Duration::ZERO),
        }
    }

    pub fn transition(mut self, transition: Transition) -> Self {
        self.transition = transition;
        self
    }

    pub fn sample(self, window: &mut Window, cx: &mut App) -> PresenceSample {
        let id = ElementId::NamedChild(self.id.0.into(), "__presence".into());
        let now = cx.background_executor().now();
        let target = if self.present { 1.0 } else { 0.0 };
        let state = window.use_keyed_state(id, cx, |_, _| ValueTransition {
            from: 0.0,
            reversing_adjusted_start: 0.0,
            target,
            policy: self.transition.clone(),
            started_at: now,
            reversing_factor: 1.0,
            duration: self.transition.duration,
        });
        let snapshot = state.read(cx).clone();
        // Presence owns mounting, while the common transition sampler owns
        // timing and reversal. Sample the old policy before adopting the new one.
        let reduced = cx.reduce_motion();
        let sampled = sample_transition(
            &snapshot,
            target,
            self.transition.reduced_motion(super::ReducedMotion::Finish),
            now,
            reduced,
            |update| state.update(cx, |state, _| update(state)),
        );
        let progress = sampled.value;
        let status = sampled.status;

        if matches!(status, MotionStatus::Delayed | MotionStatus::Running) {
            window.request_animation_frame();
        }

        if matches!(status, MotionStatus::Idle | MotionStatus::Finished) {
            stable_sample(self.present)
        } else {
            PresenceSample {
                phase: if self.present {
                    PresencePhase::Entering
                } else {
                    PresencePhase::Exiting
                },
                progress,
                status,
            }
        }
    }
}

fn stable_sample(present: bool) -> PresenceSample {
    PresenceSample {
        phase: if present {
            PresencePhase::Present
        } else {
            PresencePhase::Absent
        },
        progress: if present { 1.0 } else { 0.0 },
        status: MotionStatus::Finished,
    }
}

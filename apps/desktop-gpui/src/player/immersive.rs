use gpui_kit::{Context, Task};
use std::time::{Duration, Instant};

const IDLE_DELAY: Duration = Duration::from_secs(3);

pub(super) struct Mode {
    active: bool,
    eligible: bool,
    controls_hovered: bool,
    last_activity: Instant,
    timer: Option<Task<()>>,
}

impl Default for Mode {
    fn default() -> Self {
        Self {
            active: false,
            eligible: false,
            controls_hovered: false,
            last_activity: Instant::now(),
            timer: None,
        }
    }
}

impl Mode {
    pub fn active(&self) -> bool {
        self.active
    }

    pub fn reveal(&mut self, cx: &mut Context<Self>) {
        self.set_active(false, cx);
    }

    pub fn activity(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.eligible = enabled;
        if !enabled {
            self.timer = None;
            self.controls_hovered = false;
            self.reveal(cx);
            return;
        }
        if self.controls_hovered {
            self.reveal(cx);
            return;
        }
        self.last_activity = Instant::now();
        self.reveal(cx);
        self.arm_timer(cx);
    }

    pub fn controls_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.controls_hovered == hovered {
            return;
        }
        self.controls_hovered = hovered;
        if hovered {
            self.timer = None;
            self.reveal(cx);
        } else if self.eligible {
            self.last_activity = Instant::now();
            self.arm_timer(cx);
        }
    }

    pub fn player_leave(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.controls_hovered = false;
        self.set_active(self.eligible, cx);
    }

    fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            cx.notify();
        }
    }

    fn arm_timer(&mut self, cx: &mut Context<Self>) {
        if !self.eligible || self.controls_hovered || self.timer.is_some() {
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let remaining = this.update(cx, |this, cx| {
                    let remaining = IDLE_DELAY.saturating_sub(this.last_activity.elapsed());
                    if !this.eligible || this.controls_hovered {
                        this.timer = None;
                        None
                    } else if remaining.is_zero() {
                        this.set_active(true, cx);
                        this.timer = None;
                        None
                    } else {
                        Some(remaining)
                    }
                });
                let Ok(Some(remaining)) = remaining else {
                    break;
                };
                cx.background_executor().timer(remaining).await;
            }
        }));
    }
}

use gpui_kit::{Context, Task};
use std::time::{Duration, Instant};

const IDLE_DELAY: Duration = Duration::from_secs(3);

pub(super) struct Mode {
    active: bool,
    last_activity: Instant,
    timer: Option<Task<()>>,
}

impl Default for Mode {
    fn default() -> Self {
        Self {
            active: false,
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
        if self.active {
            self.active = false;
            cx.notify();
        }
    }

    pub fn activity(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if !enabled {
            self.timer = None;
            return;
        }
        self.last_activity = Instant::now();
        if self.timer.is_some() {
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let remaining = this.update(cx, |this, cx| {
                    let remaining = IDLE_DELAY.saturating_sub(this.last_activity.elapsed());
                    if remaining.is_zero() {
                        this.active = true;
                        this.timer = None;
                        cx.notify();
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

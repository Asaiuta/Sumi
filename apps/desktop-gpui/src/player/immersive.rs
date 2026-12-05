use gpui_kit::{Bounds, Context, ParentElement, Pixels, Point, Styled, Task, canvas};
use std::time::{Duration, Instant};
use std::{cell::RefCell, rc::Rc};

const IDLE_DELAY: Duration = Duration::from_secs(3);

/// Control bounds from the current layout, independent of mouse hitbox occlusion.
#[derive(Clone, Default)]
pub(super) struct ControlRegions(Rc<RefCell<Vec<Bounds<Pixels>>>>);

impl ControlRegions {
    pub fn track<E: ParentElement>(&self, element: E) -> E {
        let regions = self.clone();
        element.child(
            canvas(
                move |bounds, window, _| {
                    regions
                        .0
                        .borrow_mut()
                        .push(bounds.intersect(&window.content_mask().bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    pub fn contains(&self, position: &Point<Pixels>) -> bool {
        self.0
            .borrow()
            .iter()
            .any(|bounds| bounds.contains(position))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PointerRegion {
    Outside,
    Content,
    Controls,
}

pub(super) struct Mode {
    active: bool,
    eligible: bool,
    pointer: PointerRegion,
    last_activity: Instant,
    timer: Option<Task<()>>,
}

impl Default for Mode {
    fn default() -> Self {
        Self {
            active: false,
            eligible: false,
            pointer: PointerRegion::Outside,
            last_activity: Instant::now(),
            timer: None,
        }
    }
}

impl Mode {
    pub fn active(&self) -> bool {
        self.active
    }

    pub fn has_pointer(&self) -> bool {
        self.pointer != PointerRegion::Outside
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.eligible = enabled;
        if !enabled {
            self.pointer = PointerRegion::Outside;
        }
        self.reveal_and_wait(cx);
    }

    pub fn pointer_moved(&mut self, over_controls: bool, cx: &mut Context<Self>) {
        self.pointer = if over_controls {
            PointerRegion::Controls
        } else {
            PointerRegion::Content
        };
        self.reveal_and_wait(cx);
    }

    fn reveal_and_wait(&mut self, cx: &mut Context<Self>) {
        self.set_active(false, cx);
        if !self.eligible || self.pointer == PointerRegion::Controls {
            self.timer = None;
        } else {
            self.last_activity = Instant::now();
            self.arm_timer(cx);
        }
    }

    pub fn pointer_left(&mut self, cx: &mut Context<Self>) {
        if !self.has_pointer() {
            return;
        }
        self.pointer = PointerRegion::Outside;
        self.timer = None;
        self.set_active(self.eligible, cx);
    }

    fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            cx.notify();
        }
    }

    fn arm_timer(&mut self, cx: &mut Context<Self>) {
        if self.timer.is_some() {
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            loop {
                let remaining = this.update(cx, |this, cx| {
                    let remaining = IDLE_DELAY.saturating_sub(this.last_activity.elapsed());
                    if remaining.is_zero() {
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

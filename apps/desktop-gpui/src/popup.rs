//! Trigger geometry shared by anchored popups.
use gpui_kit::{Bounds, IntoElement, Pixels, Point, Styled, canvas};
use std::{cell::Cell, rc::Rc};

/// Window bounds of a popup's trigger. A press on the trigger also lands outside the
/// popup, so `on_mouse_down_out` must ignore it and leave toggling to the trigger's click.
#[derive(Clone, Default)]
pub(crate) struct TriggerBounds(Rc<Cell<Bounds<Pixels>>>);

impl TriggerBounds {
    pub fn shared(&self) -> Rc<Cell<Bounds<Pixels>>> {
        self.0.clone()
    }

    pub fn same_trigger(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn get(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    pub fn set(&self, bounds: Bounds<Pixels>) {
        self.0.set(bounds);
    }

    pub fn contains(&self, position: Point<Pixels>) -> bool {
        self.0.get().contains(&position)
    }

    /// Child for a `relative` trigger wrapper that records the wrapper's bounds.
    pub fn measure(&self) -> impl IntoElement {
        let bounds = self.clone();
        canvas(move |measured, _, _| bounds.set(measured), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }
}

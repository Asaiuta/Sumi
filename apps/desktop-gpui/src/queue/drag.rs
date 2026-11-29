use gpui_kit::{Bounds, Pixels, Point, base::AutoScroll};

#[derive(Clone, Copy)]
pub(super) struct Session {
    pub entry_id: i64,
    pub gap: usize,
    pub bounds: Bounds<Pixels>,
}

#[derive(Default)]
pub(super) struct State {
    pub session: Option<Session>,
    pub auto: AutoScroll,
}

impl State {
    pub fn record(
        &mut self,
        entry_id: i64,
        gap: usize,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
    ) -> bool {
        let changed = self
            .session
            .is_none_or(|session| session.entry_id != entry_id || session.gap != gap);
        self.session = Some(Session {
            entry_id,
            gap,
            bounds,
        });
        self.auto.last_drag_position = Some(position);
        changed
    }

    pub fn finish(&mut self) -> Option<Session> {
        self.auto.stop();
        self.auto.last_drag_position = None;
        self.session.take()
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn canceled_drag_cannot_supply_a_drop_to_the_next_session() {
        let mut state = State::default();
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(200.)));
        let position = point(px(10.), px(30.));
        assert!(state.record(7, 3, bounds, position));
        assert!(!state.record(7, 3, bounds, position));
        assert_eq!(state.finish().unwrap().entry_id, 7);
        assert!(state.session.is_none());
        assert!(state.auto.last_drag_position.is_none());
        assert!(state.finish().is_none());
        assert!(state.record(9, 0, bounds, position));
        let next = state.finish().unwrap();
        assert_eq!((next.entry_id, next.gap), (9, 0));
    }
}

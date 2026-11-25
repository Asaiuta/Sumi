//! Window movement and persistence share one owner, independently of lyric paint.
use super::*;

impl DesktopLyric {
    pub(super) fn drag_events(&self, cx: &Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = moved.update(cx, |this, cx| {
                        let Some(drag) = &this.drag else {
                            return;
                        };
                        if event.pressed_button == Some(MouseButton::Left) {
                            drag.update(window, this.style.limit_bounds, cx);
                        } else {
                            this.drag = None;
                            this.save_placement(cx);
                        }
                    });
                });
                let released = entity.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        let _ = released.update(cx, |this, cx| {
                            if let Some(drag) = this.drag.take() {
                                // Include the final pointer position even if it arrived
                                // between the last move event and button release.
                                drag.update(window, this.style.limit_bounds, cx);
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    pub(super) fn observe_placement(&mut self, window: &Window, cx: &mut Context<Self>) {
        let origin = window.bounds().origin;
        let Some(placement) = (preferences::DesktopLyricPlacement {
            x: origin.x.into(),
            y: origin.y.into(),
            width: window.viewport_size().width.into(),
        })
        .constrained() else {
            return;
        };
        if self.placement == Some(placement) {
            return;
        }
        self.placement = Some(placement);
        // External/DPI changes also persist. Coalesce without refreshing the app
        // on every move event; releasing this view flushes the latest placement.
        self.placement_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |this, cx| this.save_placement(cx));
        }));
    }

    pub(super) fn save_placement(&mut self, cx: &mut App) {
        let Some(placement) = self.placement else {
            return;
        };
        let Some(preferences) = cx.try_global::<Preferences>() else {
            return;
        };
        if preferences.desktop_lyric.placement != Some(placement) {
            preferences::change(cx, |p| p.desktop_lyric.placement = Some(placement));
        }
    }
}

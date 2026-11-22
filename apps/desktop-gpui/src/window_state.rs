//! Window placement persists independently from presentation preferences, so a
//! resize does not invalidate every preference observer.
use crate::{json_store::JsonStore, preferences::Preferences};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Placement {
    bounds: Option<[f32; 4]>,
    maximized: bool,
}
pub struct WindowState {
    store: JsonStore<Placement>,
    current: Placement,
}
impl Global for WindowState {}
impl WindowState {
    pub fn new(store: JsonStore<Placement>) -> Self {
        Self {
            current: store.initial.clone(),
            store,
        }
    }
    pub fn initial_bounds(&self, cx: &App) -> WindowBounds {
        let fallback = || WindowBounds::centered(size(px(1280.), px(800.)), cx);
        if !cx.global::<Preferences>().remember_window_state {
            return fallback();
        }
        let Some([x, y, w, h]) = self.current.bounds else {
            return fallback();
        };
        if !valid([x, y, w, h]) {
            return fallback();
        }
        let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        // A title strip must remain reachable after a monitor is disconnected.
        if !cx.displays().iter().any(|display| {
            let screen = display.bounds();
            x + w.min(160.) > f32::from(screen.left())
                && x < f32::from(screen.right()) - 80.
                && y >= f32::from(screen.top())
                && y + 48. <= f32::from(screen.bottom())
        }) {
            return fallback();
        }
        if self.current.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    }
    pub fn capture(window: &Window, cx: &mut App) {
        if !cx.global::<Preferences>().remember_window_state
            || window.is_fullscreen()
            || !crate::visibility::is_visible(window, cx)
        {
            return;
        }
        #[cfg(target_os = "windows")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = HasWindowHandle::window_handle(window)
                && let RawWindowHandle::Win32(handle) = handle.as_raw()
                // SAFETY: GPUI owns the borrowed native window handle.
                && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(handle.hwnd.get() as _) } != 0
            {
                return;
            }
        }
        let bounds = window.window_bounds();
        let rect = bounds.get_bounds();
        let values = [
            rect.origin.x.into(),
            rect.origin.y.into(),
            rect.size.width.into(),
            rect.size.height.into(),
        ];
        if !valid(values) {
            return;
        }
        let next = Placement {
            bounds: Some(values),
            maximized: matches!(bounds, WindowBounds::Maximized(_)),
        };
        cx.update_global::<Self, _>(|state, _| {
            if state.current != next {
                state.store.save(next.clone());
                state.current = next;
            }
        });
    }
    pub fn errors(&self) -> async_channel::Receiver<crate::i18n::Message> {
        self.store.errors.clone()
    }
}
fn valid([x, y, w, h]: [f32; 4]) -> bool {
    [x, y, w, h].iter().all(|v| v.is_finite())
        && (960. ..=16384.).contains(&w)
        && (640. ..=16384.).contains(&h)
}
#[cfg(test)]
mod tests {
    use super::valid;
    #[test]
    fn ignore_minimized_or_corrupt_geometry() {
        assert!(valid([-1200., 0., 1200., 800.]));
        assert!(!valid([0., 0., 0., 0.]));
        assert!(!valid([f32::NAN, 0., 1200., 800.]));
        assert!(!valid([0., 0., 100000., 800.]));
    }
}

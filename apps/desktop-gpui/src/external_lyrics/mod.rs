//! Owns the independent external lyric surfaces while keeping shared playback
//! services and lifecycle decisions in one place.
pub(crate) mod content;
pub(crate) mod native;
#[cfg(windows)]
mod taskbar;
pub(crate) mod text;

use crate::{
    desktop_lyrics::DesktopLyric,
    dynamic_island::DynamicIsland,
    preferences::{self, Preferences},
};
use gpui_kit::*;

pub(crate) const DESKTOP_PLACEHOLDER_TITLE: &str = "Sumi Desktop Lyric";

#[derive(Clone, Copy)]
pub(crate) struct Pose {
    pub y: f32,
    pub scale: f32,
    pub opacity: f32,
}
impl Pose {
    pub(crate) fn mix(self, target: Self, t: f32) -> Self {
        Self {
            y: self.y + (target.y - self.y) * t,
            scale: self.scale + (target.scale - self.scale) * t,
            opacity: self.opacity + (target.opacity - self.opacity) * t,
        }
    }
}

pub(crate) struct Controller {
    desktop: Option<WindowHandle<DesktopLyric>>,
    island: Option<WindowHandle<DynamicIsland>>,
    released: bool,
}
impl Global for Controller {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Controller {
        desktop: None,
        island: None,
        released: false,
    });
    #[cfg(windows)]
    taskbar::init(cx);
    cx.on_window_closed(move |cx, id| {
        let (desktop_closed, island_closed, released) = {
            let owner = cx.global_mut::<Controller>();
            let desktop_closed = owner.desktop.is_some_and(|handle| handle.window_id() == id);
            let island_closed = owner.island.is_some_and(|handle| handle.window_id() == id);
            if desktop_closed {
                owner.desktop = None;
            }
            if island_closed {
                owner.island = None;
            }
            (desktop_closed, island_closed, owner.released)
        };
        if !released && desktop_closed {
            preferences::change(cx, |p| p.desktop_lyric.enabled = false);
        }
        if !released && island_closed {
            preferences::change(cx, |p| p.dynamic_island.enabled = false);
        }
        #[cfg(windows)]
        taskbar::closed(id, released, cx);
    })
    .detach();
    cx.defer(sync);
}

pub(crate) fn sync(cx: &mut App) {
    sync_desktop(cx);
    sync_island(cx);
    #[cfg(windows)]
    sync_taskbar(cx);
}

#[cfg(windows)]
fn sync_taskbar(cx: &mut App) {
    taskbar::sync(cx);
}

fn sync_desktop(cx: &mut App) {
    let style = cx.global::<Preferences>().desktop_lyric.clone();
    let owner = cx.global::<Controller>();
    if owner.released || style.enabled == owner.desktop.is_some() {
        return;
    }
    if let Some(overlay) = cx.global_mut::<Controller>().desktop.take() {
        close_desktop(overlay, cx);
        return;
    }
    let client = cx.global::<crate::actions::Controller>().client.clone();
    let mut bounds = Bounds::centered(None, size(px(800.), px(style.height())), cx);
    if let Some(display) = cx.primary_display() {
        bounds.origin.y = display.bounds().bottom() - px(style.height() + 80.);
    }
    if let Some(saved) = style.placement {
        bounds.origin = point(px(saved.x), px(saved.y));
        bounds.size.width = px(saved.width);
    }
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_min_size: Some(size(
                px(preferences::DesktopLyricPlacement::MIN_WIDTH),
                px(style.height()),
            )),
            inactive_frame_interval: None,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| DesktopLyric::new(client, window, cx)),
    );
    match opened {
        Ok(handle) => cx.global_mut::<Controller>().desktop = Some(handle),
        Err(error) => {
            crate::feedback::show(crate::i18n::error(&error), true, cx);
            preferences::change(cx, |p| p.desktop_lyric.enabled = false);
        }
    }
}

fn sync_island(cx: &mut App) {
    let style = cx.global::<Preferences>().dynamic_island.clone();
    let owner = cx.global::<Controller>();
    if owner.released || style.enabled == owner.island.is_some() {
        return;
    }
    if let Some(overlay) = cx.global_mut::<Controller>().island.take() {
        close_island(overlay, cx);
        return;
    }

    let client = cx.global::<crate::actions::Controller>().client.clone();
    let height = (40. * style.scale).round();
    let mut bounds = Bounds::centered(None, size(px(200.), px(height)), cx);
    let display_bounds = cx.primary_display().map(|display| display.bounds());
    if let Some(display) = display_bounds {
        bounds.origin.y = display.origin.y;
    }
    if let Some(saved) = style.placement {
        match saved.mode {
            preferences::DynamicIslandMode::Snapped if style.snap_centered => {
                bounds.origin.x = display_bounds.map_or(bounds.origin.x, |display| {
                    display.origin.x + (display.size.width - bounds.size.width) / 2.
                });
            }
            preferences::DynamicIslandMode::Snapped => {
                bounds.origin.x = px(saved.x);
            }
            preferences::DynamicIslandMode::Floating => {
                bounds.origin = point(px(saved.x), px(saved.y));
            }
        }
    }
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_min_size: Some(size(px(1.), px(1.))),
            inactive_frame_interval: None,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| DynamicIsland::new(client, window, cx)),
    );
    match opened {
        Ok(handle) => cx.global_mut::<Controller>().island = Some(handle),
        Err(error) => {
            crate::feedback::show(crate::i18n::error(&error), true, cx);
            preferences::change(cx, |p| p.dynamic_island.enabled = false);
        }
    }
}

/// Release owned windows before the application runtime shuts down. Their
/// enabled preferences remain intact so a normal restart restores them.
pub(crate) fn release(cx: &mut App) {
    if cx
        .try_global::<Controller>()
        .is_none_or(|owner| owner.released)
    {
        return;
    }
    let (desktop, island) = {
        let owner = cx.global_mut::<Controller>();
        owner.released = true;
        (owner.desktop.take(), owner.island.take())
    };
    if let Some(overlay) = desktop {
        close_desktop(overlay, cx);
    }
    if let Some(overlay) = island {
        close_island(overlay, cx);
    }
    #[cfg(windows)]
    taskbar::release(cx);
}

fn close_desktop(overlay: WindowHandle<DesktopLyric>, cx: &mut App) {
    let _ = overlay.update(cx, |this, window, cx| {
        this.release(cx);
        window.remove_window();
    });
}

fn close_island(overlay: WindowHandle<DynamicIsland>, cx: &mut App) {
    let _ = overlay.update(cx, |this, window, cx| {
        this.release(cx);
        window.remove_window();
    });
}

pub(crate) fn toggle_desktop(cx: &mut App) {
    preferences::change(cx, |p| p.desktop_lyric.enabled = !p.desktop_lyric.enabled);
    sync(cx);
}

pub(crate) fn toggle_island(cx: &mut App) {
    preferences::change(cx, |p| p.dynamic_island.enabled = !p.dynamic_island.enabled);
    sync(cx);
}

#[cfg(windows)]
pub(crate) fn toggle_taskbar(cx: &mut App) {
    preferences::change(cx, |p| p.taskbar_lyric.enabled = !p.taskbar_lyric.enabled);
    sync(cx);
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) fn taskbar_probe_command(open: bool, fixture: bool, cx: &mut App) -> serde_json::Value {
    taskbar::command(open, fixture, cx)
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) fn taskbar_probe_state(cx: &mut App) -> serde_json::Value {
    taskbar::probe_state(cx)
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) fn desktop_hwnd(cx: &mut App) -> Option<usize> {
    let window = cx.global::<Controller>().desktop?;
    window
        .update(cx, |_, window, _| {
            crate::platform::win32_window_handle(window)
                .ok()
                .map(|handle| handle.hwnd.get() as usize)
        })
        .ok()
        .flatten()
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) fn island_hwnd(cx: &mut App) -> Option<usize> {
    let window = cx.global::<Controller>().island?;
    window
        .update(cx, |_, window, _| {
            crate::platform::win32_window_handle(window)
                .ok()
                .map(|handle| handle.hwnd.get() as usize)
        })
        .ok()
        .flatten()
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) fn island_probe_state(cx: &App) -> serde_json::Value {
    cx.try_global::<Controller>()
        .and_then(|owner| owner.island)
        .and_then(|window| window.read(cx).ok().map(DynamicIsland::probe_state))
        .unwrap_or(serde_json::Value::Null)
}

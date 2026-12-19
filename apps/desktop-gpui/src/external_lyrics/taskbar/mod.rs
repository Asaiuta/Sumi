//! Windows 11 taskbar host, taskbar discovery, and window lifetime.
mod layout;
pub(super) mod native;
pub(super) mod view;

use self::{
    layout::{Layout, Rect, ScanFailure},
    view::TaskbarLyric,
};
use crate::preferences::{self, Preferences, TaskbarLyricPosition};
use anyhow::{Context, Result, ensure};
use gpui_kit::*;
#[cfg(feature = "native-probe")]
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

type ScanResult = std::result::Result<Layout, ScanFailure>;

struct Job {
    cancelled: Arc<AtomicBool>,
    reply: async_channel::Sender<ScanResult>,
}

struct Scanner {
    sender: mpsc::Sender<Job>,
    current: Option<Arc<AtomicBool>>,
}

impl Scanner {
    fn new(client: &crate::service_adapter::Client) -> Result<Self> {
        let (sender, receiver) = mpsc::channel::<Job>();
        client.spawn_joined_worker("sumi-taskbar-uia", move || {
            while let Ok(job) = receiver.recv() {
                let result = layout::scan(&job.cancelled);
                let _ = job.reply.try_send(result);
            }
        })?;
        Ok(Self {
            sender,
            current: None,
        })
    }

    fn cancel(&mut self) {
        if let Some(cancelled) = self.current.take() {
            cancelled.store(true, Ordering::Relaxed);
        }
    }

    fn scan(&mut self) -> Result<async_channel::Receiver<ScanResult>> {
        self.cancel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (reply, receiver) = async_channel::bounded(1);
        self.sender.send(Job {
            cancelled: cancelled.clone(),
            reply,
        })?;
        self.current = Some(cancelled);
        Ok(receiver)
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        self.cancel();
        let (replacement, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.sender, replacement));
    }
}

#[derive(Default)]
struct Manager {
    requested: bool,
    generation: u64,
    handle: Option<WindowHandle<TaskbarLyric>>,
    opening: Option<Task<()>>,
    scanner: Option<Scanner>,
    scan: Option<Task<()>>,
    poll: Option<Task<()>>,
    refresh: Option<Task<()>>,
    retry: Option<Task<()>>,
    retries: u32,
    layout: Option<Layout>,
    bounds: Option<Rect>,
    settings: Option<preferences::TaskbarLyricSettings>,
    anchor_right: bool,
    released: bool,
}
impl Global for Manager {}

pub(super) fn init(cx: &mut App) {
    cx.set_global(Manager::default());
}

#[cfg(feature = "native-probe")]
pub(super) fn command(open: bool, fixture: bool, cx: &mut App) -> Value {
    if fixture {
        let client = cx.global::<crate::actions::Controller>().client.clone();
        crate::service_adapter::probe::dynamic_island_lyrics(&client, open);
    }
    preferences::change(cx, |p| p.taskbar_lyric.enabled = open);
    cx.defer(sync);
    json!({"requested": open, "motion_fixture": fixture && open})
}

#[cfg(feature = "native-probe")]
pub(super) fn probe_state(cx: &mut App) -> Value {
    let (requested, generation, layout, bounds, anchor_right, handle, status) = {
        let manager = cx.global::<Manager>();
        (
            manager.requested,
            manager.generation,
            manager.layout.clone(),
            manager.bounds,
            manager.anchor_right,
            manager.handle,
            if manager.handle.is_some() {
                "visible"
            } else if manager.scan.is_some() || manager.opening.is_some() {
                "scanning"
            } else if manager.retry.is_some() {
                "waiting_to_retry"
            } else {
                "closed"
            },
        )
    };
    let hwnd = handle.and_then(|handle| {
        handle
            .update(cx, |_, window, _| {
                crate::platform::win32_window_handle(window)
                    .ok()
                    .map(|handle| handle.hwnd.get() as usize)
            })
            .ok()
            .flatten()
    });
    let view = handle.and_then(|handle| handle.read(cx).ok().map(TaskbarLyric::probe_state));
    let native = hwnd.and_then(|hwnd| native::inspect(hwnd as isize).as_object().cloned());
    json!({
        "requested": requested,
        "generation": generation,
        "status": status,
        "layout": layout,
        "bounds": bounds,
        "anchor_right": anchor_right,
        "hwnd": hwnd,
        "view": view,
        "native": native,
    })
}

pub(super) fn sync(cx: &mut App) {
    let enabled = cx.global::<Preferences>().taskbar_lyric.enabled;
    let mut manager = std::mem::take(cx.global_mut::<Manager>());
    if manager.released {
        cx.set_global(manager);
        return;
    }
    manager.requested = enabled;
    if !enabled {
        manager.generation = manager.generation.wrapping_add(1);
        manager.retries = 0;
        manager.opening = None;
        manager.scan = None;
        manager.poll = None;
        manager.refresh = None;
        manager.retry = None;
        if let Some(scanner) = &mut manager.scanner {
            scanner.cancel();
        }
        if let Some(handle) = manager.handle.take() {
            close_window(handle, cx);
        }
        manager.layout = None;
        manager.bounds = None;
        manager.settings = None;
        cx.set_global(manager);
        return;
    }
    if manager.handle.is_some() {
        let settings = cx.global::<Preferences>().taskbar_lyric.clone();
        let layout_changed = manager.settings.as_ref().is_none_or(|old| {
            old.position != settings.position
                || old.auto_max_width != settings.auto_max_width
                || old.max_width != settings.max_width
                || old.left_margin != settings.left_margin
                || old.right_margin != settings.right_margin
        });
        if layout_changed && let Some(layout) = manager.layout.clone() {
            if let Err(error) = apply_layout(&layout, &mut manager, cx) {
                log::warn!("Cannot update taskbar lyric layout: {error:#}");
                if let Some(handle) = manager.handle.take() {
                    close_window(handle, cx);
                }
                manager.layout = None;
                manager.bounds = None;
                manager.settings = None;
                manager.poll = None;
                manager.refresh = None;
                retry_after_error(&mut manager, cx, &error);
            } else {
                manager.settings = Some(settings);
            }
        } else {
            manager.settings = Some(settings);
        }
    }
    if manager.handle.is_none()
        && manager.opening.is_none()
        && manager.scan.is_none()
        && manager.retry.is_none()
    {
        begin_scan(&mut manager, cx);
    }
    cx.set_global(manager);
}

fn begin_scan(manager: &mut Manager, cx: &mut App) {
    manager.generation = manager.generation.wrapping_add(1);
    manager.requested = true;
    let generation = manager.generation;
    let receiver = (|| -> Result<_> {
        if manager.scanner.is_none() {
            let client = cx.global::<crate::actions::Controller>().client.clone();
            manager.scanner = Some(Scanner::new(&client)?);
        }
        manager
            .scanner
            .as_mut()
            .context("UIA scanner unavailable")?
            .scan()
    })();
    let receiver = match receiver {
        Ok(receiver) => receiver,
        Err(error) => {
            log::warn!("Cannot start taskbar lyric discovery: {error:#}");
            manager.scanner.take();
            schedule_retry(manager, cx);
            return;
        }
    };
    manager.scan = Some(cx.spawn(async move |cx| {
        let result = receiver
            .recv()
            .await
            .unwrap_or_else(|_| Err(ScanFailure::Failed(anyhow::anyhow!("UIA scanner stopped"))));
        let disable_unsupported = cx.update(|cx| {
            let mut manager = std::mem::take(cx.global_mut::<Manager>());
            manager.scan = None;
            let mut disable_unsupported = false;
            if manager.requested && !manager.released && manager.generation == generation {
                match result {
                    Ok(layout) => {
                        if let Err(error) = open_window(layout, &mut manager, cx) {
                            log::warn!("Cannot open taskbar lyric window: {error:#}");
                            retry_after_error(&mut manager, cx, &error);
                        } else {
                            manager.retries = 0;
                        }
                    }
                    Err(ScanFailure::UnsupportedWindowsBuild(build)) => {
                        log::warn!(
                            "Taskbar lyrics require Windows 11 build 22000 or newer; found {build}"
                        );
                        disable_unsupported = true;
                    }
                    Err(ScanFailure::Failed(error)) => {
                        log::warn!("Taskbar lyric discovery failed: {error:#}");
                        if manager.requested && !manager.released {
                            schedule_retry(&mut manager, cx);
                        }
                    }
                }
            }
            cx.set_global(manager);
            disable_unsupported
        });
        if disable_unsupported {
            // Publish the preference only after restoring Manager; observers
            // may synchronously re-enter taskbar::sync.
            cx.update(|cx| preferences::change(cx, |p| p.taskbar_lyric.enabled = false));
        }
    }));
}

fn schedule_retry(manager: &mut Manager, cx: &mut App) {
    schedule_retry_after(manager, cx, Duration::ZERO);
}

fn retry_after_error(manager: &mut Manager, cx: &mut App, error: &anyhow::Error) {
    let minimum_delay = if error.is::<TaskbarSpaceUnavailable>() {
        Duration::from_secs(5)
    } else {
        Duration::ZERO
    };
    schedule_retry_after(manager, cx, minimum_delay);
}

fn schedule_retry_after(manager: &mut Manager, cx: &mut App, minimum_delay: Duration) {
    if manager.retry.is_some() || !manager.requested || manager.released {
        return;
    }
    manager.retries = manager.retries.saturating_add(1);
    let generation = manager.generation;
    let delay = retry_delay(manager.retries).max(minimum_delay);
    manager.retry = Some(cx.spawn(async move |cx| {
        cx.background_executor().timer(delay).await;
        cx.update(|cx| {
            let mut manager = std::mem::take(cx.global_mut::<Manager>());
            manager.retry = None;
            if manager.requested && !manager.released && manager.generation == generation {
                begin_scan(&mut manager, cx);
            }
            cx.set_global(manager);
        });
    }));
}

fn retry_delay(retries: u32) -> Duration {
    let exponent = retries.saturating_sub(1).min(4);
    Duration::from_secs(1u64 << exponent)
}

#[derive(Debug)]
struct TaskbarSpaceUnavailable;

impl std::fmt::Display for TaskbarSpaceUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("taskbar lyric has no usable taskbar space")
    }
}

impl std::error::Error for TaskbarSpaceUnavailable {}

fn choose_space(layout: &Layout, preference: TaskbarLyricPosition) -> Option<(Rect, bool)> {
    let left = layout.left;
    let right = layout.right;
    let selected = match preference {
        TaskbarLyricPosition::Left if left.width > 0 => Some((left, false)),
        TaskbarLyricPosition::Right if right.width > 0 => Some((right, true)),
        TaskbarLyricPosition::Auto if layout.is_centered => {
            if left.width >= right.width {
                Some((left, false))
            } else {
                Some((right, true))
            }
        }
        TaskbarLyricPosition::Auto if right.width > 0 => Some((right, true)),
        _ => None,
    };
    selected.filter(|(rect, _)| rect.width > 0).or({
        if right.width > 0 {
            Some((right, true))
        } else if left.width > 0 {
            Some((left, false))
        } else {
            None
        }
    })
}

fn placement(
    layout: &Layout,
    preferences: &preferences::TaskbarLyricSettings,
) -> Result<(Rect, bool)> {
    let (area, right) = choose_space(layout, preferences.position)
        .ok_or_else(|| anyhow::anyhow!(TaskbarSpaceUnavailable))?;
    let scale = layout.dpi as f32 / 96.;
    ensure!(scale.is_finite() && scale > 0., "taskbar DPI is invalid");
    let left_margin = (preferences.left_margin * scale).round() as i32;
    let right_margin = (preferences.right_margin * scale).round() as i32;
    let x = area.x.saturating_add(left_margin);
    let width = area
        .width
        .saturating_sub(left_margin)
        .saturating_sub(right_margin);
    if width as f32 / scale < 120. {
        return Err(TaskbarSpaceUnavailable.into());
    }
    let maximum = if preferences.auto_max_width {
        width
    } else {
        ((preferences.max_width * scale).round() as i32).min(width)
    };
    let origin_x = if right { x + width - maximum } else { x };
    Ok((
        Rect {
            x: origin_x,
            y: area.y,
            width: maximum,
            height: area.height,
        },
        right,
    ))
}

fn open_window(layout: Layout, manager: &mut Manager, cx: &mut App) -> Result<()> {
    let prefs = cx.global::<Preferences>().taskbar_lyric.clone();
    let (bounds, anchor_right) = placement(&layout, &prefs)?;
    let scale = layout.dpi as f32 / 96.;
    let client = cx.global::<crate::actions::Controller>().client.clone();
    let generation = manager.generation;
    let is_light = layout.is_light;
    let opening = cx.open_window(
        WindowOptions {
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            show: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(bounds.x as f32 / scale), px(bounds.y as f32 / scale)),
                size(
                    px(bounds.width as f32 / scale),
                    px(bounds.height as f32 / scale),
                ),
            ))),
            window_min_size: Some(size(px(1.), px(1.))),
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx| TaskbarLyric::new(client, anchor_right, is_light, window, cx))
        },
    );
    manager.opening = Some(cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let mut manager = std::mem::take(cx.global_mut::<Manager>());
            manager.opening = None;
            let current =
                manager.requested && !manager.released && manager.generation == generation;
            match opened {
                Ok(handle) if current => {
                    manager.handle = Some(handle);
                    manager.layout = Some(layout.clone());
                    manager.bounds = Some(bounds);
                    manager.settings = Some(prefs);
                    manager.anchor_right = anchor_right;
                    manager.retries = 0;
                    schedule_configure(handle, layout, bounds, generation, true, cx);
                }
                Ok(handle) => close_window(handle, cx),
                Err(error) if current => {
                    log::warn!("Cannot open taskbar lyric window: {error:#}");
                    retry_after_error(&mut manager, cx, &error);
                }
                Err(_) => {}
            }
            cx.set_global(manager);
        });
    }));
    Ok(())
}

fn apply_layout(layout: &Layout, manager: &mut Manager, cx: &mut App) -> Result<()> {
    let preferences = cx.global::<Preferences>().taskbar_lyric.clone();
    let (bounds, anchor_right) = placement(layout, &preferences)?;
    let Some(handle) = manager.handle else {
        return Ok(());
    };
    handle.update(cx, |this, window, cx| {
        if this.update_layout(anchor_right, layout.is_light, window.scale_factor(), cx) {
            cx.notify();
        }
        crate::platform::win32_window_handle(window).map(|handle| handle.hwnd.get())
    })??;
    manager.bounds = Some(bounds);
    manager.anchor_right = anchor_right;
    manager.settings = Some(preferences);
    manager.layout = Some(layout.clone());
    schedule_configure(
        handle,
        layout.clone(),
        bounds,
        manager.generation,
        false,
        cx,
    );
    Ok(())
}

/// HWND placement synchronously dispatches move/resize messages back into GPUI.
/// Run it after the current App update releases its RefCell borrow.
fn schedule_configure(
    handle: WindowHandle<TaskbarLyric>,
    layout: Layout,
    bounds: Rect,
    generation: u64,
    start_watchers: bool,
    cx: &mut App,
) {
    let mut app = cx.to_async();
    cx.foreground_executor()
        .spawn(async move {
            let configured = (|| -> Result<()> {
                let hwnd = handle.update(&mut app, |_, window, _| {
                    crate::platform::win32_window_handle(window).map(|handle| handle.hwnd.get())
                })??;
                ensure!(
                    layout::still_current(&layout),
                    "taskbar changed during taskbar lyric configuration"
                );
                native::configure(hwnd, &layout, bounds)?;
                ensure!(
                    native::alive(hwnd),
                    "taskbar lyric HWND was destroyed during setup"
                );
                Ok(())
            })();
            app.update(|cx| {
                let mut manager = std::mem::take(cx.global_mut::<Manager>());
                let is_current = manager.generation == generation
                    && manager
                        .handle
                        .is_some_and(|current| current.window_id() == handle.window_id());
                if !is_current {
                    close_window(handle, cx);
                } else if let Err(error) = configured {
                    log::warn!("Cannot configure taskbar lyric window: {error:#}");
                    manager.handle = None;
                    manager.poll = None;
                    manager.refresh = None;
                    close_window(handle, cx);
                    manager.layout = None;
                    manager.bounds = None;
                    manager.settings = None;
                    if manager.requested && !manager.released {
                        schedule_retry(&mut manager, cx);
                    }
                } else if start_watchers {
                    start_poll(&mut manager, cx);
                    start_refresh(&mut manager, cx);
                }
                cx.set_global(manager);
            });
        })
        .detach();
}

fn start_refresh(manager: &mut Manager, cx: &mut App) {
    let generation = manager.generation;
    manager.refresh = Some(cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let receiver = cx.update(|cx| {
                let mut manager = std::mem::take(cx.global_mut::<Manager>());
                let active =
                    manager.requested && !manager.released && manager.generation == generation;
                let receiver = active
                    .then(|| {
                        manager
                            .scanner
                            .as_mut()
                            .and_then(|scanner| scanner.scan().ok())
                    })
                    .flatten();
                if active && receiver.is_none() {
                    log::warn!("Cannot start taskbar lyric refresh; restarting the UIA worker");
                    if let Some(handle) = manager.handle.take() {
                        close_window(handle, cx);
                    }
                    manager.layout = None;
                    manager.bounds = None;
                    manager.settings = None;
                    manager.poll = None;
                    manager.refresh = None;
                    manager.scanner.take();
                    schedule_retry(&mut manager, cx);
                }
                cx.set_global(manager);
                receiver
            });
            let Some(receiver) = receiver else { break };
            let result = receiver.recv().await;
            cx.update(|cx| {
                let mut manager = std::mem::take(cx.global_mut::<Manager>());
                if manager.requested
                    && !manager.released
                    && manager.generation == generation
                    && let Ok(Ok(layout)) = result
                {
                    if manager
                        .layout
                        .as_ref()
                        .is_none_or(|current| !current.same_presentation(&layout))
                    {
                        match apply_layout(&layout, &mut manager, cx) {
                            Ok(()) => {}
                            Err(error) => {
                                log::warn!("Cannot refresh taskbar lyric placement: {error:#}");
                                if let Some(handle) = manager.handle.take() {
                                    close_window(handle, cx);
                                }
                                manager.layout = None;
                                manager.bounds = None;
                                manager.settings = None;
                                manager.poll = None;
                                manager.refresh = None;
                                retry_after_error(&mut manager, cx, &error);
                            }
                        }
                    } else {
                        // AutomationIds are probe evidence, not window geometry.
                        // Retain the fresh scan without forcing a reconfigure.
                        manager.layout = Some(layout);
                    }
                }
                cx.set_global(manager);
            });
        }
    }));
}

fn next_poll_interval(stable_ticks: u8) -> Duration {
    match stable_ticks {
        0..=7 => Duration::from_millis(250),
        8..=15 => Duration::from_millis(500),
        _ => Duration::from_secs(1),
    }
}

fn start_poll(manager: &mut Manager, cx: &mut App) {
    let Some(handle) = manager.handle else { return };
    let generation = manager.generation;
    manager.poll = Some(cx.spawn(async move |cx| {
        let mut stable_ticks: u8 = 0;
        loop {
            cx.background_executor()
                .timer(next_poll_interval(stable_ticks))
                .await;
            let target = cx.update(|cx| {
                let (requested, released, current_generation, anchor_right, layout) = {
                    let manager = cx.global::<Manager>();
                    (
                        manager.requested,
                        manager.released,
                        manager.generation,
                        manager.anchor_right,
                        manager.layout.clone(),
                    )
                };
                if !requested || released || current_generation != generation {
                    return None;
                }
                let layout = layout?;
                let hwnd = handle
                    .update(cx, |_, window, _| {
                        crate::platform::win32_window_handle(window).map(|handle| handle.hwnd.get())
                    })
                    .ok()?
                    .ok()?;
                if !layout::still_current(&layout) {
                    return None;
                }
                Some((hwnd, anchor_right, layout))
            });
            let valid = target.and_then(|(hwnd, anchor_right, layout)| {
                if let Err(error) = native::sync_z_order(hwnd, layout.taskbar) {
                    log::warn!("Cannot synchronize taskbar lyric z-order: {error:#}");
                    return None;
                }
                let taskbar_light = layout::taskbar_is_light();
                cx.update(|cx| {
                    let manager = cx.global::<Manager>();
                    if !manager.requested
                        || manager.released
                        || manager.generation != generation
                        || !manager
                            .handle
                            .is_some_and(|current| current.window_id() == handle.window_id())
                    {
                        return None;
                    }
                    let mut layout_changed = false;
                    let _ = handle.update(cx, |this, window, cx| {
                        if this.update_layout(
                            anchor_right,
                            taskbar_light,
                            window.scale_factor(),
                            cx,
                        ) {
                            layout_changed = true;
                            cx.notify();
                        }
                    });
                    Some(layout_changed)
                })
            });
            if let Some(layout_changed) = valid {
                if layout_changed {
                    stable_ticks = 0;
                } else {
                    stable_ticks = stable_ticks.saturating_add(1);
                }
                continue;
            }
            if valid.is_none() {
                cx.update(|cx| {
                    let mut manager = std::mem::take(cx.global_mut::<Manager>());
                    if manager.generation == generation && manager.requested && !manager.released {
                        manager.poll = None;
                        manager.refresh = None;
                        manager.retry = None;
                        if let Some(handle) = manager.handle.take() {
                            close_window(handle, cx);
                        }
                        manager.layout = None;
                        manager.bounds = None;
                        manager.settings = None;
                        schedule_retry(&mut manager, cx);
                    }
                    cx.set_global(manager);
                });
                break;
            }
        }
    }));
}

fn close_window(handle: WindowHandle<TaskbarLyric>, cx: &mut App) {
    let hwnd = handle
        .update(cx, |this, window, _cx| {
            this.release();
            crate::platform::win32_window_handle(window).map(|handle| handle.hwnd.get())
        })
        .ok()
        .and_then(Result::ok);
    let mut app = cx.to_async();
    cx.foreground_executor()
        .spawn(async move {
            if let Some(hwnd) = hwnd
                && handle
                    .update(&mut app, |_, window, _| {
                        crate::platform::win32_window_handle(window).map(|handle| handle.hwnd.get())
                    })
                    .is_ok_and(|current| current.is_ok_and(|current| current == hwnd))
            {
                native::hide(hwnd);
                native::detach(hwnd);
            }
            let _ = handle.update(&mut app, |_, window, _| window.remove_window());
        })
        .detach();
}

pub(super) fn closed(id: gpui_kit::WindowId, released: bool, cx: &mut App) {
    let mut manager = std::mem::take(cx.global_mut::<Manager>());
    let matches = manager
        .handle
        .is_some_and(|handle| handle.window_id() == id);
    let disable_preference = matches && !released && manager.requested;
    if matches {
        manager.handle = None;
        manager.opening = None;
        manager.poll = None;
        manager.refresh = None;
        manager.retry = None;
        manager.layout = None;
        manager.bounds = None;
        manager.settings = None;
        manager.generation = manager.generation.wrapping_add(1);
        manager.retries = 0;
    }
    cx.set_global(manager);
    if disable_preference {
        preferences::change(cx, |p| p.taskbar_lyric.enabled = false);
    }
}

pub(super) fn release(cx: &mut App) {
    let mut manager = std::mem::take(cx.global_mut::<Manager>());
    if !manager.released {
        manager.released = true;
        manager.requested = false;
        manager.generation = manager.generation.wrapping_add(1);
        manager.retries = 0;
        manager.opening = None;
        manager.scan = None;
        manager.poll = None;
        manager.refresh = None;
        manager.retry = None;
        if let Some(scanner) = &mut manager.scanner {
            scanner.cancel();
        }
        if let Some(handle) = manager.handle.take() {
            close_window(handle, cx);
        }
    }
    let scanner = manager.scanner.take();
    cx.set_global(manager);
    drop(scanner);
}
#[cfg(test)]
mod tests {
    use super::{
        layout::{Layout, Rect},
        placement,
        view::shape_width,
    };
    use crate::preferences::{self, TaskbarLyricPosition};
    use std::time::Duration;

    fn layout() -> Layout {
        Layout {
            taskbar: 1,
            explorer_pid: 2,
            dpi: 96,
            build: 26100,
            taskbar_rect: Rect {
                x: 0,
                y: 1392,
                width: 2560,
                height: 48,
            },
            left: Rect {
                x: 0,
                y: 1392,
                width: 1000,
                height: 48,
            },
            right: Rect {
                x: 1600,
                y: 1392,
                width: 800,
                height: 48,
            },
            is_centered: true,
            is_light: true,
            automation_ids: Vec::new(),
        }
    }

    #[test]
    fn automatic_width_uses_the_larger_centered_taskbar_space() {
        let (bounds, right) = placement(&layout(), &preferences::TaskbarLyricSettings::default())
            .expect("a free taskbar area");
        assert!(!right);
        assert_eq!(
            bounds,
            Rect {
                x: 0,
                y: 1392,
                width: 1000,
                height: 48
            }
        );
    }

    #[test]
    fn fixed_width_and_margins_preserve_the_right_anchor() {
        let settings = preferences::TaskbarLyricSettings {
            position: TaskbarLyricPosition::Right,
            auto_max_width: false,
            max_width: 400.,
            left_margin: 20.,
            right_margin: 30.,
            ..Default::default()
        };
        let (bounds, right) = placement(&layout(), &settings).expect("right taskbar area");
        assert!(right);
        assert_eq!(
            bounds,
            Rect {
                x: 1970,
                y: 1392,
                width: 400,
                height: 48
            }
        );
    }

    #[test]
    fn taskbar_content_shrink_has_a_minimum_clickable_width() {
        assert_eq!(shape_width(400., 40., true), 120.);
        assert_eq!(shape_width(400., 260., true), 260.);
        assert_eq!(shape_width(400., 600., true), 400.);
        assert_eq!(shape_width(400., 120., false), 400.);
    }

    #[test]
    fn transient_scan_retry_backoff_is_bounded() {
        assert_eq!(super::retry_delay(1), Duration::from_secs(1));
        assert_eq!(super::retry_delay(2), Duration::from_secs(2));
        assert_eq!(super::retry_delay(5), Duration::from_secs(16));
        assert_eq!(super::retry_delay(100), Duration::from_secs(16));
    }

    #[test]
    fn taskbar_poll_backs_off_once_layout_is_stable() {
        assert_eq!(super::next_poll_interval(0), Duration::from_millis(250));
        assert_eq!(super::next_poll_interval(7), Duration::from_millis(250));
        assert_eq!(super::next_poll_interval(8), Duration::from_millis(500));
        assert_eq!(super::next_poll_interval(15), Duration::from_millis(500));
        assert_eq!(super::next_poll_interval(16), Duration::from_secs(1));
        assert_eq!(super::next_poll_interval(255), Duration::from_secs(1));
    }
}

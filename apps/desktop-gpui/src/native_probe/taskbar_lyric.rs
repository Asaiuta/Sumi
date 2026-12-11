//! Opt-in feasibility window. Reads live client playback when no fixture is
//! requested; it has no user settings or normal-product entry point.
mod layout;
mod native;
mod view;

use anyhow::{Result, ensure};
use gpui_kit::*;
use layout::{Layout, Rect};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use view::ProbeView;

type ScanResult = std::result::Result<Layout, String>;
struct Job {
    cancelled: Arc<AtomicBool>,
    reply: async_channel::Sender<ScanResult>,
}

/// COM stays on this worker. Closing cancels the current request; shutdown wakes
/// the idle receive and joins. UIA timeouts apply per transaction, not per scan.
struct Scanner {
    sender: mpsc::Sender<Job>,
    thread: Option<JoinHandle<()>>,
    current: Option<Arc<AtomicBool>>,
}
impl Scanner {
    fn new() -> Result<Self> {
        let (sender, receiver) = mpsc::channel::<Job>();
        let thread = thread::Builder::new()
            .name("sumi-taskbar-probe-uia".into())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    let result = layout::scan(&job.cancelled).map_err(|e| format!("{e:#}"));
                    let _ = job.reply.try_send(result);
                }
            })?;
        Ok(Self {
            sender,
            thread: Some(thread),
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
        // Disconnect before join so a worker parked in recv can terminate.
        let (replacement, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.sender, replacement));
        if let Some(worker) = self.thread.take()
            && worker.join().is_err()
        {
            log::error!("Taskbar probe scan worker panicked");
        }
    }
}

#[derive(Default)]
struct Controller {
    generation: u64,
    requested: bool,
    motion_fixture: bool,
    status: &'static str,
    error: Option<String>,
    overlay: Option<WindowHandle<ProbeView>>,
    scanner: Option<Scanner>,
    scan: Option<Task<()>>,
    poll: Option<Task<()>>,
    layout: Option<Layout>,
    bounds: Option<Rect>,
    receipt: Value,
    rebinds: u8,
}
impl Global for Controller {}

pub(super) fn init(cx: &mut App) {
    cx.set_global(Controller {
        status: "closed",
        ..Default::default()
    });
    cx.on_app_quit(|cx| {
        let (handle, scanner) = {
            let owner = cx.global_mut::<Controller>();
            owner.requested = false;
            owner.scan = None;
            owner.poll = None;
            (owner.overlay.take(), owner.scanner.take())
        };
        // Acquire while App updates are still allowed. The quit future runs on
        // this foreground thread before GPUI tears down its native windows.
        let hwnd = handle.and_then(|h| raw_app(h, cx).ok());
        async move {
            if let Some(hwnd) = hwnd {
                native::hide(hwnd);
                native::detach(hwnd);
            }
            drop(scanner);
        }
    })
    .detach();
}

pub(super) fn command(open: bool, motion_fixture: bool, cx: &mut App) -> Value {
    // Visual commands arrive inside the main window update. Opening or removing
    // another GPUI window must wait until that update has returned.
    cx.defer(move |cx| {
        stop(cx);
        if open {
            let owner = cx.global_mut::<Controller>();
            owner.requested = true;
            owner.motion_fixture = motion_fixture;
            owner.rebinds = 0;
            start(cx);
        }
    });
    json!({
        "requested": open,
        "motion_fixture": open && motion_fixture,
        "uses_real_playback_when_fixture_is_false": true,
    })
}

fn stop(cx: &mut App) {
    let handle = {
        let owner = cx.global_mut::<Controller>();
        owner.generation += 1;
        owner.requested = false;
        owner.scan = None;
        owner.poll = None;
        if let Some(scanner) = &mut owner.scanner {
            scanner.cancel();
        }
        owner.status = "closed";
        owner.layout = None;
        owner.bounds = None;
        owner.receipt = Value::Null;
        owner.error = None;
        owner.overlay.take()
    };
    if let Some(handle) = handle {
        close_app(handle, cx);
    }
}

fn current(generation: u64, cx: &App) -> bool {
    let owner = cx.global::<Controller>();
    owner.requested && owner.generation == generation
}

fn start(cx: &mut App) {
    let (generation, motion_fixture) = {
        let owner = cx.global_mut::<Controller>();
        owner.status = "scanning";
        owner.error = None;
        (owner.generation, owner.motion_fixture)
    };
    let task = cx.spawn(async move |cx| {
        for attempt in 0..3 {
            if attempt != 0 {
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
            let receiver = cx.update(|cx| -> Result<_> {
                ensure!(current(generation, cx), "probe request cancelled");
                let owner = cx.global_mut::<Controller>();
                if owner.scanner.is_none() {
                    owner.scanner = Some(Scanner::new()?);
                }
                owner.scanner.as_mut().unwrap().scan()
            });
            let result = match receiver {
                Ok(receiver) => receiver
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err("scan worker stopped".into())),
                Err(error) => Err(format!("{error:#}")),
            };
            if !cx.update(|cx| current(generation, cx)) {
                return;
            }
            let result = result.map_err(anyhow::Error::msg).and_then(|layout| {
                let (bounds, anchor_right) = placement(&layout)?;
                Ok((layout, bounds, anchor_right))
            });
            match result {
                Ok((layout, bounds, anchor_right)) => {
                    open(generation, layout, bounds, anchor_right, motion_fixture, cx);
                    return;
                }
                Err(error) => cx.update(|cx| {
                    let owner = cx.global_mut::<Controller>();
                    owner.error = Some(format!("{error:#}"));
                    owner.status = if attempt == 2 {
                        "unavailable"
                    } else {
                        "retrying"
                    };
                }),
            }
        }
    });
    cx.global_mut::<Controller>().scan = Some(task);
}

/// Match SPlayer's automatic side selection, using a fixed 400 DIP cap for this
/// feasibility fixture. Content-shaped hit testing is a separate acceptance gate.
fn placement(layout: &Layout) -> Result<(Rect, bool)> {
    let right = if layout.is_centered {
        layout.right.width > layout.left.width
    } else {
        layout.right.width > 0
    };
    let available = if right { layout.right } else { layout.left };
    let scale = layout.dpi as f32 / 96.;
    ensure!(
        scale > 0. && available.width as f32 / scale >= 120.,
        "not enough taskbar space (120 DIP minimum)"
    );
    let width = available.width.min((400. * scale).round() as i32);
    Ok((
        Rect {
            x: available.x + if right { available.width - width } else { 0 },
            width,
            ..available
        },
        right,
    ))
}

fn raw(handle: WindowHandle<ProbeView>, cx: &mut impl AppContext) -> Result<isize> {
    handle.update(cx, |_, window, _| {
        crate::platform::win32_window_handle(window).map(|h| h.hwnd.get())
    })?
}

fn raw_app(handle: WindowHandle<ProbeView>, cx: &mut App) -> Result<isize> {
    handle.update(cx, |_, window, _| {
        crate::platform::win32_window_handle(window).map(|h| h.hwnd.get())
    })?
}

fn close_app(handle: WindowHandle<ProbeView>, cx: &mut App) {
    if let Ok(hwnd) = raw_app(handle, cx) {
        native::hide(hwnd);
        native::detach(hwnd);
    }
    let _ = handle.update(cx, |_, window, _| window.remove_window());
}

fn close(handle: WindowHandle<ProbeView>, cx: &mut AsyncApp) {
    if let Ok(hwnd) = raw(handle, cx) {
        native::hide(hwnd);
        native::detach(hwnd);
    }
    let _ = handle.update(cx, |_, window, _| window.remove_window());
}

fn open(
    generation: u64,
    layout: Layout,
    bounds: Rect,
    anchor_right: bool,
    motion_fixture: bool,
    cx: &mut AsyncApp,
) {
    let created = cx.update(|cx| -> Result<_> {
        ensure!(current(generation, cx), "probe request cancelled");
        let client = cx.global::<crate::actions::Controller>().client.clone();
        let scale = layout.dpi as f32 / 96.;
        let handle = cx.open_window(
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
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title("Sumi Taskbar Lyric PoC");
                cx.new(|cx| {
                    ProbeView::new(client, layout.is_light, anchor_right, motion_fixture, cx)
                })
            },
        )?;
        cx.global_mut::<Controller>().overlay = Some(handle);
        Ok(handle)
    });
    let configured = created.and_then(|handle| {
        let hwnd = raw(handle, cx)?;
        ensure!(
            layout::still_current(&layout),
            "taskbar changed before binding"
        );
        native::configure(hwnd, &layout, bounds)?;
        ensure!(
            native::alive(hwnd),
            "probe HWND was destroyed during configuration"
        );
        Ok((handle, native::inspect(hwnd)))
    });
    match configured {
        Ok((handle, receipt)) => {
            cx.update(|cx| {
                let owner = cx.global_mut::<Controller>();
                owner.status = "visible";
                owner.layout = Some(layout.clone());
                owner.bounds = Some(bounds);
                owner.receipt = receipt;
            });
            let poll = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if !cx.update(|cx| current(generation, cx)) {
                        break;
                    }
                    let checked = raw(handle, cx).and_then(|hwnd| {
                        ensure!(
                            layout::still_current(&layout),
                            "taskbar binding changed or disappeared"
                        );
                        native::sync_z_order(hwnd, layout.taskbar)?;
                        Ok(native::inspect(hwnd))
                    });
                    match checked {
                        Ok(receipt) => {
                            cx.update(|cx| cx.global_mut::<Controller>().receipt = receipt)
                        }
                        Err(error) => {
                            close(handle, cx);
                            cx.update(|cx| {
                                let owner = cx.global_mut::<Controller>();
                                owner.overlay = None;
                                owner.receipt = Value::Null;
                                owner.status = "binding_lost";
                                owner.error = Some(format!("{error:#}"));
                                owner.rebinds += 1;
                                // Bounded automatic recovery; an explicit open
                                // command starts a fresh attempt after exhaustion.
                                if owner.rebinds <= 3 {
                                    cx.defer(start);
                                }
                            });
                            break;
                        }
                    }
                }
            });
            cx.update(|cx| cx.global_mut::<Controller>().poll = Some(poll));
        }
        Err(error) => {
            let handle = cx.update(|cx| {
                let owner = cx.global_mut::<Controller>();
                owner.status = "failed";
                owner.error = Some(format!("{error:#}"));
                owner.overlay.take()
            });
            if let Some(handle) = handle {
                close(handle, cx);
            }
        }
    }
}

pub(super) fn snapshot(cx: &App) -> Value {
    let Some(owner) = cx.try_global::<Controller>() else {
        return Value::Null;
    };
    let view = owner
        .overlay
        .and_then(|h| h.read(cx).ok().map(ProbeView::snapshot));
    json!({
        "fixture": owner.motion_fixture, "reference": "SPlayer-Next a8716df8",
        "requested": owner.requested, "status": owner.status, "generation": owner.generation,
        "motion_fixture": owner.motion_fixture,
        "error": owner.error, "layout": owner.layout, "bounds": owner.bounds,
        "native": owner.receipt, "view": view, "rebinds": owner.rebinds,
        "limits": ["motion_fixture loops local timed lyrics; normal mode reads current client state", "buttons are visual probe counters only", "fixed width; no content shape", "retail Windows 11 and Explorer restart unverified"]
    })
}

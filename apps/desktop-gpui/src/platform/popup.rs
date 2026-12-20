//! Transient tray menu. Geometry is measured from installed Next 1.2.0 at 96 DPI:
//! p2-reference-01/04c (184x400 surface), 05/06 (144x80 child), manifest hashes.
//! Sumi omits two lyric rows and adds a third choice to each mode submenu.
use super::{
    native,
    tray::{self, Icon, MenuAction, MenuEntry, TrayState},
};
use crate::theme::tokens;
use anyhow::{Context as _, Result, ensure};
use gpui_kit::{base::Button, prelude::FluentBuilder, *};
use std::{collections::HashMap, sync::Arc};

const ROOT_WIDTH: f32 = 184.;
const CHILD_WIDTH: f32 = 144.;
const ROW: f32 = 28.;
const PAD: f32 = 12.;
const SEPARATOR: f32 = 17.;
const SHADOW_X: f32 = 24.;
const SHADOW_TOP: f32 = 12.;
const SHADOW_BOTTOM: f32 = 36.;

#[derive(Default)]
struct PopupController {
    window: Option<WindowHandle<TrayPopup>>,
    opening: Option<Task<()>>,
    generation: u64,
}
impl Global for PopupController {}

pub fn open(state: TrayState, x: i32, y: i32, cx: &mut App) {
    if cx.try_global::<PopupController>().is_none() {
        cx.set_global(PopupController::default());
        cx.on_window_closed(|cx, id| {
            if cx
                .global::<PopupController>()
                .window
                .is_some_and(|w| w.window_id() == id)
            {
                cx.global_mut::<PopupController>().window = None;
            }
        })
        .detach();
    }
    close_with_reason(cx, "reopen");
    if let Err(error) = open_inner(state, x, y, cx) {
        close_with_reason(cx, "open failed");
        log::error!("Cannot open tray popup: {error:#}");
    }
}

pub fn close(cx: &mut App) {
    close_with_reason(cx, "owner request");
}

fn close_with_reason(cx: &mut App, reason: &'static str) {
    if cx.try_global::<PopupController>().is_none() {
        return;
    }
    let window = {
        let owner = cx.global_mut::<PopupController>();
        owner.generation = owner.generation.wrapping_add(1);
        owner.opening = None;
        owner.window.take()
    };
    if let Some(window) = window {
        log::debug!("Tray popup {:?} close: {reason}", window.window_id());
    }
    if let Some(window) = window
        && let Err(error) = window.update(cx, |_, window, _| window.remove_window())
    {
        // The typed window no longer exists in GPUI; its platform window is
        // already being released. Never touch a potentially recycled HWND.
        log::debug!("Tray popup was already closed: {error:#}");
    }
}

fn close_if(id: WindowId, reason: &'static str, cx: &mut App) {
    if cx
        .try_global::<PopupController>()
        .is_some_and(|owner| owner.window.is_some_and(|w| w.window_id() == id))
    {
        close_with_reason(cx, reason);
    }
}

fn native_active(window: &Window) -> bool {
    super::win32_window_handle(window)
        .is_ok_and(|handle| native::popup_is_foreground(handle.hwnd.get()))
}

fn open_inner(state: TrayState, x: i32, y: i32, cx: &mut App) -> Result<()> {
    let monitor = native::popup_monitor(x, y)?;
    let display = cx
        .displays()
        .into_iter()
        .find(|d| u64::from(d.id()) == monitor.id)
        .context("tray monitor is not available to GPUI")?;
    // WindowsDisplay uses the same HMONITOR and converts screen origins by its
    // own monitor scale. Derive that scale from physical/logical monitor widths.
    let scale =
        (monitor.bounds[2] - monitor.bounds[0]) as f32 / f32::from(display.bounds().size.width);
    ensure!(
        scale.is_finite() && scale > 0.,
        "invalid tray display scale"
    );
    let entries = tray::menu_model(&state);
    let widths = menu_widths(&entries, cx);
    let layout = Layout::new(
        monitor.work,
        monitor.point,
        scale,
        menu_height(&entries),
        widths,
    )?;
    let dark = native::dark_menu_icons();
    let icons = Icon::ALL
        .into_iter()
        .map(|icon| {
            // These are bundled 100px PNGs. Opening a native menu on the UI
            // thread must never wait for the background artwork budget.
            let pixels = ::image::load_from_memory_with_format(
                tray::icon_bytes(icon, dark),
                ::image::ImageFormat::Png,
            )?
            .thumbnail(64, 64)
            .into_rgba8();
            Ok((icon, crate::image_decode::render_image(pixels)))
        })
        .collect::<Result<HashMap<_, _>>>()?;
    let bounds = Bounds::new(
        point(
            px(layout.rect[0] as f32 / scale),
            px(layout.rect[1] as f32 / scale),
        ),
        size(
            px((layout.rect[2] - layout.rect[0]) as f32 / scale),
            px((layout.rect[3] - layout.rect[1]) as f32 / scale),
        ),
    );
    let generation = cx.global::<PopupController>().generation;
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: Some(display.id()),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            show: false,
            is_resizable: false,
            is_movable: false,
            is_minimizable: false,
            window_min_size: Some(size(px(1.), px(1.))),
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| TrayPopup::new(entries, icons, layout, dark, window, cx)),
    );
    let task = cx.spawn(async move |cx| {
        let opened = opening.await;
        let ready = cx.update(|cx| {
            let current = cx
                .try_global::<PopupController>()
                .is_some_and(|owner| owner.generation == generation);
            if current {
                cx.global_mut::<PopupController>().opening = None;
            }
            let handle = match opened {
                Ok(handle) if current => handle,
                Ok(handle) => {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                    return None;
                }
                Err(error) if current => {
                    close_with_reason(cx, "open failed");
                    log::error!("Cannot open tray popup: {error:#}");
                    return None;
                }
                Err(_) => return None,
            };
            cx.global_mut::<PopupController>().window = Some(handle);
            match handle.update(cx, |view, window, _| -> Result<_> {
                let handle = super::win32_window_handle(window)
                    .map_err(|error| anyhow::anyhow!("Cannot borrow popup HWND: {error:#}"))?;
                Ok((handle.hwnd.get(), view.layout.rect))
            }) {
                Ok(Ok((hwnd, rect))) => Some((handle, hwnd, rect)),
                Ok(Err(error)) | Err(error) => {
                    log::error!("Cannot open tray popup: {error:#}");
                    close_if(handle.window_id(), "open failed", cx);
                    None
                }
            }
        });
        let Some((handle, hwnd, rect)) = ready else {
            return;
        };
        // A reopen may already have closed this handle. Never operate on its
        // recycled numeric HWND, and never let an old request close a new popup.
        if handle.update(cx, |_, _, _| ()).is_err() {
            return;
        }
        let result = native::show_popup(hwnd, rect);
        if let Err(error) = result {
            log::error!("Cannot activate tray popup: {error:#}");
            cx.update(|cx| close_if(handle.window_id(), "native activation failed", cx));
            return;
        }
        let _ = handle.update(cx, |view, window, cx| {
            view.armed = true;
            // WM_ACTIVATE queues an executor task before updating GPUI's
            // active cache. Native show success arms dismissal; cached false
            // is not a deactivation. Check current native truth for the race
            // where another process has already taken foreground back.
            let active = native_active(window);
            log::debug!(
                "Tray popup {:?} armed: native={active}, cached={}",
                handle.window_id(),
                window.is_window_active()
            );
            if active {
                window.focus(&view.focus, cx);
                window.refresh();
            } else {
                view.dismiss(window, cx, None, "foreground lost after native show");
            }
        });
    });
    cx.global_mut::<PopupController>().opening = Some(task);
    Ok(())
}

fn menu_height(entries: &[MenuEntry]) -> f32 {
    PAD * 2.
        + entries
            .iter()
            .map(|entry| match entry {
                MenuEntry::Item(_) => ROW,
                MenuEntry::Separator => SEPARATOR,
            })
            .sum::<f32>()
}

/// Measure once when opening; keep the reference's minimum sizes and reserve
/// space for icon/radio/arrow columns. User track titles may still ellipsize.
fn menu_widths(entries: &[MenuEntry], cx: &App) -> [f32; 2] {
    fn width(entries: &[MenuEntry], minimum: f32, cx: &App) -> f32 {
        entries
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Item(item) => Some(item),
                MenuEntry::Separator => None,
            })
            .fold(minimum, |width, item| {
                let text = item.label.to_string();
                let runs =
                    crate::typography::runs(&text, font("Segoe UI"), rgb(tokens::BLACK).into());
                let line = WindowTextSystem::new(cx.text_system().clone()).shape_line(
                    text.into(),
                    px(12.),
                    &runs,
                    None,
                );
                let columns = 40.
                    + 16.
                    + 12.
                    + if item.radio { 28. } else { 0. }
                    + if item.children.is_empty() { 0. } else { 20. };
                width.max((f32::from(line.width) + columns).ceil())
            })
            .min(360.)
    }
    let child = entries
        .iter()
        .filter_map(|entry| match entry {
            MenuEntry::Item(item) => Some(width(&item.children, CHILD_WIDTH, cx)),
            MenuEntry::Separator => None,
        })
        .fold(CHILD_WIDTH, f32::max);
    [width(entries, ROOT_WIDTH, cx), child]
}

fn row_offset(entries: &[MenuEntry], index: usize) -> f32 {
    PAD + entries
        .iter()
        .take(index)
        .map(|entry| match entry {
            MenuEntry::Item(_) => ROW,
            MenuEntry::Separator => SEPARATOR,
        })
        .sum::<f32>()
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    rect: [i32; 4],
    root: Bounds<Pixels>,
    child_x: Pixels,
    child_left: bool,
    child_width: f32,
}
impl Layout {
    fn new(
        work: [i32; 4],
        anchor: [i32; 2],
        scale: f32,
        root_height: f32,
        widths: [f32; 2],
    ) -> Result<Self> {
        let [root, child] = widths;
        let width = ((root + child + SHADOW_X * 2.) * scale).ceil() as i32;
        let height = ((root_height + SHADOW_TOP + SHADOW_BOTTOM) * scale).ceil() as i32;
        ensure!(
            work[2] - work[0] >= width && work[3] - work[1] >= height,
            "display work area is too small for tray menu"
        );
        let root_width = (root * scale).round() as i32;
        let inset = (SHADOW_X * scale).round() as i32;
        let root_left = anchor[0].clamp(work[0] + inset, work[2] - root_width - inset);
        let child_left = root_left + root_width + (child * scale).ceil() as i32 + inset > work[2];
        let root_x = SHADOW_X + if child_left { child } else { 0. };
        let x = (root_left - (root_x * scale).round() as i32).clamp(work[0], work[2] - width);
        let y = (anchor[1] - ((root_height + SHADOW_TOP) * scale).round() as i32)
            .clamp(work[1], work[3] - height);
        Ok(Self {
            rect: [x, y, x + width, y + height],
            root: Bounds::new(
                point(px(root_x), px(SHADOW_TOP)),
                size(px(root), px(root_height)),
            ),
            child_x: px(if child_left {
                SHADOW_X
            } else {
                SHADOW_X + root
            }),
            child_left,
            child_width: child,
        })
    }
    fn child(&self, entries: &[MenuEntry], index: usize, children: &[MenuEntry]) -> Bounds<Pixels> {
        let height = menu_height(children);
        let top = f32::from(self.root.origin.y) + row_offset(entries, index) - PAD;
        let top = top
            .min(f32::from(self.root.bottom()) - height)
            .max(SHADOW_TOP);
        Bounds::new(
            point(self.child_x, px(top)),
            size(px(self.child_width), px(height)),
        )
    }
}

#[derive(Default, Debug, PartialEq)]
struct Navigation {
    active: Option<usize>,
    submenu: Option<usize>,
    child_active: Option<usize>,
    in_child: bool,
}
impl Navigation {
    fn children<'a>(&self, entries: &'a [MenuEntry]) -> &'a [MenuEntry] {
        match self.submenu.and_then(|i| entries.get(i)) {
            Some(MenuEntry::Item(item)) => &item.children,
            _ => &[],
        }
    }
    fn hover(&mut self, entries: &[MenuEntry], child: bool, index: usize) {
        let source = if child {
            self.children(entries)
        } else {
            entries
        };
        let enabled = matches!(source.get(index), Some(MenuEntry::Item(item)) if item.enabled);
        if child {
            self.child_active = enabled.then_some(index);
            self.in_child = true;
        } else {
            self.active = enabled.then_some(index);
            self.submenu = match source.get(index) {
                Some(MenuEntry::Item(item)) if item.enabled && !item.children.is_empty() => {
                    Some(index)
                }
                _ => None,
            };
            self.child_active = None;
            self.in_child = false;
        }
    }
    fn step(&mut self, entries: &[MenuEntry], forward: bool) {
        let source = if self.in_child {
            self.children(entries)
        } else {
            entries
        };
        let next = next_enabled(
            source,
            if self.in_child {
                self.child_active
            } else {
                self.active
            },
            forward,
        );
        if self.in_child {
            self.child_active = next;
        } else {
            self.active = next;
            self.submenu = None;
            self.child_active = None;
        }
    }
    fn enter(&mut self, entries: &[MenuEntry]) -> Option<MenuAction> {
        let source = if self.in_child {
            self.children(entries)
        } else {
            entries
        };
        let index = if self.in_child {
            self.child_active
        } else {
            self.active
        }?;
        let MenuEntry::Item(item) = source.get(index)? else {
            return None;
        };
        if !item.enabled {
            return None;
        }
        if !item.children.is_empty() {
            self.child_active = next_enabled(&item.children, None, true);
            self.submenu = Some(index);
            self.in_child = true;
            None
        } else {
            item.action
        }
    }
    fn back(&mut self) -> bool {
        if self.submenu.take().is_some() {
            self.child_active = None;
            self.in_child = false;
            true
        } else {
            false
        }
    }
}

fn next_enabled(entries: &[MenuEntry], active: Option<usize>, forward: bool) -> Option<usize> {
    let count = entries.len();
    if count == 0 {
        return None;
    }
    let start = active.unwrap_or(if forward { count - 1 } else { 0 });
    (1..=count)
        .map(|offset| {
            if forward {
                (start + offset) % count
            } else {
                (start + count - offset) % count
            }
        })
        .find(|&index| matches!(&entries[index], MenuEntry::Item(item) if item.enabled))
}

struct TrayPopup {
    entries: Vec<MenuEntry>,
    icons: HashMap<Icon, Arc<RenderImage>>,
    layout: Layout,
    palette: tokens::TrayColors,
    nav: Navigation,
    focus: FocusHandle,
    armed: bool,
    was_active: bool,
    closing: bool,
    _activation: Subscription,
}
impl TrayPopup {
    fn new(
        entries: Vec<MenuEntry>,
        icons: HashMap<Icon, Arc<RenderImage>>,
        layout: Layout,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title("Sumi Tray Menu");
        cx.on_release(|this, cx| {
            for (_, image) in this.icons.drain() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            let cached = window.is_window_active();
            let active = native_active(window);
            log::debug!(
                "Tray popup activation: cached={cached}, native={active}, armed={}, was_active={}",
                this.armed,
                this.was_active
            );
            if cached {
                this.was_active = true;
            }
            // Deferred initial inactive/active events can arrive after native
            // foreground has changed again. Close only on current native loss;
            // never interpret a stale inactive cache as a real outside click.
            if (this.armed || this.was_active) && !active {
                this.dismiss(
                    window,
                    cx,
                    None,
                    "native foreground lost at activation callback",
                );
            }
        });
        Self {
            entries,
            icons,
            layout,
            palette: tokens::TrayColors::new(dark),
            nav: Navigation::default(),
            focus: cx.focus_handle(),
            armed: false,
            was_active: false,
            closing: false,
            _activation: activation,
        }
    }
    fn dismiss(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        action: Option<MenuAction>,
        reason: &'static str,
    ) {
        if self.closing {
            return;
        }
        self.closing = true;
        let id = window.window_handle().window_id();
        App::defer(cx, move |cx| {
            close_if(id, reason, cx);
            if let Some(action) = action {
                cx.defer(move |cx| super::dispatch_menu(action, cx));
            }
        });
    }
    fn key(&mut self, key: &str, window: &Window, cx: &mut Context<Self>) {
        match key {
            "escape" => if !self.nav.back() { self.dismiss(window, cx, None, "escape"); },
            "tab" => self.dismiss(window, cx, None, "tab"),
            "up" | "down" => self.nav.step(&self.entries, key == "down"),
            "home" | "end" => {
                if self.nav.in_child { self.nav.child_active = None; } else { self.nav.active = None; }
                self.nav.step(&self.entries, key == "home");
            }
            "left" => { self.nav.back(); }
            "right" => {
                if !self.nav.in_child && self.nav.active.is_some_and(|i| matches!(&self.entries[i], MenuEntry::Item(item) if !item.children.is_empty())) {
                    self.nav.enter(&self.entries);
                }
            }
            "enter" | "space" => if let Some(action) = self.nav.enter(&self.entries) { self.dismiss(window, cx, Some(action), "keyboard action"); },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn surface(
        &self,
        entries: &[MenuEntry],
        child: bool,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = &self.palette;
        let mut surface = div()
            .id(if child { "tray-child" } else { "tray-root" })
            .role(Role::Menu)
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .py(px(PAD))
            .rounded(px(12.))
            .bg(rgb(colors.background))
            .shadow(vec![BoxShadow {
                color: crate::controls::tint(tokens::BLACK, 0.2),
                offset: point(px(0.), px(8.)),
                blur_radius: px(16.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .occlude();
        for (index, entry) in entries.iter().enumerate() {
            surface = surface.child(match entry {
                MenuEntry::Separator => div()
                    .h(px(SEPARATOR))
                    .flex_shrink_0()
                    .py(px(8.))
                    .child(div().h(px(1.)).w_full().bg(rgb(colors.separator)))
                    .into_any_element(),
                MenuEntry::Item(item) => {
                    let selected = if child {
                        self.nav.child_active == Some(index)
                    } else {
                        self.nav.active == Some(index)
                    };
                    let mut row = Button::new((
                        if child {
                            "tray-child-item"
                        } else {
                            "tray-item"
                        },
                        index,
                    ))
                    .role(Role::MenuItem)
                    .focusable(false)
                    .disabled(!item.enabled)
                    .h(px(ROW))
                    .w_full()
                    .flex_shrink_0()
                    .px(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .bg(rgb(if selected && item.enabled {
                        colors.hover
                    } else {
                        colors.background
                    }))
                    .text_color(rgb(if item.enabled {
                        colors.ink
                    } else {
                        colors.disabled
                    }))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.nav.hover(&this.entries, child, index);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.nav.hover(&this.entries, child, index);
                        if let Some(action) = this.nav.enter(&this.entries) {
                            this.dismiss(window, cx, Some(action), "pointer action");
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }));
                    if item.radio {
                        row = row.child(
                            div()
                                .size(px(16.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .size(px(14.))
                                        .rounded_full()
                                        .border(px(1.5))
                                        .border_color(rgb(if item.checked {
                                            colors.radio
                                        } else {
                                            colors.radio_unchecked
                                        }))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(item.checked, |e| {
                                            e.child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(rgb(colors.radio)),
                                            )
                                        }),
                                ),
                        );
                    }
                    if let Some(image) = self.icons.get(&item.icon) {
                        row = row.child(img(image.clone()).size(px(16.)).flex_shrink_0());
                    }
                    row = row.child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(item.label.to_string()),
                    );
                    if !item.children.is_empty() {
                        let left = self.layout.child_left;
                        let color = colors.disabled;
                        row = row.child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, _| {
                                    let center = bounds.center();
                                    let direction = if left { -1. } else { 1. };
                                    let mut path = PathBuilder::stroke(px(1.4));
                                    path.move_to(point(
                                        center.x - px(direction * 2.),
                                        center.y - px(3.),
                                    ));
                                    path.line_to(point(center.x + px(direction * 1.), center.y));
                                    path.line_to(point(
                                        center.x - px(direction * 2.),
                                        center.y + px(3.),
                                    ));
                                    if let Ok(path) = path.build() {
                                        window.paint_path(path, rgb(color));
                                    }
                                },
                            )
                            .w(px(8.))
                            .h(px(16.))
                            .flex_shrink_0(),
                        );
                    }
                    row.into_any_element()
                }
            });
        }
        surface.into_any_element()
    }
}
impl Render for TrayPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.layout.root;
        let child = self.nav.submenu.map(|index| {
            self.layout
                .child(&self.entries, index, self.nav.children(&self.entries))
        });
        let mut element = div()
            .id("tray-popup")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .font_family("Segoe UI")
            .text_size(px(12.))
            .line_height(px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key(&event.keystroke.key, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if !root.contains(&event.position)
                        && !child.is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        this.dismiss(window, cx, None, "outside surface click");
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.dismiss(window, cx, None, "right click")),
            )
            .child(self.surface(&self.entries, false, root, cx));
        if let Some(bounds) = child {
            element =
                element.child(self.surface(self.nav.children(&self.entries), true, bounds, cx));
        }
        element
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CHILD_WIDTH, Layout, MenuAction, MenuEntry, Navigation, ROOT_WIDTH, SHADOW_TOP, TrayState,
        menu_height, row_offset, tray,
    };
    use gpui_kit::px;
    fn entries() -> Vec<MenuEntry> {
        tray::menu_model(&TrayState {
            fm: false,
            heartbeat: false,
            title: String::new(),
            playing: false,
            liked: false,
            repeat: crate::service_adapter::state::RepeatMode::Off,
            shuffle: crate::service_adapter::state::ShuffleMode::Off,
            desktop_lyrics: false,
            dynamic_island: false,
            taskbar_lyrics: false,
        })
    }
    #[test]
    fn measured_rows_match_reference_after_explicit_design_omissions() {
        let entries = entries();
        assert_eq!(menu_height(&entries), 400.);
        assert_eq!(row_offset(&entries, 7), 186.);
        let MenuEntry::Item(item) = &entries[7] else {
            panic!()
        };
        assert_eq!(menu_height(&item.children), 80.);
    }
    #[test]
    fn keyboard_skips_disabled_rows_and_closes_child_before_root() {
        let entries = entries();
        let mut nav = Navigation::default();
        nav.step(&entries, true);
        assert_eq!(nav.active, Some(3));
        assert_eq!(nav.enter(&entries), Some(MenuAction::Previous));
        nav.hover(&entries, false, 7);
        assert_eq!(nav.enter(&entries), None);
        assert!(nav.in_child);
        nav.step(&entries, true);
        assert_eq!(
            nav.enter(&entries),
            Some(MenuAction::SetShuffle(
                crate::service_adapter::state::ShuffleMode::Off
            ))
        );
        assert!(nav.back());
        assert!(!nav.in_child && nav.submenu.is_none());
        assert!(!nav.back());
        nav.hover(&entries, false, 0);
        assert_eq!(nav.enter(&entries), None);
    }
    #[test]
    fn placement_keeps_both_surfaces_inside_negative_and_scaled_work_areas() {
        for scale in [1., 1.25, 1.5, 2.] {
            let work = [-2560, -300, 0, 1140];
            for anchor in [[-2540, -290], [-10, 1120], [-1280, 600]] {
                let layout =
                    Layout::new(work, anchor, scale, 372., [ROOT_WIDTH, CHILD_WIDTH]).unwrap();
                assert!(layout.rect[0] >= work[0] && layout.rect[1] >= work[1]);
                assert!(layout.rect[2] <= work[2] && layout.rect[3] <= work[3]);
                assert_eq!(layout.child_left, anchor[0] == -10);
                let entries = entries();
                let MenuEntry::Item(item) = &entries[7] else {
                    panic!()
                };
                let child = layout.child(&entries, 7, &item.children);
                assert!(child.origin.y >= px(SHADOW_TOP));
                assert!(child.bottom() <= layout.root.bottom());
                assert!(!child.intersects(&layout.root));
            }
        }
        assert!(
            Layout::new(
                [0, 0, 200, 200],
                [10, 10],
                1.,
                372.,
                [ROOT_WIDTH, CHILD_WIDTH]
            )
            .is_err()
        );
    }
}

//! Next menu presentation over native positioning and focus primitives.
use crate::controls::{reveal, tint};
use gpui_kit::{
    base::{Button, Popup, Positioner, motion::Presence},
    component::{Icon, Selectable},
    prelude::FluentBuilder,
    *,
};
use std::rc::Rc;

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Builder = Rc<dyn Fn(Menu, &mut Window, &mut App) -> Menu>;
#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    icon: Option<Box<Icon>>,
    disabled: bool,
    action: Option<Handler>,
}
impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            disabled: false,
            action: None,
        }
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(Box::new(icon));
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_click(
        mut self,
        action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some(Rc::new(action));
        self
    }
}
#[derive(Clone)]
enum Entry {
    Item(MenuItem),
    Label(SharedString),
    Separator,
}
#[derive(Clone)]
pub struct Menu {
    entries: Vec<Entry>,
    min_width: Pixels,
    cover_ink: Option<u32>,
}
impl FluentBuilder for Menu {}
impl Default for Menu {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            min_width: px(128.),
            cover_ink: None,
        }
    }
}
impl Menu {
    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Label(label.into()));
        self
    }
    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }
    pub fn min_w(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }
    pub fn cover(mut self, ink: u32) -> Self {
        self.cover_ink = Some(ink);
        self
    }
    fn enabled(&self, index: usize) -> bool {
        matches!(self.entries.get(index),Some(Entry::Item(item)) if !item.disabled)
    }
}
struct State {
    open: bool,
    menu: Menu,
    active: Option<usize>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    position: Point<Pixels>,
    trigger: Bounds<Pixels>,
}
impl State {
    fn new(cx: &mut App) -> Self {
        Self {
            open: false,
            menu: Menu::default(),
            active: None,
            focus: cx.focus_handle(),
            restore: None,
            position: Point::default(),
            trigger: Bounds::default(),
        }
    }
    fn show(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.restore = window.focused(cx);
        }
        self.menu = menu;
        self.open = true;
        self.active = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        if self.focus.contains_focused(window, cx) {
            if let Some(focus) = self.restore.take() {
                window.focus(&focus, cx);
            } else {
                window.blur(cx);
            }
        }
        cx.notify();
    }
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.menu.entries.len();
        let start = self
            .active
            .unwrap_or(if forward { count.saturating_sub(1) } else { 0 });
        for offset in 1..=count {
            let next = if forward {
                (start + offset) % count
            } else {
                (start + count - offset) % count
            };
            if self.menu.enabled(next) {
                self.active = Some(next);
                cx.notify();
                break;
            }
        }
    }
}
fn activate(
    state: &Entity<State>,
    index: usize,
    event: &ClickEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let action = {
        let s = state.read(cx);
        if !s.open {
            return;
        }
        match s.menu.entries.get(index) {
            Some(Entry::Item(item)) if !item.disabled => item.action.clone(),
            _ => return,
        }
    };
    state.update(cx, |s, cx| s.close(window, cx));
    if let Some(action) = action {
        action(event, window, cx);
    }
    cx.stop_propagation();
}
fn content(
    id: ElementId,
    state: &Entity<State>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let open = state.read(cx).open;
    let presence = Presence::new((id.clone(), "presence"), open)
        .transition(reveal(open))
        .sample(window, cx);
    if !presence.should_render() {
        return None;
    }
    let colors = crate::theme::colors(cx);
    let menu = state.read(cx).menu.clone();
    let ink = menu.cover_ink.unwrap_or(colors.ink);
    let cover = menu.cover_ink.is_some();
    let active = state.read(cx).active;
    let keyboard = state.clone();
    let outside = state.clone();
    let mut surface = div()
        .id((id, "content"))
        .role(Role::Menu)
        .track_focus(&state.read(cx).focus)
        .font(crate::theme::app_font(cx))
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(rgb(ink))
        .min_w(menu.min_width)
        .max_w(window.viewport_size().width - px(16.))
        .p(px(4.))
        .rounded(px(8.))
        .bg(if cover {
            tint(0, 0.55)
        } else {
            rgb(colors.bright).into()
        })
        .when(cover, |surface| {
            surface.border_1().border_color(tint(0xffffff, 0.1))
        })
        .shadow_lg()
        .flex()
        .flex_col()
        .relative()
        .top(px(6. * (1. - presence.progress)))
        .opacity(presence.progress)
        .occlude()
        .on_key_down(move |event, window, cx| {
            if !keyboard.read(cx).open {
                return;
            }
            match event.keystroke.key.as_str() {
                "escape" | "tab" => keyboard.update(cx, |s, cx| s.close(window, cx)),
                "down" => keyboard.update(cx, |s, cx| s.step(true, cx)),
                "up" => keyboard.update(cx, |s, cx| s.step(false, cx)),
                "home" | "end" => keyboard.update(cx, |s, cx| {
                    s.active = None;
                    s.step(event.keystroke.key == "home", cx)
                }),
                "enter" | "space" => {
                    let index = keyboard.read(cx).active;
                    if let Some(index) = index {
                        activate(&keyboard, index, &ClickEvent::default(), window, cx);
                    }
                }
                _ => return,
            }
            cx.stop_propagation();
        })
        .on_mouse_down_out(move |event, window, cx| {
            if !outside.read(cx).trigger.contains(&event.position) {
                outside.update(cx, |s, cx| s.close(window, cx));
            }
        });
    for (index, entry) in menu.entries.into_iter().enumerate() {
        surface = surface.child(match entry {
            Entry::Separator => div()
                .h(px(1.))
                .my(px(2.))
                .mx(px(6.))
                .bg(tint(ink, 0.1))
                .into_any_element(),
            Entry::Label(text) => div()
                .px(px(8.))
                .py(px(6.))
                .text_size(px(12.))
                .text_color(if cover {
                    tint(ink, 0.6)
                } else {
                    rgb(colors.muted).into()
                })
                .child(crate::typography::label(text))
                .into_any_element(),
            Entry::Item(item) => {
                let hover = state.clone();
                let click = state.clone();
                let disabled = item.disabled;
                Button::new(("menu-item", index))
                    .role(Role::MenuItem)
                    .disabled(disabled || !open)
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when(disabled, |e| e.opacity(0.4).cursor_default())
                    .bg(tint(
                        ink,
                        if active == Some(index) && !disabled {
                            if cover { 0.15 } else { 0.12 }
                        } else {
                            0.
                        },
                    ))
                    .on_hover(move |value, _, cx| {
                        hover.update(cx, |s, cx| {
                            if *value && s.open && !disabled {
                                s.active = Some(index);
                                cx.notify();
                            } else if !*value && s.active == Some(index) {
                                s.active = None;
                                cx.notify();
                            }
                        });
                    })
                    .on_click(move |event, window, cx| activate(&click, index, event, window, cx))
                    .when_some(item.icon, |e, icon| {
                        e.child((*icon).size(px(14.)).opacity(0.6))
                    })
                    .child(crate::typography::label(item.label))
                    .into_any_element()
            }
        });
    }
    Some(surface.into_any_element())
}

pub trait DropdownMenu: Styled + Selectable + InteractiveElement + IntoElement + 'static {
    fn bind_menu(self, handler: Handler) -> Self;
    fn dropdown_menu(
        mut self,
        builder: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> MenuTrigger<Self>
    where
        Self: Sized,
    {
        let id = self
            .interactivity()
            .element_id
            .clone()
            .expect("menu trigger needs a stable id");
        MenuTrigger {
            id,
            trigger: self,
            builder: Rc::new(builder),
            anchor: Anchor::TopLeft,
        }
    }
}
impl DropdownMenu for crate::controls::ActionButton {
    fn bind_menu(self, handler: Handler) -> Self {
        self.on_click(move |event, window, cx| handler(event, window, cx))
    }
}
impl DropdownMenu for gpui_kit::component::button::Button {
    fn bind_menu(self, handler: Handler) -> Self {
        self.on_click(move |event, window, cx| handler(event, window, cx))
    }
}
#[derive(IntoElement)]
pub struct MenuTrigger<T: DropdownMenu> {
    id: ElementId,
    trigger: T,
    builder: Builder,
    anchor: Anchor,
}
impl<T: DropdownMenu> MenuTrigger<T> {
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }
}
impl<T: DropdownMenu> RenderOnce for MenuTrigger<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state((self.id.clone(), "menu-state"), cx, |_, cx| State::new(cx));
        let click = state.clone();
        let bounds = state.clone();
        let builder = self.builder;
        let trigger = self
            .trigger
            .selected(state.read(cx).open)
            .bind_menu(Rc::new(move |_, window, cx| {
                if click.read(cx).open {
                    click.update(cx, |s, cx| s.close(window, cx));
                } else {
                    let menu = builder(Menu::default(), window, cx);
                    click.update(cx, |s, cx| s.show(menu, window, cx));
                }
                cx.stop_propagation();
            }));
        let popup = Popup::new((self.id.clone(), "menu-popup"), trigger)
            .offset(px(4.))
            .anchor(self.anchor);
        // Measure the stable trigger so a second click toggles instead of reopening
        // through the popup's outside-dismiss path.
        div()
            .relative()
            .child(
                popup.when_some(content(self.id, &state, window, cx), |p, content| {
                    p.content(content)
                }),
            )
            .child(
                canvas(
                    move |rect, _, cx| {
                        bounds.update(cx, |s, _| s.trigger = rect);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
    }
}

pub trait ContextMenuExt:
    StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static
{
    fn context_menu(
        mut self,
        builder: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> ContextMenu<Self>
    where
        Self: Sized,
    {
        let id = self
            .interactivity()
            .element_id
            .clone()
            .expect("context menu needs a stable row id");
        ContextMenu {
            id,
            trigger: self,
            builder: Rc::new(builder),
        }
    }
}
impl<T: StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static> ContextMenuExt
    for T
{
}
#[derive(IntoElement)]
pub struct ContextMenu<
    T: StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static,
> {
    id: ElementId,
    trigger: T,
    builder: Builder,
}
impl<T: StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static> RenderOnce
    for ContextMenu<T>
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state((self.id.clone(), "context-state"), cx, |_, cx| {
            State::new(cx)
        });
        let click = state.clone();
        let builder = self.builder;
        let trigger = self
            .trigger
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                let menu = builder(Menu::default(), window, cx);
                click.update(cx, |s, cx| {
                    s.position = event.position;
                    s.show(menu, window, cx);
                });
                cx.stop_propagation();
            });
        trigger.when_some(content(self.id, &state, window, cx), |trigger, content| {
            trigger.child(
                deferred(
                    Positioner::corner(Anchor::TopLeft, state.read(cx).position)
                        .margin(px(8.))
                        .occlude()
                        .child(content),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY),
            )
        })
    }
}

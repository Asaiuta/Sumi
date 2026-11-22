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
    submenu: Option<Menu>,
}
impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            disabled: false,
            action: None,
            submenu: None,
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
    pub fn submenu(mut self, menu: Menu) -> Self {
        self.submenu = Some(menu);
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
}
struct State {
    open: bool,
    menu: Menu,
    active: Option<usize>,
    submenu: Option<usize>,
    child_active: Option<usize>,
    in_child: bool,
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
            submenu: None,
            child_active: None,
            in_child: false,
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
        self.submenu = None;
        self.child_active = None;
        self.in_child = false;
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
        if self.in_child {
            if let Some(index) = self.submenu
                && let Some(menu) = self.menu.entries.get(index).and_then(|entry| match entry {
                    Entry::Item(item) => item.submenu.as_ref(),
                    _ => None,
                })
            {
                self.child_active = next_enabled(&menu.entries, self.child_active, forward);
            }
        } else {
            self.active = next_enabled(&self.menu.entries, self.active, forward);
            self.submenu = self.active.filter(|&index| {
                self.menu.entries.get(index).is_some_and(
                    |entry| matches!(entry, Entry::Item(item) if item.submenu.is_some()),
                )
            });
            self.child_active = None;
        }
        cx.notify();
    }
}
fn activate(
    state: &Entity<State>,
    index: usize,
    event: &ClickEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let (action, has_submenu) = {
        let s = state.read(cx);
        if !s.open {
            return;
        }
        match s.menu.entries.get(index) {
            Some(Entry::Item(item)) if !item.disabled => {
                (item.action.clone(), item.submenu.is_some())
            }
            _ => return,
        }
    };
    if has_submenu {
        state.update(cx, |s, cx| {
            s.submenu = Some(index);
            s.active = Some(index);
            s.in_child = true;
            if let Some(Entry::Item(item)) = s.menu.entries.get(index)
                && let Some(menu) = item.submenu.as_ref()
            {
                s.child_active = next_enabled(&menu.entries, None, true);
            }
            cx.notify();
        });
        cx.stop_propagation();
        return;
    }
    state.update(cx, |s, cx| s.close(window, cx));
    if let Some(action) = action {
        action(event, window, cx);
    }
    cx.stop_propagation();
}

fn activate_child(
    state: &Entity<State>,
    index: usize,
    event: &ClickEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let action = {
        let s = state.read(cx);
        let Some(parent) = s.submenu else { return };
        let Some(Entry::Item(parent)) = s.menu.entries.get(parent) else {
            return;
        };
        let Some(Entry::Item(item)) = parent
            .submenu
            .as_ref()
            .and_then(|menu| menu.entries.get(index))
        else {
            return;
        };
        if !s.open || item.disabled || item.submenu.is_some() {
            return;
        }
        item.action.clone()
    };
    state.update(cx, |s, cx| s.close(window, cx));
    if let Some(action) = action {
        action(event, window, cx);
    }
    cx.stop_propagation();
}

fn next_enabled(entries: &[Entry], active: Option<usize>, forward: bool) -> Option<usize> {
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
        .find(|&index| matches!(&entries[index], Entry::Item(item) if !item.disabled))
}

#[cfg(test)]
mod tests {
    use super::{Entry, Menu, MenuItem, next_enabled};

    #[test]
    fn submenu_keeps_actions_nested_and_skips_nonselectable_entries() {
        let submenu = Menu::default()
            .separator()
            .item(MenuItem::new("disabled").disabled(true))
            .item(MenuItem::new("copy title"));
        let root = Menu::default().item(MenuItem::new("more").submenu(submenu));
        let Some(Entry::Item(item)) = root.entries.first() else {
            panic!("expected submenu entry");
        };
        let children = &item.submenu.as_ref().expect("submenu").entries;

        assert_eq!(next_enabled(children, None, true), Some(2));
        assert_eq!(next_enabled(children, Some(2), true), Some(2));
    }
}

struct MenuSurface<'a> {
    id: ElementId,
    menu: &'a Menu,
    state: &'a Entity<State>,
    active: Option<usize>,
    open: bool,
    progress: f32,
    child: bool,
}

impl MenuSurface<'_> {
    fn render(self, window: &mut Window, cx: &mut App) -> AnyElement {
        let Self {
            id,
            menu,
            state,
            active,
            open,
            progress,
            child,
        } = self;
        let colors = crate::theme::colors(cx);
        let ink = menu.cover_ink.unwrap_or(colors.ink);
        let cover = menu.cover_ink.is_some();
        let mut surface = div()
            .id(id)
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
                crate::theme::tokens::GLASS_BACKGROUND
            } else {
                rgb(colors.bright).into()
            })
            .when(cover, |surface| {
                surface
                    .border_1()
                    .border_color(crate::theme::tokens::GLASS_BORDER)
            })
            .shadow_lg()
            .flex()
            .flex_col()
            .relative()
            .top(px(6. * (1. - progress)))
            .opacity(progress)
            .occlude();
        for (index, entry) in menu.entries.iter().enumerate() {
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
                    .child(crate::typography::label(text.clone()))
                    .into_any_element(),
                Entry::Item(item) => {
                    let hover = state.clone();
                    let click = state.clone();
                    let disabled = item.disabled;
                    let has_submenu = item.submenu.is_some();
                    Button::new((if child { "submenu-item" } else { "menu-item" }, index))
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
                            if !*value || disabled {
                                return;
                            }
                            hover.update(cx, |s, cx| {
                                if !s.open {
                                    return;
                                }
                                if child {
                                    s.child_active = Some(index);
                                    s.in_child = true;
                                } else {
                                    s.active = Some(index);
                                    s.submenu = has_submenu.then_some(index);
                                    s.child_active = None;
                                    s.in_child = false;
                                }
                                cx.notify();
                            });
                        })
                        .on_click(move |event, window, cx| {
                            if child {
                                activate_child(&click, index, event, window, cx);
                            } else {
                                activate(&click, index, event, window, cx);
                            }
                        })
                        .when_some(item.icon.clone(), |e, icon| {
                            e.child((*icon).size(px(14.)).opacity(0.6))
                        })
                        .child(crate::typography::label(item.label.clone()))
                        .when(has_submenu, |e| {
                            e.child(div().flex_1()).child(
                                Icon::empty()
                                    .path("icons/next/chevron-right.svg")
                                    .size(px(14.)),
                            )
                        })
                        .into_any_element()
                }
            });
        }
        surface.into_any_element()
    }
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
    let menu = state.read(cx).menu.clone();
    let active = state.read(cx).active;
    let keyboard = state.clone();
    let outside = state.clone();
    let child_index = state.read(cx).submenu;
    let child_menu = child_index.and_then(|index| match menu.entries.get(index) {
        Some(Entry::Item(item)) => item.submenu.clone(),
        _ => None,
    });
    let mut popup = div()
        .flex()
        .items_start()
        .on_key_down(move |event, window, cx| {
            if !keyboard.read(cx).open {
                return;
            }
            match event.keystroke.key.as_str() {
                "escape" => keyboard.update(cx, |s, cx| {
                    if s.in_child {
                        s.in_child = false;
                        s.child_active = None;
                        cx.notify();
                    } else {
                        s.close(window, cx);
                    }
                }),
                "tab" => keyboard.update(cx, |s, cx| s.close(window, cx)),
                "left" => keyboard.update(cx, |s, cx| {
                    if s.in_child {
                        s.in_child = false;
                        s.child_active = None;
                        cx.notify();
                    }
                }),
                "right" => keyboard.update(cx, |s, cx| {
                    if let Some(index) = s.active
                        && let Some(Entry::Item(item)) = s.menu.entries.get(index)
                        && let Some(menu) = item.submenu.as_ref()
                    {
                        s.submenu = Some(index);
                        s.in_child = true;
                        s.child_active = next_enabled(&menu.entries, None, true);
                        cx.notify();
                    }
                }),
                "down" => keyboard.update(cx, |s, cx| s.step(true, cx)),
                "up" => keyboard.update(cx, |s, cx| s.step(false, cx)),
                "home" | "end" => keyboard.update(cx, |s, cx| {
                    if s.in_child {
                        s.child_active = None;
                    } else {
                        s.active = None;
                    }
                    s.step(event.keystroke.key == "home", cx)
                }),
                "enter" | "space" => {
                    let selected = {
                        let s = keyboard.read(cx);
                        if s.in_child {
                            s.child_active.map(|index| (index, true))
                        } else {
                            s.active.map(|index| (index, false))
                        }
                    };
                    if let Some((index, child)) = selected {
                        if child {
                            activate_child(&keyboard, index, &ClickEvent::default(), window, cx);
                        } else {
                            activate(&keyboard, index, &ClickEvent::default(), window, cx);
                        }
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
        })
        .child(
            MenuSurface {
                id: (id.clone(), "root-content").into(),
                menu: &menu,
                state,
                active,
                open,
                progress: presence.progress,
                child: false,
            }
            .render(window, cx),
        );
    if let (Some(index), Some(child_menu)) = (child_index, child_menu) {
        let offset = menu.entries[..index]
            .iter()
            .map(|entry| match entry {
                Entry::Item(_) => 32.,
                Entry::Label(_) => 28.,
                Entry::Separator => 5.,
            })
            .sum::<f32>()
            + 4.;
        popup = popup.child(
            div().mt(px(offset)).child(
                MenuSurface {
                    id: (id, "child-content").into(),
                    menu: &child_menu,
                    state,
                    active: state.read(cx).child_active,
                    open,
                    progress: presence.progress,
                    child: true,
                }
                .render(window, cx),
            ),
        );
    }
    Some(popup.into_any_element())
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

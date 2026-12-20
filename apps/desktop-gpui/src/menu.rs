//! Next menu presentation over native positioning and focus primitives.
use crate::controls::{reveal, standard, tint};
use crate::modal::FocusRestore;
use gpui_kit::{
    base::{
        Align, Button, Placement, Positioner, Root, RootPlugin,
        motion::{self, Presence},
    },
    component::Selectable,
    prelude::FluentBuilder,
    *,
};
use std::rc::Rc;

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Builder = Rc<dyn Fn(Menu, &mut Window, &mut App) -> Menu>;
type HeaderArtwork = (std::sync::Arc<crate::cover_cache::CoverCache>, String);
#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    icon: Option<crate::assets::Icon>,
    checked: bool,
    disabled: bool,
    action: Option<Handler>,
    submenu: Option<Menu>,
}
impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            checked: false,
            disabled: false,
            action: None,
            submenu: None,
        }
    }
    pub fn icon(mut self, icon: crate::assets::Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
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
    Header {
        title: SharedString,
        subtitle: SharedString,
        artwork: Option<HeaderArtwork>,
    },
    Separator,
}
#[derive(Clone, Copy)]
enum Presentation {
    Standard,
    Cover(u32),
    CoverSelect(u32),
}

#[derive(Clone)]
pub struct Menu {
    entries: Vec<Entry>,
    min_width: Pixels,
    presentation: Presentation,
}
impl FluentBuilder for Menu {}
impl Default for Menu {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            min_width: px(128.),
            presentation: Presentation::Standard,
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
    pub fn header(
        mut self,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        artwork: Option<HeaderArtwork>,
    ) -> Self {
        self.entries.insert(
            0,
            Entry::Header {
                title: title.into(),
                subtitle: subtitle.into(),
                artwork,
            },
        );
        self
    }
    /// Append a nonempty action group without leading or duplicate dividers.
    pub fn group(mut self, group: Menu) -> Self {
        if !group.entries.is_empty() {
            if !self.entries.is_empty() && !matches!(self.entries.last(), Some(Entry::Separator)) {
                self.entries.push(Entry::Separator);
            }
            self.entries.extend(group.entries);
        }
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
        self.presentation = Presentation::Cover(ink);
        self
    }
    pub fn cover_select(mut self, ink: u32) -> Self {
        self.presentation = Presentation::CoverSelect(ink);
        self.min_width = px(120.);
        self
    }
}
// The root owns exactly one menu session per window. Closed list rows retain no
// menu entity, focus handle or animation; they only submit an opening intent.
pub fn init(cx: &mut App) {
    Root::register_plugin(cx, Host::new);
}

fn host(window: &Window, cx: &App) -> Entity<Host> {
    Root::read(window, cx)
        .plugin::<Host>()
        .expect("menu host registered")
}

pub fn dismiss(window: &mut Window, cx: &mut App) {
    host(window, cx).update(cx, |s, cx| s.close(window, cx));
}

#[derive(Clone)]
enum Origin {
    Pointer(Point<Pixels>),
    Trigger {
        bounds: crate::popup::TriggerBounds,
        anchor: Anchor,
    },
}
impl Origin {
    fn contains(&self, position: Point<Pixels>) -> bool {
        matches!(self, Self::Trigger { bounds, .. } if bounds.contains(position))
    }
    fn positioner(&self, offset: Pixels) -> Positioner {
        match self {
            Self::Pointer(position) => Positioner::corner(Anchor::TopLeft, *position),
            Self::Trigger { bounds, anchor } => {
                let (placement, align) = match anchor {
                    Anchor::TopLeft => (Placement::Bottom, Align::Start),
                    Anchor::TopCenter => (Placement::Bottom, Align::Center),
                    Anchor::TopRight => (Placement::Bottom, Align::End),
                    Anchor::BottomLeft => (Placement::Top, Align::Start),
                    Anchor::BottomCenter => (Placement::Top, Align::Center),
                    Anchor::BottomRight => (Placement::Top, Align::End),
                    Anchor::LeftCenter => (Placement::Right, Align::Center),
                    Anchor::RightCenter => (Placement::Left, Align::Center),
                };
                Positioner::side(bounds.get())
                    .tracked_side_bounds(bounds.shared())
                    .placement(placement)
                    .align(align)
                    .offset(offset)
            }
        }
    }
}

// Each slot selects an entry in its level. A trailing None is an open submenu
// without keyboard selection. Depth is the level receiving keyboard input.
#[derive(Default)]
struct Navigation {
    selected: Vec<Option<usize>>,
    depth: usize,
}
impl Navigation {
    fn reset(&mut self) {
        self.selected = vec![None];
        self.depth = 0;
    }
    fn menu<'a>(&self, root: &'a Menu, depth: usize) -> Option<&'a Menu> {
        self.selected
            .iter()
            .take(depth)
            .try_fold(root, |menu, index| {
                let Entry::Item(item) = menu.entries.get((*index)?)? else {
                    return None;
                };
                item.submenu.as_ref()
            })
    }
    fn select(&mut self, root: &Menu, depth: usize, index: Option<usize>) {
        self.selected.truncate(depth + 1);
        self.selected[depth] = index;
        self.depth = depth;
        if let Some(index) = index
            && let Some(Entry::Item(item)) =
                self.menu(root, depth).and_then(|m| m.entries.get(index))
            && item.submenu.is_some()
        {
            self.selected.push(None);
        }
    }
    fn step(&mut self, root: &Menu, forward: bool) {
        if let Some(menu) = self.menu(root, self.depth) {
            let index = next_enabled(&menu.entries, self.selected[self.depth], forward);
            self.select(root, self.depth, index);
        }
    }
    fn enter(&mut self, root: &Menu) {
        let next = self.depth + 1;
        if let Some(menu) = self.menu(root, next) {
            let first = next_enabled(&menu.entries, None, true);
            self.selected.resize(next + 1, None);
            self.select(root, next, first);
        }
    }
    fn back(&mut self) -> bool {
        if self.depth == 0 {
            return false;
        }
        self.selected.truncate(self.depth);
        self.depth -= 1;
        true
    }
}

struct Host {
    open: bool,
    menu: Rc<Menu>,
    navigation: Navigation,
    focus: FocusHandle,
    restore: FocusRestore,
    origin: Origin,
    _subscriptions: Vec<Subscription>,
}
impl Host {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_focus_out(&focus, window, |s, _, window, cx| s.close(window, cx));
        let activation = cx.observe_window_activation(window, |s, window, cx| {
            if !window.is_window_active() {
                s.close(window, cx);
            }
        });
        Self {
            open: false,
            menu: Rc::default(),
            navigation: Navigation::default(),
            focus,
            restore: FocusRestore::default(),
            origin: Origin::Pointer(Point::default()),
            _subscriptions: vec![blur, activation],
        }
    }
    fn show(&mut self, menu: Menu, origin: Origin, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.restore.capture(window, cx);
        }
        self.menu = Rc::new(menu);
        self.origin = origin;
        self.open = true;
        self.navigation.reset();
        window.focus(&self.focus, cx);
        // Trigger styling lives in the owning page, outside this overlay entity.
        window.refresh();
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        window.refresh();
        let owns_focus = self.focus.contains_focused(window, cx);
        let restore = self.restore.take_if(owns_focus);
        if owns_focus {
            if let Some(focus) = restore {
                window.focus(&focus, cx);
            } else {
                window.blur(cx);
            }
        }
        cx.notify();
    }
    fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                if !self.navigation.back() {
                    self.close(window, cx);
                }
            }
            "tab" => self.close(window, cx),
            "left" => {
                self.navigation.back();
            }
            "right" => self.navigation.enter(&self.menu),
            "down" => self.navigation.step(&self.menu, true),
            "up" => self.navigation.step(&self.menu, false),
            "home" | "end" => {
                self.navigation.selected[self.navigation.depth] = None;
                self.navigation
                    .step(&self.menu, event.keystroke.key == "home");
            }
            "enter" | "space" => {
                if let Some(index) = self.navigation.selected[self.navigation.depth] {
                    self.activate(
                        self.navigation.depth,
                        index,
                        &ClickEvent::default(),
                        window,
                        cx,
                    );
                }
            }
            _ => return,
        }
        cx.notify();
        cx.stop_propagation();
    }
    fn activate(
        &mut self,
        depth: usize,
        index: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open {
            return;
        }
        let Some(Entry::Item(item)) = self
            .navigation
            .menu(&self.menu, depth)
            .and_then(|m| m.entries.get(index))
        else {
            return;
        };
        if item.disabled {
            return;
        }
        if item.submenu.is_some() {
            self.navigation.select(&self.menu, depth, Some(index));
            self.navigation.enter(&self.menu);
            cx.notify();
        } else {
            let action = item.action.clone();
            self.close(window, cx);
            // Release the host borrow before invoking application code; a callback
            // may open another menu, a dialog or close the entire window.
            if let Some(action) = action {
                let event = event.clone();
                window.defer(cx, move |window, cx| action(&event, window, cx));
            }
        }
        cx.stop_propagation();
    }
}
impl RootPlugin for Host {}
impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presence = Presence::new("window-menu-presence", self.open)
            .transition(reveal(self.open))
            .sample(window, cx);
        if !presence.should_render() {
            // Drop captured page/row callbacks once the closing animation finishes.
            self.menu = Rc::default();
            self.navigation.selected.clear();
            return div().into_any_element();
        }
        let state = cx.entity();
        let mut surfaces = Vec::new();
        let mut previous_row = None;
        let mut bounds = Vec::new();
        for depth in 0..self.navigation.selected.len() {
            let Some(menu) = self.navigation.menu(&self.menu, depth) else {
                break;
            };
            let measured = crate::popup::TriggerBounds::default();
            bounds.push(measured.clone());
            let selected_row = crate::popup::TriggerBounds::default();
            let select = matches!(menu.presentation, Presentation::CoverSelect(_));
            let positioner = if let Some(row) = previous_row.take() {
                Positioner::side(Bounds::default())
                    .tracked_side_bounds(row)
                    .placement(Placement::Right)
                    .align(Align::Start)
                    .offset(px(4.))
            } else {
                self.origin.positioner(px(if select { 8. } else { 4. }))
            };
            let surface = MenuSurface {
                menu,
                state: &state,
                active: self.navigation.selected[depth],
                open: self.open,
                progress: presence.progress,
                depth,
                selected_row: &selected_row,
            }
            .render(window, cx);
            previous_row = Some(selected_row.shared());
            surfaces.push(
                deferred(
                    positioner
                        .margin(px(if select { 12. } else { 8. }))
                        .occlude()
                        .on_position(move |position| measured.set(position.bounds))
                        .child(surface),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY + depth),
            );
        }
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keyboard))
            .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, window, cx| {
                if !s.origin.contains(event.position)
                    && !bounds.iter().any(|b| b.contains(event.position))
                {
                    s.close(window, cx);
                }
            }))
            .children(surfaces)
            .into_any_element()
    }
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

struct MenuSurface<'a> {
    menu: &'a Menu,
    state: &'a Entity<Host>,
    active: Option<usize>,
    open: bool,
    progress: f32,
    depth: usize,
    selected_row: &'a crate::popup::TriggerBounds,
}
impl MenuSurface<'_> {
    fn render(self, window: &mut Window, cx: &mut App) -> AnyElement {
        let Self {
            menu,
            state,
            active,
            open,
            progress,
            depth,
            selected_row,
        } = self;
        let colors = crate::theme::colors(cx);
        let (ink, cover, select) = match menu.presentation {
            Presentation::Standard => (colors.ink, false, false),
            Presentation::Cover(ink) => (ink, true, false),
            Presentation::CoverSelect(ink) => (ink, true, true),
        };
        let mut surface = div()
            .id(("menu-level", depth))
            .role(Role::Menu)
            .font(crate::theme::app_font(cx))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(rgb(ink))
            .min_w(menu.min_width)
            .max_w(window.viewport_size().width - px(if select { 24. } else { 16. }))
            .p(px(4.))
            .rounded(px(8.))
            .bg(match menu.presentation {
                Presentation::CoverSelect(_) => {
                    crate::theme::tokens::cover_glass(window.scale_factor())
                }
                Presentation::Cover(_) => crate::theme::tokens::GLASS_BACKGROUND.into(),
                Presentation::Standard => rgb(colors.bright).into(),
            })
            .when(cover, |s| {
                s.border_1()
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
                Entry::Header {
                    title,
                    subtitle,
                    artwork,
                } => div()
                    .max_w(px(200.))
                    .px(px(4.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(crate::cover_image::zoomed(
                        artwork
                            .as_ref()
                            .and_then(|(cache, key)| cache.get(key, 36., window)),
                        false,
                        36.,
                        6.,
                        1.,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(crate::typography::label(title.clone())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(tint(colors.muted, 0.6))
                                    .child(crate::typography::label(subtitle.clone())),
                            ),
                    )
                    .into_any_element(),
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
                    let highlighted = active == Some(index) && !disabled;
                    let highlight = if select {
                        let alpha = motion::transition(
                            ElementId::from(("cover-select", index)),
                            if highlighted { 0.1 } else { 0. },
                            standard(200),
                            window,
                            cx,
                        );
                        tint(crate::theme::tokens::WHITE, alpha)
                    } else {
                        tint(
                            ink,
                            if !highlighted {
                                0.
                            } else if cover {
                                0.15
                            } else {
                                0.12
                            },
                        )
                    };
                    Button::new(("menu-item", index))
                        .role(Role::MenuItem)
                        .aria_label(item.label.clone())
                        .focusable(false)
                        .disabled(disabled || !open)
                        .h(px(32.))
                        .when(!select, |e| e.px(px(8.)))
                        .when(select, |e| {
                            e.pl(px(10.))
                                .pr(px(28.))
                                .text_color(tint(ink, if item.checked { 1. } else { 0.8 }))
                        })
                        .rounded(px(6.))
                        .relative()
                        .flex()
                        .items_center()
                        .justify_start()
                        .gap(px(8.))
                        .cursor_pointer()
                        .when(disabled, |e| e.opacity(0.4).cursor_default())
                        .bg(highlight)
                        .on_hover(move |value, _, cx| {
                            if !*value || disabled {
                                return;
                            }
                            hover.update(cx, |s, cx| {
                                if !s.open || s.navigation.selected.get(depth) == Some(&Some(index))
                                {
                                    return;
                                }
                                s.navigation.select(&s.menu, depth, Some(index));
                                cx.notify();
                            });
                        })
                        .on_click(move |event, window, cx| {
                            click.update(cx, |s, cx| s.activate(depth, index, event, window, cx))
                        })
                        .when_some(item.icon, |e, icon| {
                            e.child(
                                svg()
                                    .path(icon.path())
                                    .size(px(14.))
                                    .text_color(rgb(ink))
                                    .opacity(0.6),
                            )
                        })
                        .child(crate::typography::label(item.label.clone()))
                        .when(item.checked && item.submenu.is_none(), |e| {
                            e.when(!select, |e| e.child(div().flex_1())).child(
                                svg()
                                    .when(select, |s| s.absolute().top(px(9.)).right(px(8.)))
                                    .path(crate::assets::Icon::Check.path())
                                    .size(px(14.))
                                    .text_color(rgb(ink))
                                    .opacity(if select { 1. } else { 0.85 }),
                            )
                        })
                        .when(item.submenu.is_some(), |e| {
                            e.child(div().flex_1()).child(
                                svg()
                                    .path(crate::assets::Icon::ChevronRight.path())
                                    .size(px(12.))
                                    .text_color(rgb(ink))
                                    .opacity(0.4),
                            )
                        })
                        .when(active == Some(index), |e| e.child(selected_row.measure()))
                        .into_any_element()
                }
            });
        }
        surface.into_any_element()
    }
}

impl crate::controls::ActionButton {
    pub fn dropdown_menu(
        mut self,
        builder: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> MenuTrigger {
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
#[derive(IntoElement)]
pub struct MenuTrigger {
    id: ElementId,
    trigger: crate::controls::ActionButton,
    builder: Builder,
    anchor: Anchor,
}
impl MenuTrigger {
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }
}
impl RenderOnce for MenuTrigger {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Only dropdown buttons retain their trigger geometry. Context rows need
        // nothing until a right-click supplies its pointer position.
        let bounds = window
            .use_keyed_state((self.id, "menu-bounds"), cx, |_, _| {
                crate::popup::TriggerBounds::default()
            })
            .read(cx)
            .clone();
        let host = host(window, cx);
        let selected = host.read(cx).open
            && matches!(&host.read(cx).origin, Origin::Trigger { bounds: current, .. } if bounds.same_trigger(current));
        let clicked = bounds.clone();
        let pressed = bounds.clone();
        let press_host = host.clone();
        let builder = self.builder;
        let trigger = self.trigger.selected(selected)
        .capture_any_mouse_down(move |event, window, cx| {
            // Suppress GPUI's automatic focus transfer before the trigger click.
            // Inspect the live host: the owning page may retain its rendered button.
            let state = press_host.read(cx);
            if event.button == MouseButton::Left && state.open
                && matches!(&state.origin, Origin::Trigger { bounds, .. } if pressed.same_trigger(bounds)) {
                window.prevent_default();
            }
        })
        .on_click(move |_, window, cx| {
            if host.read(cx).open && matches!(&host.read(cx).origin, Origin::Trigger { bounds: current, .. } if clicked.same_trigger(current)) {
                host.update(cx, |s, cx| s.close(window, cx));
            } else {
                let menu = builder(Menu::default(), window, cx);
                host.update(cx, |s, cx| s.show(menu, Origin::Trigger { bounds: clicked.clone(), anchor: self.anchor }, window, cx));
            }
            cx.stop_propagation();
        });
        div().relative().child(trigger).child(bounds.measure())
    }
}

pub fn dropdown_trigger<T>(
    id: impl Into<ElementId>,
    trigger: T,
    anchor: Anchor,
    builder: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
) -> CustomMenuTrigger<T>
where
    T: StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static,
{
    CustomMenuTrigger {
        id: id.into(),
        trigger,
        builder: Rc::new(builder),
        anchor,
    }
}

#[derive(IntoElement)]
pub struct CustomMenuTrigger<
    T: StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static,
> {
    id: ElementId,
    trigger: T,
    builder: Builder,
    anchor: Anchor,
}

impl<T: StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static> RenderOnce
    for CustomMenuTrigger<T>
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bounds = window
            .use_keyed_state((self.id, "menu-bounds"), cx, |_, _| {
                crate::popup::TriggerBounds::default()
            })
            .read(cx)
            .clone();
        let host = host(window, cx);
        let clicked = bounds.clone();
        let pressed = bounds.clone();
        let press_host = host.clone();
        let builder = self.builder;
        let trigger = self
            .trigger
            .capture_any_mouse_down(move |event, window, cx| {
                let state = press_host.read(cx);
                if event.button == MouseButton::Left
                    && state.open
                    && matches!(&state.origin, Origin::Trigger { bounds, .. } if pressed.same_trigger(bounds))
                {
                    window.prevent_default();
                }
            })
            .on_click(move |_, window, cx| {
                if host.read(cx).open
                    && matches!(&host.read(cx).origin, Origin::Trigger { bounds: current, .. } if clicked.same_trigger(current))
                {
                    host.update(cx, |s, cx| s.close(window, cx));
                } else {
                    let menu = builder(Menu::default(), window, cx);
                    host.update(cx, |s, cx| {
                        s.show(
                            menu,
                            Origin::Trigger {
                                bounds: clicked.clone(),
                                anchor: self.anchor,
                            },
                            window,
                            cx,
                        )
                    });
                }
                cx.stop_propagation();
            });
        div().relative().child(trigger).child(bounds.measure())
    }
}

pub trait ContextMenuExt:
    StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static
{
    fn context_menu(
        self,
        builder: impl Fn(Menu, &mut Window, &mut App) -> Menu + 'static,
    ) -> ContextMenu<Self>
    where
        Self: Sized,
    {
        ContextMenu {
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
    trigger: T,
    builder: Builder,
}
impl<T: StatefulInteractiveElement + ParentElement + Styled + IntoElement + 'static> RenderOnce
    for ContextMenu<T>
{
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let host = host(window, cx);
        let builder = self.builder;
        self.trigger
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                let menu = builder(Menu::default(), window, cx);
                host.update(cx, |s, cx| {
                    s.show(menu, Origin::Pointer(event.position), window, cx)
                });
                cx.stop_propagation();
            })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn song_header_and_empty_groups_do_not_capture_keyboard_selection() {
        let menu = super::Menu::default()
            .header("Song", "Artist", None)
            .group(super::Menu::default())
            .group(super::Menu::default().item(super::MenuItem::new("Play")))
            .group(super::Menu::default())
            .group(
                super::Menu::default().item(
                    super::MenuItem::new("More")
                        .submenu(super::Menu::default().item(super::MenuItem::new("Copy"))),
                ),
            );
        assert_eq!(menu.entries.len(), 5);
        let mut navigation = super::Navigation::default();
        navigation.reset();
        navigation.step(&menu, true);
        assert_eq!(navigation.selected, vec![Some(2)]);
        navigation.step(&menu, true);
        assert_eq!(navigation.selected, vec![Some(4), None]);
        navigation.enter(&menu);
        assert_eq!(navigation.selected, vec![Some(4), Some(0)]);
        assert!(navigation.back());
        navigation.step(&menu, true);
        assert_eq!(navigation.selected, vec![Some(2)]);
    }
    use super::{Menu, MenuItem, Navigation, next_enabled};

    #[test]
    fn recursive_navigation_returns_to_parent_and_replaces_the_open_branch() {
        let leaf = Menu::default()
            .separator()
            .item(MenuItem::new("disabled").disabled(true))
            .item(MenuItem::new("leaf"));
        let child = Menu::default()
            .item(MenuItem::new("deep").submenu(leaf))
            .item(MenuItem::new("sibling"));
        let root = Menu::default()
            .item(MenuItem::new("parent").submenu(child))
            .item(MenuItem::new("other"));
        let mut n = Navigation::default();
        n.reset();
        n.step(&root, true);
        n.enter(&root);
        n.enter(&root);
        assert_eq!(n.depth, 2);
        assert_eq!(n.selected, vec![Some(0), Some(0), Some(2)]);
        n.step(&root, true);
        assert_eq!(n.selected[2], Some(2));
        assert!(n.back());
        n.enter(&root);
        assert_eq!(n.depth, 2);
        assert!(n.back());
        n.step(&root, true);
        assert_eq!(n.selected, vec![Some(0), Some(1)]);
        assert!(n.back());
        n.step(&root, true);
        assert_eq!(n.selected, vec![Some(1)]);
        assert!(!n.back());
    }

    #[test]
    fn empty_and_disabled_levels_have_no_activation_target() {
        assert_eq!(next_enabled(&[], None, true), None);
        let menu = Menu::default()
            .label("heading")
            .separator()
            .item(MenuItem::new("off").disabled(true));
        assert_eq!(next_enabled(&menu.entries, None, false), None);
        let menu = menu.item(MenuItem::new("on"));
        assert_eq!(next_enabled(&menu.entries, None, false), Some(3));
    }
}

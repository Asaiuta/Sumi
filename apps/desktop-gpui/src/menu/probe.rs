//! Explicit native fixture and read-only receipts for the window menu host.
use super::{Entry, Menu, MenuItem, Origin, host};
use gpui_kit::{App, Window, point, px};
use serde_json::{Value, json};

pub(crate) fn snapshot(window: &Window, cx: &App) -> Value {
    let entity = host(window, cx);
    let host = entity.read(cx);
    let menu = host
        .navigation
        .menu(&host.menu, host.navigation.depth)
        .unwrap_or(&host.menu);
    json!({
        "host": format!("{:?}", entity.entity_id()),
        "open": host.open,
        "depth": host.navigation.depth,
        "selected": host.navigation.selected,
        "focused": host.focus.contains_focused(window, cx),
        "header": menu.entries.iter().find_map(|entry| match entry {
            Entry::Header { title, subtitle, artwork } => Some(json!({
                "title": title.as_ref(),
                "artist": subtitle.as_ref(),
                "artwork_ready": artwork.as_ref().is_some_and(|(cache, key)| cache.is_ready(key)),
            })),
            _ => None,
        }),
        "entries": menu.entries.iter().map(|entry| match entry {
            Entry::Item(item) => json!({"label":item.label.as_ref(), "icon":item.icon.map(|icon|icon.path()), "disabled":item.disabled, "submenu":item.submenu.is_some()}),
            Entry::Header { .. } => json!({"kind":"header"}),
            Entry::Separator => json!({"kind":"separator"}),
            Entry::Label(text) => json!({"kind":"label", "text":text.as_ref()}),
        }).collect::<Vec<_>>(),
        "labels": menu.entries.iter().filter_map(|entry| match entry {
            Entry::Item(item) => Some(item.label.as_ref()),
            Entry::Label(label) => Some(label.as_ref()),
            Entry::Header { title, .. } => Some(title.as_ref()),
            Entry::Separator => None,
        }).collect::<Vec<_>>(),
    })
}

pub(crate) fn open(x: f32, y: f32, window: &mut Window, cx: &mut App) {
    let leaf = Menu::default().item(MenuItem::new("Open another menu").on_click(
        |_, window, cx| {
            host(window, cx).update(cx, |host, cx| {
                host.show(
                    Menu::default().item(MenuItem::new("Callback completed")),
                    Origin::Pointer(point(px(400.), px(300.))),
                    window,
                    cx,
                );
            });
        },
    ));
    let child = Menu::default()
        .label("Measured heading")
        .separator()
        .item(MenuItem::new("Disabled").disabled(true))
        .item(MenuItem::new("Third level").submenu(leaf))
        .item(MenuItem::new("Sibling"));
    let menu = Menu::default()
        .label("Native menu fixture")
        .separator()
        .item(MenuItem::new("Disabled").disabled(true))
        .item(MenuItem::new("Second level").submenu(child))
        .item(MenuItem::new("Root action"));
    host(window, cx).update(cx, |host, cx| {
        host.show(menu, Origin::Pointer(point(px(x), px(y))), window, cx)
    });
}

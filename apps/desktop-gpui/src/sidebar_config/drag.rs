//! Native drag input for the editor draft. Stable keys survive group reordering.
use super::*;

#[derive(Clone)]
pub(super) enum Item {
    Group(u64),
    Navigation(String),
    Playlist(PlaylistKind, String),
}

#[derive(Clone, Copy)]
pub(super) enum Destination {
    Group(usize),
    Navigation(u64, usize),
    Playlist(PlaylistKind, usize),
}

#[derive(Clone)]
struct Drag {
    owner: EntityId,
    item: Item,
    label: String,
}

pub(super) fn handle(
    id: ElementId,
    item: Item,
    label: String,
    owner: &WeakEntity<Config>,
    muted: u32,
    scale: f32,
) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(16. * scale))
        .h(px(26. * scale))
        .flex_shrink_0()
        .flex()
        .items_center()
        .cursor_grab()
        .child(crate::assets::icon(Icon::GripVertical, 16. * scale, muted).opacity(0.4))
        .on_drag(
            Drag {
                owner: owner.entity_id(),
                item,
                label,
            },
            |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| crate::list_drag::Preview(drag.label.clone(), FontWeight::NORMAL))
            },
        )
}

pub(super) fn target(
    row: Stateful<Div>,
    destination: Destination,
    owner: &WeakEntity<Config>,
) -> Stateful<Div> {
    let entity_id = owner.entity_id();
    let owner = owner.clone();
    row.can_drop(move |value, _, _| {
        value
            .downcast_ref::<Drag>()
            .is_some_and(|drag| drag.owner == entity_id && matches_target(&drag.item, destination))
    })
    .drag_over::<Drag>(move |style, drag, _, cx| {
        if drag.owner == entity_id && matches_target(&drag.item, destination) {
            style.bg(tint(crate::theme::colors(cx).accent, 0.12))
        } else {
            style
        }
    })
    .on_drop(move |drag: &Drag, window, cx| {
        if drag.owner != entity_id {
            return;
        }
        let _ = owner.update(cx, |this, cx| {
            if !this.open || this.confirm_reset {
                return;
            }
            this.drop_item(&drag.item, destination);
            if matches!(drag.item, Item::Group(_)) {
                this.refresh_group_placeholders(window, cx);
            }
            cx.stop_propagation();
            cx.notify();
        });
    })
}

fn matches_target(item: &Item, destination: Destination) -> bool {
    match (item, destination) {
        (Item::Group(_), Destination::Group(_)) => true,
        (Item::Navigation(_), Destination::Navigation(_, _)) => true,
        (Item::Playlist(source, _), Destination::Playlist(target, _)) => *source == target,
        _ => false,
    }
}

impl Config {
    fn drop_item(&mut self, item: &Item, destination: Destination) {
        match (item, destination) {
            (Item::Group(id), Destination::Group(index)) => {
                if let Some(source) = self.nav_groups.iter().position(|group| group.id == *id) {
                    let group = self.nav_groups.remove(source);
                    self.nav_groups
                        .insert(index.min(self.nav_groups.len()), group);
                }
            }
            (Item::Navigation(key), Destination::Navigation(group_id, index)) => {
                let Some(target) = self
                    .nav_groups
                    .iter()
                    .position(|group| group.id == group_id)
                else {
                    return;
                };
                let Some((source, position)) =
                    self.nav_groups
                        .iter()
                        .enumerate()
                        .find_map(|(group, entry)| {
                            entry
                                .keys
                                .iter()
                                .position(|value| value == key)
                                .map(|position| (group, position))
                        })
                else {
                    return;
                };
                let key = self.nav_groups[source].keys.remove(position);
                let keys = &mut self.nav_groups[target].keys;
                keys.insert(index.min(keys.len()), key);
            }
            (Item::Playlist(kind, key), Destination::Playlist(target, index))
                if *kind == target =>
            {
                let mut keys: Vec<_> = self
                    .playlist_rows(*kind)
                    .into_iter()
                    .map(|entry| entry.key)
                    .collect();
                let Some(source) = keys.iter().position(|value| value == key) else {
                    return;
                };
                let key = keys.remove(source);
                keys.insert(index.min(keys.len()), key);
                match kind {
                    PlaylistKind::Local => self.playlist_order.my_local = keys,
                    PlaylistKind::Online => self.playlist_order.my_online = keys,
                    PlaylistKind::Subscribed => self.playlist_order.subscribed = keys,
                }
            }
            _ => {}
        }
    }
}

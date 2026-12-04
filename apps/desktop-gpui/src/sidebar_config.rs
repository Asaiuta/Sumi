//! Sidebar context actions and draft ownership; rendering and drag input are separate.
mod drag;
mod view;
use crate::{
    assets::Icon,
    controls::tint,
    menu::{Menu, MenuItem},
    navigation::{PlaylistKey, SidebarItem},
    service_adapter::Client,
    sidebar_preferences::{
        MY_PLAYLISTS_KEY, NavigationGroup, PlaylistOrder, SUBSCRIBED_PLAYLISTS_KEY,
        SidebarPreferences, ordered_indices,
    },
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone)]
struct PlaylistEntry {
    key: String,
    label: String,
}

#[derive(Clone)]
struct EditorGroup {
    id: u64,
    name: Entity<InputState>,
    show_name: bool,
    keys: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaylistKind {
    Local,
    Online,
    Subscribed,
}

pub struct Config {
    client: Arc<Client>,
    original_sidebar: SidebarPreferences,
    open: bool,
    loading: bool,
    confirm_reset: bool,
    error: Option<String>,
    nav_groups: Vec<EditorGroup>,
    hidden_keys: BTreeSet<String>,
    keep_empty_divider: bool,
    name_with_divider: bool,
    playlist_order: PlaylistOrder,
    local_playlists: Vec<PlaylistEntry>,
    online_playlists: Vec<PlaylistEntry>,
    subscribed_playlists: Vec<PlaylistEntry>,
    edit_online_playlists: bool,
    expanded_my: bool,
    expanded_subscribed: bool,
    next_group_id: u64,
    scroll: ScrollHandle,
    focus: FocusHandle,
    reset_focus: FocusHandle,
    restore_focus: crate::modal::FocusRestore,
    task: Option<Task<()>>,
    _input_subscriptions: Vec<Subscription>,
}

impl Config {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        Self {
            client,
            original_sidebar: SidebarPreferences::default(),
            open: false,
            loading: false,
            confirm_reset: false,
            error: None,
            nav_groups: Vec::new(),
            hidden_keys: BTreeSet::new(),
            keep_empty_divider: false,
            name_with_divider: false,
            playlist_order: PlaylistOrder::default(),
            local_playlists: Vec::new(),
            online_playlists: Vec::new(),
            subscribed_playlists: Vec::new(),
            edit_online_playlists: false,
            expanded_my: false,
            expanded_subscribed: false,
            next_group_id: 1,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            reset_focus: cx.focus_handle(),
            restore_focus: crate::modal::FocusRestore::default(),
            task: None,
            _input_subscriptions: Vec::new(),
        }
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_focus.capture(window, cx);
        self.open = true;
        self.loading = true;
        self.confirm_reset = false;
        self.expanded_my = false;
        self.expanded_subscribed = false;
        self.error = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.local_playlists.clear();
        self.online_playlists.clear();
        self.subscribed_playlists.clear();

        let preferences = cx.global::<crate::preferences::Preferences>();
        let sidebar = preferences.sidebar.clone();
        self.original_sidebar = sidebar.clone();
        self.hidden_keys = sidebar.hidden_keys;
        self.keep_empty_divider = sidebar.keep_empty_divider;
        self.name_with_divider = sidebar.name_with_divider;
        self.playlist_order = sidebar.playlist_order;
        self.edit_online_playlists = preferences.online_playlists;
        self.next_group_id = 1;
        self.nav_groups.clear();
        self._input_subscriptions.clear();
        for group in sidebar.nav_groups {
            self.push_group(group, window, cx);
        }
        if let Some(group) = self.nav_groups.first() {
            window.focus(&group.name.focus_handle(cx), cx);
        } else {
            window.focus(&self.focus, cx);
        }

        let app = self.client.services.clone();
        let user = self.client.online_likes.snapshot().user;
        let work = cx.background_executor().spawn(async move {
            let local = crate::playlists::data::list(&app, None).await?;
            let online = if let Some(user) = user {
                Some(crate::playlists::data::list(&app, Some(user)).await?)
            } else {
                None
            };
            Ok::<_, anyhow::Error>((local, online))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                this.loading = false;
                match result {
                    Ok((local, online)) => {
                        this.local_playlists = local
                            .owned
                            .into_iter()
                            .map(|playlist| PlaylistEntry {
                                key: PlaylistKey::Local(playlist.playlist_id).route_key(),
                                label: playlist.name,
                            })
                            .collect();
                        if let Some(online) = online {
                            this.online_playlists = online
                                .owned
                                .into_iter()
                                .filter(|playlist| !playlist.favorite)
                                .filter_map(|playlist| {
                                    playlist.playlist_id.parse().ok().map(|id| PlaylistEntry {
                                        key: PlaylistKey::Online(id).route_key(),
                                        label: playlist.name,
                                    })
                                })
                                .collect();
                            this.subscribed_playlists = online
                                .saved
                                .into_iter()
                                .filter_map(|playlist| {
                                    playlist.playlist_id.parse().ok().map(|id| PlaylistEntry {
                                        key: PlaylistKey::Online(id).route_key(),
                                        label: playlist.name,
                                    })
                                })
                                .collect();
                        }
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn push_group(&mut self, group: NavigationGroup, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_group_id;
        self.next_group_id += 1;
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(crate::tf!(
                "sidebar.group_number",
                n = self.nav_groups.len() + 1
            ));
            state.set_value(group.name, window, cx);
            state
        });
        self._input_subscriptions
            .push(cx.subscribe(&name, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }));
        self.nav_groups.push(EditorGroup {
            id,
            name,
            show_name: group.show_name,
            keys: group.keys,
        });
    }

    pub fn hide(&mut self, key: String, cx: &mut Context<Self>) {
        if key == SidebarItem::Home.key() {
            return;
        }
        crate::preferences::change(cx, |preferences| {
            preferences.sidebar.hidden_keys.insert(key.clone());
        });
        if self.open {
            self.hidden_keys.insert(key);
        }
        cx.notify();
    }

    fn close(&mut self, confirm: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        if confirm {
            let sidebar = SidebarPreferences {
                hidden_keys: self.hidden_keys.clone(),
                nav_groups: self
                    .nav_groups
                    .iter()
                    .map(|group| NavigationGroup {
                        name: group.name.read(cx).value().trim().to_owned(),
                        show_name: group.show_name,
                        keys: group.keys.clone(),
                    })
                    .collect(),
                keep_empty_divider: self.keep_empty_divider,
                name_with_divider: self.name_with_divider,
                playlist_order: self.playlist_order.clone(),
            };
            let current = cx
                .global::<crate::preferences::Preferences>()
                .sidebar
                .clone();
            let sidebar =
                SidebarPreferences::merge_editor_draft(&self.original_sidebar, sidebar, &current);
            crate::preferences::change(cx, |preferences| preferences.sidebar = sidebar);
        }
        self.open = false;
        self.confirm_reset = false;
        self.restore_focus
            .restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    fn toggle_navigation_visibility(&mut self, key: &str, cx: &mut Context<Self>) {
        if key == SidebarItem::Home.key() {
            return;
        }
        if !self.hidden_keys.remove(key) {
            self.hidden_keys.insert(key.to_owned());
        }
        cx.notify();
    }

    fn toggle_playlist_visibility(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.hidden_keys.remove(key) {
            self.hidden_keys.insert(key.to_owned());
        }
        cx.notify();
    }

    fn playlist_rows(&self, kind: PlaylistKind) -> Vec<PlaylistEntry> {
        let (entries, saved) = match kind {
            PlaylistKind::Local => (&self.local_playlists, &self.playlist_order.my_local),
            PlaylistKind::Online => (&self.online_playlists, &self.playlist_order.my_online),
            PlaylistKind::Subscribed => {
                (&self.subscribed_playlists, &self.playlist_order.subscribed)
            }
        };
        let keys: Vec<_> = entries.iter().map(|entry| entry.key.clone()).collect();
        ordered_indices(&keys, saved)
            .into_iter()
            .map(|index| entries[index].clone())
            .collect()
    }

    fn reset_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hidden_keys.clear();
        self.keep_empty_divider = false;
        self.name_with_divider = false;
        self.playlist_order = PlaylistOrder::default();
        self.nav_groups.clear();
        self._input_subscriptions.clear();
        for group in SidebarPreferences::default().nav_groups {
            self.push_group(group, window, cx);
        }
        cx.notify();
    }

    fn add_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_group(
            NavigationGroup {
                name: String::new(),
                show_name: false,
                keys: Vec::new(),
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn refresh_group_placeholders(&self, window: &mut Window, cx: &mut Context<Self>) {
        for (index, group) in self.nav_groups.iter().enumerate() {
            group.name.update(cx, |name, cx| {
                name.set_placeholder(
                    crate::tf!("sidebar.group_number", n = index + 1),
                    window,
                    cx,
                );
            });
        }
    }

    fn remove_group(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.nav_groups.len() <= 1 || index >= self.nav_groups.len() {
            return;
        }
        let removed = self.nav_groups.remove(index);
        if index > 0 {
            self.nav_groups[index - 1].keys.extend(removed.keys);
        } else {
            self.nav_groups[0].keys.splice(0..0, removed.keys);
        }
        self.refresh_group_placeholders(window, cx);
        cx.notify();
    }

    fn set_group_visibility(&mut self, key: &str, visible: bool, cx: &mut Context<Self>) {
        if visible {
            self.hidden_keys.remove(key);
        } else {
            self.hidden_keys.insert(key.to_owned());
        }
        cx.notify();
    }
}

pub fn menu(menu: Menu, config: WeakEntity<Config>, key: Option<String>) -> Menu {
    let mut menu = menu;
    if let Some(key) = key {
        if key != SidebarItem::Home.key() {
            let owner = config.clone();
            menu = menu.item(
                MenuItem::new(crate::tr!("sidebar.hide_from_sidebar"))
                    .icon(Icon::EyeOff)
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |config, cx| config.hide(key.clone(), cx));
                    }),
            );
        }
    }
    menu.item(
        MenuItem::new(crate::tr!("sidebar.customize_sidebar"))
            .icon(Icon::Settings2)
            .on_click(move |_, _, cx| {
                cx.defer(|cx| {
                    crate::actions::dispatch(crate::actions::Action::SidebarSettings, cx)
                });
            }),
    )
}

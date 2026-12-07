//! Persistent sidebar layout and the pure ordering rules shared by its editor and renderer.
use crate::navigation::SidebarItem;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

pub const MY_PLAYLISTS_KEY: &str = "group-my-playlists";
pub const SUBSCRIBED_PLAYLISTS_KEY: &str = "group-subscribed";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavigationGroup {
    pub name: String,
    pub show_name: bool,
    pub keys: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistOrder {
    pub my_local: Vec<String>,
    pub my_online: Vec<String>,
    pub subscribed: Vec<String>,
}

/// Sidebar layout has one owner and serializes alongside the other shell preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarPreferences {
    #[serde(rename = "sidebar_hidden_keys")]
    pub hidden_keys: BTreeSet<String>,
    #[serde(rename = "sidebar_nav_groups")]
    pub nav_groups: Vec<NavigationGroup>,
    #[serde(rename = "sidebar_keep_empty_divider")]
    pub keep_empty_divider: bool,
    #[serde(rename = "sidebar_name_with_divider")]
    pub name_with_divider: bool,
    #[serde(rename = "sidebar_playlist_order")]
    pub playlist_order: PlaylistOrder,
}

impl Default for SidebarPreferences {
    fn default() -> Self {
        Self {
            hidden_keys: BTreeSet::new(),
            nav_groups: default_navigation_groups(),
            keep_empty_divider: false,
            name_with_divider: false,
            playlist_order: PlaylistOrder::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigationSection {
    pub title: Option<String>,
    pub divider_before: bool,
    pub items: Vec<SidebarItem>,
}

impl SidebarPreferences {
    /// Remove invalid or duplicate navigation keys while preserving custom empty groups.
    /// Missing built-in items return to a group containing one of their original peers.
    pub fn normalize(&mut self) {
        let known: BTreeSet<_> = SidebarItem::ORDERED
            .into_iter()
            .map(|item| item.key().to_owned())
            .collect();
        let mut positions = HashMap::new();

        for (group_index, group) in self.nav_groups.iter_mut().enumerate() {
            group.name = group.name.trim().to_owned();
            group.keys.retain(|key| {
                if !known.contains(key) {
                    return false;
                }
                match positions.entry(key.clone()) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(group_index);
                        true
                    }
                    std::collections::hash_map::Entry::Occupied(_) => false,
                }
            });
        }

        if self.nav_groups.is_empty() {
            self.nav_groups = default_navigation_groups();
            for (group_index, group) in self.nav_groups.iter().enumerate() {
                for key in &group.keys {
                    positions.insert(key.clone(), group_index);
                }
            }
        }

        for default_group in default_navigation_groups() {
            let missing: Vec<_> = default_group
                .keys
                .iter()
                .filter(|key| !positions.contains_key(*key))
                .cloned()
                .collect();
            if missing.is_empty() {
                continue;
            }

            let target = default_group
                .keys
                .iter()
                .find_map(|key| positions.get(key).copied());
            let target = target.unwrap_or_else(|| {
                self.nav_groups.push(NavigationGroup {
                    name: default_group.name,
                    show_name: default_group.show_name,
                    keys: Vec::new(),
                });
                self.nav_groups.len() - 1
            });
            for key in missing {
                positions.insert(key.clone(), target);
                self.nav_groups[target].keys.push(key);
            }
        }

        self.hidden_keys.retain(|key| {
            key != SidebarItem::Home.key()
                && (known.contains(key)
                    || matches!(key.as_str(), MY_PLAYLISTS_KEY | SUBSCRIBED_PLAYLISTS_KEY)
                    || is_playlist_key(key))
        });
        normalize_order(&mut self.playlist_order.my_local);
        normalize_order(&mut self.playlist_order.my_online);
        normalize_order(&mut self.playlist_order.subscribed);
    }

    pub fn navigation_sections(
        &self,
        media_sources_enabled: bool,
        downloads_enabled: bool,
    ) -> Vec<NavigationSection> {
        let mut sections = Vec::new();
        for group in &self.nav_groups {
            let items: Vec<_> = group
                .keys
                .iter()
                .filter_map(|key| SidebarItem::from_key(key))
                .filter(|item| item.pinned() || !self.hidden_keys.contains(item.key()))
                .filter(|item| *item != SidebarItem::MediaSources || media_sources_enabled)
                .filter(|item| *item != SidebarItem::Downloads || downloads_enabled)
                .collect();
            if items.is_empty() && !self.keep_empty_divider {
                continue;
            }

            let title = (group.show_name && !group.name.trim().is_empty())
                .then(|| group.name.trim().to_owned());
            let divider_before = !sections.is_empty()
                && !items.is_empty()
                && (title.is_none() || self.name_with_divider);
            sections.push(NavigationSection {
                title,
                divider_before,
                items,
            });
        }
        sections
    }

    pub fn playlist_order(&self, online: bool, subscribed: bool) -> &[String] {
        if subscribed {
            &self.playlist_order.subscribed
        } else if online {
            &self.playlist_order.my_online
        } else {
            &self.playlist_order.my_local
        }
    }

    /// Apply editor changes over the latest saved state without restoring playlist keys that a
    /// concurrent successful refresh already pruned.
    pub fn merge_editor_draft(baseline: &Self, mut draft: Self, current: &Self) -> Self {
        let mut hidden_keys = current.hidden_keys.clone();
        hidden_keys.extend(draft.hidden_keys.difference(&baseline.hidden_keys).cloned());
        for key in baseline.hidden_keys.difference(&draft.hidden_keys) {
            hidden_keys.remove(key);
        }
        draft.hidden_keys = hidden_keys;
        draft.playlist_order.my_local = merge_order(
            &baseline.playlist_order.my_local,
            &draft.playlist_order.my_local,
            &current.playlist_order.my_local,
        );
        draft.playlist_order.my_online = merge_order(
            &baseline.playlist_order.my_online,
            &draft.playlist_order.my_online,
            &current.playlist_order.my_online,
        );
        draft.playlist_order.subscribed = merge_order(
            &baseline.playlist_order.subscribed,
            &draft.playlist_order.subscribed,
            &current.playlist_order.subscribed,
        );
        draft
    }

    /// Remove stale persisted playlist routes only after the corresponding source loaded.
    pub fn prune_playlists(&mut self, online: bool, existing: &BTreeSet<String>) -> bool {
        let mut changed = false;
        if online {
            let my_online_len = self.playlist_order.my_online.len();
            self.playlist_order
                .my_online
                .retain(|key| existing.contains(key));
            changed |= self.playlist_order.my_online.len() != my_online_len;
            let subscribed_len = self.playlist_order.subscribed.len();
            self.playlist_order
                .subscribed
                .retain(|key| existing.contains(key));
            changed |= self.playlist_order.subscribed.len() != subscribed_len;
        } else {
            let my_local_len = self.playlist_order.my_local.len();
            self.playlist_order
                .my_local
                .retain(|key| existing.contains(key));
            changed |= self.playlist_order.my_local.len() != my_local_len;
        }
        self.hidden_keys.retain(|key| {
            let keep = if online {
                !is_online_playlist_key(key) || existing.contains(key)
            } else {
                !is_local_playlist_key(key) || existing.contains(key)
            };
            changed |= !keep;
            keep
        });
        changed
    }
}

fn merge_order(baseline: &[String], draft: &[String], current: &[String]) -> Vec<String> {
    if baseline == draft {
        return current.to_vec();
    }

    let pruned: HashSet<_> = baseline
        .iter()
        .filter(|key| !current.contains(key))
        .cloned()
        .collect();
    draft
        .iter()
        .filter(|key| !pruned.contains(*key))
        .cloned()
        .collect()
}

pub fn navigation_height(sections: &[NavigationSection], expansion: f32) -> f32 {
    sections
        .iter()
        .map(|section| {
            section.items.len() as f32 * 46.
                + section.title.as_ref().map_or(0., |_| 40. * expansion)
                + if section.divider_before { 6. } else { 0. }
        })
        .sum()
}

pub fn ordered_indices(available: &[String], saved: &[String]) -> Vec<usize> {
    let positions: HashMap<_, _> = available
        .iter()
        .enumerate()
        .map(|(index, key)| (key.as_str(), index))
        .collect();
    let mut saved_indices = Vec::with_capacity(available.len());
    let mut seen_saved = HashSet::new();
    for key in saved {
        if let Some(index) = positions.get(key.as_str()).copied()
            && seen_saved.insert(index)
        {
            saved_indices.push(index);
        }
    }

    let mut result = Vec::with_capacity(available.len());
    for index in 0..available.len() {
        if !seen_saved.contains(&index) {
            result.push(index);
        }
    }
    result.extend(saved_indices);
    result
}

pub fn default_navigation_groups() -> Vec<NavigationGroup> {
    use SidebarItem as Item;
    vec![
        NavigationGroup {
            name: String::new(),
            show_name: false,
            keys: [
                Item::Home,
                Item::Library,
                Item::Artists,
                Item::Albums,
                Item::Folders,
                Item::Statistics,
            ]
            .into_iter()
            .map(|item| item.key().to_owned())
            .collect(),
        },
        NavigationGroup {
            name: String::new(),
            show_name: false,
            keys: [
                Item::Liked,
                Item::Favorites,
                Item::Cloud,
                Item::Downloads,
                Item::MediaSources,
                Item::Recent,
            ]
            .into_iter()
            .map(|item| item.key().to_owned())
            .collect(),
        },
    ]
}

fn normalize_order(order: &mut Vec<String>) {
    let mut seen = HashSet::new();
    order.retain(|key| is_playlist_key(key) && seen.insert(key.clone()));
}

fn is_playlist_key(key: &str) -> bool {
    is_local_playlist_key(key) || is_online_playlist_key(key)
}

fn is_local_playlist_key(key: &str) -> bool {
    key.strip_prefix("/collection/local/playlist/")
        .is_some_and(|id| !id.is_empty())
}

fn is_online_playlist_key(key: &str) -> bool {
    key.strip_prefix("/collection/netease/playlist/")
        .and_then(|id| id.parse::<u64>().ok())
        .is_some_and(|id| id > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_keeps_each_navigation_item_once_and_keeps_home_visible() {
        let mut sidebar = SidebarPreferences {
            nav_groups: vec![
                NavigationGroup {
                    name: "  Main  ".into(),
                    show_name: true,
                    keys: vec![
                        "/".into(),
                        "/library".into(),
                        "/library".into(),
                        "/missing".into(),
                    ],
                },
                NavigationGroup {
                    name: String::new(),
                    show_name: false,
                    keys: Vec::new(),
                },
            ],
            ..SidebarPreferences::default()
        };
        sidebar.hidden_keys.extend(["/".into(), "/missing".into()]);
        sidebar.normalize();

        let keys: Vec<_> = sidebar
            .nav_groups
            .iter()
            .flat_map(|group| group.keys.iter())
            .collect();
        assert_eq!(keys.len(), SidebarItem::ORDERED.len());
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), keys.len());
        assert_eq!(sidebar.nav_groups[0].name, "Main");
        assert!(sidebar.nav_groups.iter().any(|group| group.keys.is_empty()));
        assert!(!sidebar.hidden_keys.contains("/"));
    }

    #[test]
    fn section_rules_keep_empty_groups_and_place_named_group_dividers() {
        let mut sidebar = SidebarPreferences {
            nav_groups: vec![
                NavigationGroup {
                    name: String::new(),
                    show_name: false,
                    keys: vec!["/".into()],
                },
                NavigationGroup {
                    name: "Collections".into(),
                    show_name: true,
                    keys: vec!["/library".into()],
                },
                NavigationGroup {
                    name: "Empty".into(),
                    show_name: true,
                    keys: Vec::new(),
                },
                NavigationGroup {
                    name: String::new(),
                    show_name: false,
                    keys: vec!["/liked".into()],
                },
            ],
            keep_empty_divider: true,
            ..SidebarPreferences::default()
        };
        let sections = sidebar.navigation_sections(true, true);
        assert_eq!(sections.len(), 4);
        assert!(!sections[1].divider_before);
        assert_eq!(sections[2].title.as_deref(), Some("Empty"));
        assert!(sections[3].divider_before);

        sidebar.name_with_divider = true;
        assert!(sidebar.navigation_sections(true, true)[1].divider_before);
    }

    #[test]
    fn normalization_keeps_the_first_group_when_removing_duplicate_keys() {
        let mut sidebar = SidebarPreferences {
            nav_groups: vec![
                NavigationGroup {
                    name: "First".into(),
                    show_name: true,
                    keys: vec!["/".into(), "/liked".into()],
                },
                NavigationGroup {
                    name: "Duplicate".into(),
                    show_name: true,
                    keys: vec!["/liked".into()],
                },
            ],
            ..SidebarPreferences::default()
        };
        sidebar.normalize();

        assert!(sidebar.nav_groups[0].keys.contains(&"/favorites".into()));
        assert!(!sidebar.nav_groups[1].keys.contains(&"/liked".into()));
    }

    #[test]
    fn saved_playlist_order_preserves_unlisted_rows_and_discards_stale_keys() {
        let available = vec!["a".into(), "b".into(), "c".into()];
        let saved = vec!["c".into(), "missing".into(), "c".into()];
        assert_eq!(ordered_indices(&available, &saved), [0, 1, 2]);

        let mut sidebar = SidebarPreferences::default();
        sidebar.playlist_order.my_local = vec![
            "/collection/local/playlist/a".into(),
            "/collection/local/playlist/stale".into(),
        ];
        sidebar.playlist_order.my_online = vec!["/collection/netease/playlist/2".into()];
        sidebar.hidden_keys.extend([
            "/collection/local/playlist/stale".into(),
            "/collection/netease/playlist/3".into(),
        ]);
        assert!(sidebar.prune_playlists(false, &["/collection/local/playlist/a".into()].into()));
        assert_eq!(
            sidebar.playlist_order.my_local,
            ["/collection/local/playlist/a"]
        );
        assert!(
            sidebar
                .playlist_order
                .my_online
                .contains(&"/collection/netease/playlist/2".into())
        );
        assert!(
            !sidebar
                .hidden_keys
                .contains("/collection/local/playlist/stale")
        );
        assert!(
            sidebar
                .hidden_keys
                .contains("/collection/netease/playlist/3")
        );
        assert!(!sidebar.prune_playlists(false, &["/collection/local/playlist/a".into()].into()));
    }

    #[test]
    fn editor_save_keeps_playlist_keys_pruned_during_the_edit() {
        let mut baseline = SidebarPreferences::default();
        baseline
            .hidden_keys
            .extend(["/history".into(), "/collection/local/playlist/a".into()]);
        baseline.playlist_order.my_local = vec!["a".into(), "b".into()];

        let mut draft = baseline.clone();
        draft.hidden_keys.remove("/history");
        draft.hidden_keys.insert("/library".into());
        draft.playlist_order.my_local = vec!["b".into(), "a".into()];

        let mut current = baseline.clone();
        current.hidden_keys.remove("/collection/local/playlist/a");
        current.playlist_order.my_local = vec!["b".into()];

        let merged = SidebarPreferences::merge_editor_draft(&baseline, draft, &current);
        assert!(!merged.hidden_keys.contains("/history"));
        assert!(merged.hidden_keys.contains("/library"));
        assert!(!merged.hidden_keys.contains("/collection/local/playlist/a"));
        assert_eq!(merged.playlist_order.my_local, ["b"]);
    }
}

//! Folder ancestry is derived once with each catalog snapshot, off the UI thread.
use crate::local_catalog::Library;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};
use sumi_application::app_database::LibraryRootSourceKind;

#[derive(Clone, Debug)]
pub struct Folder {
    pub path: String,
    pub name: String,
    pub parent: Option<String>,
    pub depth: usize,
    pub count: usize,
    pub has_children: bool,
}

#[derive(Default)]
pub struct Folders {
    /// Preorder makes both collapsed-tree projection and keyboard navigation cheap.
    pub nodes: Vec<Folder>,
    pub track_count: usize,
}

#[derive(Clone, Copy)]
pub enum TreeKey {
    Up,
    Down,
    Home,
    End,
    Left,
    Right,
    Select,
}

/// Focus and expansion are independent of the selected folder and its track list.
#[derive(Default)]
pub struct TreeState {
    expanded: BTreeSet<String>,
    focused: Option<String>,
    pub visible: Arc<Vec<usize>>,
}

impl TreeState {
    pub fn reset(&mut self, folders: &Folders) {
        self.expanded = folders
            .nodes
            .iter()
            .filter(|node| node.depth == 0)
            .map(|node| node.path.clone())
            .collect();
        self.focused = folders.nodes.first().map(|node| node.path.clone());
        self.refresh(folders);
    }
    pub fn expanded(&self, path: &str) -> bool {
        self.expanded.contains(path)
    }
    pub fn focus(&mut self, path: String) {
        self.focused = Some(path);
    }
    pub fn focused_row(&self, folders: &Folders) -> Option<usize> {
        self.visible
            .iter()
            .position(|&i| Some(&folders.nodes[i].path) == self.focused.as_ref())
    }
    pub fn refresh(&mut self, folders: &Folders) {
        let mut visible = Vec::new();
        let mut collapsed_depth = usize::MAX;
        for (index, node) in folders.nodes.iter().enumerate() {
            if node.depth > collapsed_depth {
                continue;
            }
            collapsed_depth = if node.has_children && !self.expanded(&node.path) {
                node.depth
            } else {
                usize::MAX
            };
            visible.push(index);
        }
        self.visible = Arc::new(visible);
        while self.focused_row(folders).is_none() {
            let parent = self
                .focused
                .as_deref()
                .and_then(|path| folders.get(path))
                .and_then(|node| node.parent.clone());
            self.focused =
                parent.or_else(|| self.visible.first().map(|&i| folders.nodes[i].path.clone()));
            if self.focused.is_none() {
                break;
            }
        }
    }
    pub fn toggle(&mut self, path: &str, folders: &Folders) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.into());
        }
        self.refresh(folders);
    }
    pub fn key(&mut self, key: TreeKey, folders: &Folders) -> Option<String> {
        let row = self.focused_row(folders).unwrap_or(0);
        let &index = self.visible.get(row)?;
        let node = &folders.nodes[index];
        let target = match key {
            TreeKey::Select => return Some(node.path.clone()),
            TreeKey::Up => row.saturating_sub(1),
            TreeKey::Down => (row + 1).min(self.visible.len() - 1),
            TreeKey::Home => 0,
            TreeKey::End => self.visible.len() - 1,
            TreeKey::Right if node.has_children => {
                if !self.expanded(&node.path) {
                    self.expanded.insert(node.path.clone());
                    self.refresh(folders);
                    return None;
                }
                (row + 1).min(self.visible.len() - 1)
            }
            TreeKey::Left if node.has_children && self.expanded(&node.path) => {
                self.expanded.remove(&node.path);
                self.refresh(folders);
                return None;
            }
            TreeKey::Left => self
                .visible
                .iter()
                .position(|&i| Some(&folders.nodes[i].path) == node.parent.as_ref())
                .unwrap_or(row),
            TreeKey::Right => row,
        };
        self.focused = Some(folders.nodes[self.visible[target]].path.clone());
        None
    }
}

pub fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = if let Some(unc) = path.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else {
        path.strip_prefix("//?/").unwrap_or(&path).to_owned()
    };
    if path == "/" {
        path
    } else {
        path.trim_end_matches('/').into()
    }
}

pub fn contains(parent: &str, path: &str) -> bool {
    if parent == "/" {
        return true;
    }
    let parent = parent.to_lowercase();
    let path = path.to_lowercase();
    path == parent
        || path
            .strip_prefix(&parent)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub fn scan_root<'a>(path: &str, roots: &'a [String]) -> &'a str {
    roots
        .iter()
        .filter(|root| contains(root, path))
        .max_by_key(|root| root.len())
        .map(String::as_str)
        .unwrap_or("/")
}

impl Folders {
    pub fn build(library: &Library) -> Self {
        let paths: HashMap<_, _> = library
            .folders
            .iter()
            .map(|folder| (folder.key.as_str(), normalize(&folder.path)))
            .collect();
        let roots: Vec<_> = library
            .roots
            .iter()
            .filter(|root| root.source_kind == LibraryRootSourceKind::Local)
            .map(|root| normalize(&root.source_path))
            .collect();
        let mut counts = HashMap::<&str, usize>::new();
        let mut folder_order = Vec::new();
        for track in library.tracks.iter() {
            let count = counts.entry(&track.folder_key).or_default();
            if *count == 0 {
                folder_order.push(track.folder_key.as_str());
            }
            *count += 1;
        }
        let mut nodes = BTreeMap::<String, Folder>::new();
        let mut track_count = 0;
        for key in folder_order {
            let count = counts[key];
            let Some(path) = paths.get(key) else {
                continue;
            };
            let root = scan_root(path, &roots);
            let relative = if root == "/" {
                path.trim_start_matches('/')
            } else {
                path.get(root.len()..)
                    .unwrap_or_default()
                    .trim_start_matches('/')
            };
            let mut ancestry = vec![root.to_owned()];
            for segment in relative.split('/').filter(|s| !s.is_empty()) {
                let parent = ancestry.last().expect("root");
                ancestry.push(format!("{}/{segment}", parent.trim_end_matches('/')));
            }
            for (depth, path) in ancestry.iter().enumerate() {
                let node = nodes.entry(path.to_lowercase()).or_insert_with(|| Folder {
                    name: path
                        .rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(path)
                        .into(),
                    path: path.clone(),
                    parent: depth.checked_sub(1).map(|i| ancestry[i].clone()),
                    depth,
                    count: 0,
                    has_children: false,
                });
                node.count += count;
                node.has_children |= depth + 1 < ancestry.len();
            }
            track_count += count;
        }
        let mut ordered: Vec<_> = nodes.into_values().collect();
        ordered.sort_by_cached_key(|node| node.name.to_lowercase());
        let mut children: HashMap<Option<String>, Vec<Folder>> = HashMap::new();
        for node in ordered {
            children
                .entry(node.parent.as_ref().map(|path| path.to_lowercase()))
                .or_default()
                .push(node);
        }
        let mut result = Self {
            nodes: Vec::new(),
            track_count,
        };
        let mut stack = children.remove(&None).unwrap_or_default();
        stack.reverse();
        while let Some(node) = stack.pop() {
            if let Some(mut descendants) = children.remove(&Some(node.path.to_lowercase())) {
                descendants.reverse();
                stack.extend(descendants);
            }
            result.nodes.push(node);
        }
        result
    }

    pub fn get(&self, path: &str) -> Option<&Folder> {
        self.nodes.iter().find(|node| node.path == path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_focus_expansion_and_selection_are_separate() {
        let mut first = crate::local_catalog::test_support::track(1, "a", "a.wav");
        first.folder_key = "a".into();
        let mut second = crate::local_catalog::test_support::track(2, "b", "b.wav");
        second.folder_key = "b".into();
        let library = crate::local_catalog::test_support::library(
            vec![first, second],
            vec![
                crate::local_catalog::test_support::folder("a", "D:/Music/Evening/Session 1"),
                crate::local_catalog::test_support::folder("b", "D:/Music/Morning"),
            ],
            vec![crate::local_catalog::test_support::root(
                LibraryRootSourceKind::Local,
                "D:/Music",
            )],
        );
        let folders = Folders::build(&library);
        let mut tree = TreeState::default();
        tree.reset(&folders);
        assert_eq!(tree.visible.len(), 3);
        assert!(tree.key(TreeKey::Down, &folders).is_none());
        assert_eq!(tree.focused.as_deref(), Some("D:/Music/Evening"));
        tree.key(TreeKey::Right, &folders);
        assert_eq!(tree.visible.len(), 4);
        assert_eq!(tree.focused.as_deref(), Some("D:/Music/Evening"));
        tree.key(TreeKey::Right, &folders);
        assert_eq!(
            tree.key(TreeKey::Select, &folders).as_deref(),
            Some("D:/Music/Evening/Session 1")
        );
        tree.key(TreeKey::Left, &folders);
        tree.key(TreeKey::Left, &folders);
        assert_eq!(tree.visible.len(), 3);
        tree.key(TreeKey::End, &folders);
        assert_eq!(tree.focused.as_deref(), Some("D:/Music/Morning"));
        tree.key(TreeKey::Down, &folders);
        assert_eq!(tree.focused.as_deref(), Some("D:/Music/Morning"));
        tree.key(TreeKey::Home, &folders);
        tree.key(TreeKey::Up, &folders);
        assert_eq!(tree.focused.as_deref(), Some("D:/Music"));
        // Collapsing an ancestor must never leave focus on an invisible descendant.
        tree.focus("D:/Music/Morning".into());
        tree.toggle("D:/Music", &folders);
        assert_eq!(tree.focused.as_deref(), Some("D:/Music"));
        tree.refresh(&Folders::default());
        assert!(tree.key(TreeKey::Select, &Folders::default()).is_none());
    }
    #[test]
    fn longest_root_and_segment_boundaries_keep_sibling_folders_separate() {
        let mut first = crate::local_catalog::test_support::track(1, "a", "a.wav");
        first.folder_key = "a".into();
        let mut second = crate::local_catalog::test_support::track(2, "b", "b.wav");
        second.folder_key = "b".into();
        let mut third = crate::local_catalog::test_support::track(3, "c", "c.wav");
        third.folder_key = "c".into();
        let library = crate::local_catalog::test_support::library(
            vec![first, second, third],
            vec![
                crate::local_catalog::test_support::folder("a", "D:/Music/Album"),
                crate::local_catalog::test_support::folder("b", "D:/Music/Live/Set"),
                crate::local_catalog::test_support::folder("c", "D:/Music2"),
            ],
            vec![
                crate::local_catalog::test_support::root(
                    LibraryRootSourceKind::Local,
                    r"\\?\D:\Music",
                ),
                crate::local_catalog::test_support::root(
                    LibraryRootSourceKind::Local,
                    "D:/Music/Live",
                ),
            ],
        );
        let folders = Folders::build(&library);
        assert_eq!(folders.track_count, 3);
        assert_eq!(folders.get("D:/Music").expect("root").count, 1);
        assert_eq!(folders.get("D:/Music/Live").expect("nested root").depth, 0);
        assert_eq!(folders.get("D:/Music/Live/Set").expect("child").count, 1);
        assert_eq!(folders.get("/").expect("unmatched root").count, 1);
        assert!(!contains("D:/Music", "D:/Music2"));
        assert!(contains("D:/Music", "d:/music/Album"));
        let filter = crate::local_catalog::TrackScope {
            route: crate::navigation::Route::Folders,
            folder_path: Some("D:/Music".into()),
        };
        assert_eq!(filter.indices(&library), vec![0]);
        let unmatched = crate::local_catalog::TrackScope {
            folder_path: Some("/D:/Music2".into()),
            ..filter
        };
        assert_eq!(unmatched.indices(&library), vec![2]);
        assert_eq!(normalize("\\\\?\\UNC\\server\\share\\"), "//server/share");
    }
}

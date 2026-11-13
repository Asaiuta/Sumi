//! Selection follows stable identities across filtering and catalog refreshes.
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TrackId {
    Local(String),
    Online(u64),
}

#[derive(Default)]
pub struct Selection {
    pub active: bool,
    pub epoch: u64,
    local: HashSet<String>,
    online: HashSet<u64>,
    selected_visible: usize,
}
impl Selection {
    pub fn enter(&mut self) {
        self.exit();
        self.active = true;
    }
    pub fn exit(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.active = false;
        self.local.clear();
        self.online.clear();
        self.selected_visible = 0;
    }
    pub fn len(&self) -> usize {
        self.local.len() + self.online.len()
    }
    pub fn contains_local(&self, id: &str) -> bool {
        self.local.contains(id)
    }
    pub fn contains_online(&self, id: u64) -> bool {
        self.online.contains(&id)
    }
    pub fn contains(&self, id: &TrackId) -> bool {
        match id {
            TrackId::Local(id) => self.contains_local(id),
            TrackId::Online(id) => self.contains_online(*id),
        }
    }
    /// Row clicks operate on the current projection, so update its count in O(1).
    pub fn toggle_visible(&mut self, id: TrackId) {
        if self.contains(&id) {
            self.selected_visible -= 1;
        } else {
            self.selected_visible += 1;
        }
        self.toggle(id);
    }
    pub fn toggle(&mut self, id: TrackId) {
        match id {
            TrackId::Local(id) => {
                if !self.local.remove(&id) {
                    self.local.insert(id);
                }
            }
            TrackId::Online(id) => {
                if !self.online.remove(&id) {
                    self.online.insert(id);
                }
            }
        }
    }
    pub fn summarize(&mut self, selected_visible: usize) {
        self.selected_visible = selected_visible;
    }
    pub fn all_visible(&self, visible: usize) -> bool {
        visible > 0 && self.selected_visible == visible
    }
    pub fn toggle_all(&mut self, visible: Vec<TrackId>) {
        let clear = !visible.is_empty() && visible.iter().all(|id| self.contains(id));
        self.local.clear();
        self.online.clear();
        if !clear {
            for id in visible {
                self.insert(id);
            }
        }
        self.selected_visible = self.len();
    }
    fn insert(&mut self, id: TrackId) {
        match id {
            TrackId::Local(id) => {
                self.local.insert(id);
            }
            TrackId::Online(id) => {
                self.online.insert(id);
            }
        }
    }
    pub fn invert(&mut self, visible: Vec<TrackId>) {
        let inverse: Vec<_> = visible
            .into_iter()
            .filter(|id| !self.contains(id))
            .collect();
        self.local.clear();
        self.online.clear();
        for id in inverse {
            self.insert(id);
        }
        self.selected_visible = self.len();
    }
    /// Check only selected identities against existing membership indexes.
    pub fn retain(&mut self, local: impl Fn(&str) -> bool, online: impl Fn(u64) -> bool) {
        self.local.retain(|id| local(id));
        self.online.retain(|id| online(*id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_preserves_identity_across_filter_reorder_and_removal() {
        let a = TrackId::Local("a".into());
        let b = TrackId::Local("b".into());
        let c = TrackId::Online(1);
        let mut selection = Selection::default();
        selection.enter();
        selection.toggle(a.clone());
        selection.toggle(c.clone());
        selection.retain(|id| id == "a" || id == "b", |id| id == 1);
        assert!(selection.contains(&a));
        selection.invert(vec![b.clone(), a.clone()]);
        assert!(selection.contains(&b));
        assert_eq!(selection.len(), 1);
        selection.retain(|id| id == "a", |id| id == 1);
        assert_eq!(selection.len(), 0);
        selection.toggle_all(vec![a.clone(), a.clone()]);
        assert_eq!(selection.len(), 1);
        selection.toggle_all(vec![a]);
        assert_eq!(selection.len(), 0);
        selection.summarize(0);
        selection.toggle_visible(b.clone());
        assert!(selection.all_visible(1));
        selection.toggle_visible(b);
        assert!(!selection.all_visible(1));
        selection.exit();
        assert!(!selection.active);
        assert!(!selection.all_visible(0));
    }
}

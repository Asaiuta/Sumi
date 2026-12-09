//! Selection follows stable identities across filtering and catalog refreshes.
use std::{collections::HashSet, hash::Hash};
use sumi_application::TrackId;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TrackRef {
    Local(String),
    Online(TrackId),
}

impl TrackRef {
    /// Local tracks and NCM tracks can be added to the playlist types this app supports.
    pub fn supports_playlist_addition(&self) -> bool {
        matches!(self, Self::Local(_) | Self::Online(TrackId::Ncm(_)))
    }
}

/// The liked page can show either local catalog keys or provider identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelectionKey {
    Local(i64),
    Online(TrackId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionCommand {
    SelectAll,
    Invert,
    Exit,
}

pub struct Selection<K> {
    pub active: bool,
    pub epoch: u64,
    selected: HashSet<K>,
    selected_visible: usize,
}
impl<K> Default for Selection<K> {
    fn default() -> Self {
        Self {
            active: false,
            epoch: 0,
            selected: HashSet::new(),
            selected_visible: 0,
        }
    }
}

impl<K: Copy + Eq + Hash> Selection<K> {
    pub fn enter(&mut self) {
        self.exit();
        self.active = true;
    }
    pub fn exit(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.active = false;
        self.selected.clear();
        self.selected_visible = 0;
    }
    /// An asynchronous action may only clear the selection session it captured.
    pub fn complete(&mut self, epoch: u64) {
        if self.epoch == epoch {
            self.exit();
        }
    }
    pub fn len(&self) -> usize {
        self.selected.len()
    }
    pub fn contains(&self, id: K) -> bool {
        self.selected.contains(&id)
    }
    /// Row clicks operate on the current projection, so update its count in O(1).
    pub fn toggle_visible(&mut self, id: K) {
        if self.contains(id) {
            self.selected_visible -= 1;
        } else {
            self.selected_visible += 1;
        }
        self.toggle(id);
    }
    fn toggle(&mut self, id: K) {
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
    }
    pub fn summarize(&mut self, selected_visible: usize) {
        self.selected_visible = selected_visible;
    }
    pub fn all_visible(&self, visible: usize) -> bool {
        visible > 0 && self.selected_visible == visible
    }
    pub fn toggle_all(&mut self, visible: impl Iterator<Item = K> + Clone) {
        let clear = visible.clone().all(|id| self.contains(id));
        self.selected.clear();
        if !clear {
            self.selected.extend(visible);
        }
        self.selected_visible = self.len();
    }
    pub fn invert(&mut self, visible: impl Iterator<Item = K>) {
        self.selected = visible.filter(|id| !self.contains(*id)).collect();
        self.selected_visible = self.len();
    }
    /// Apply the toolbar's visible-projection command at the selection owner.
    pub fn apply_visible_command(
        &mut self,
        command: SelectionCommand,
        visible: impl Iterator<Item = K> + Clone,
    ) {
        match command {
            SelectionCommand::SelectAll => self.toggle_all(visible),
            SelectionCommand::Invert => self.invert(visible),
            SelectionCommand::Exit => self.exit(),
        }
    }
    /// Reconcile a changed collection without allocating a full membership index.
    /// The caller summarizes the new visible projection after reconciliation.
    pub fn retain_available(&mut self, available: impl Iterator<Item = K>) {
        if !self.selected.is_empty() {
            self.selected = available.filter(|id| self.contains(*id)).collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_addition_support_matches_available_playlist_apis() {
        assert!(TrackRef::Local("local-id".into()).supports_playlist_addition());
        assert!(TrackRef::Online(TrackId::Ncm(42)).supports_playlist_addition());
        assert!(!TrackRef::Online(TrackId::Qq(*b"001qvvgF38HVc4")).supports_playlist_addition());
        assert!(!TrackRef::Online(TrackId::Kugou([0; 16])).supports_playlist_addition());
    }

    #[test]
    fn selection_preserves_identity_across_filter_reorder_and_removal() {
        let a = SelectionKey::Local(1);
        let b = SelectionKey::Local(2);
        let c = SelectionKey::Online(TrackId::Ncm(1));
        let mut selection = Selection::default();
        selection.enter();
        selection.toggle(a);
        selection.toggle(c);
        assert_eq!(selection.len(), 2);
        selection.retain_available([b, a, c].into_iter());
        assert!(selection.contains(a));
        selection.invert([b, a].into_iter());
        assert!(selection.contains(b));
        assert_eq!(selection.len(), 1);
        selection.retain_available([a, c].into_iter());
        assert_eq!(selection.len(), 0);
        selection.toggle_all([a, a].into_iter());
        assert_eq!(selection.len(), 1);
        selection.toggle_all([a].into_iter());
        assert_eq!(selection.len(), 0);
        selection.summarize(0);
        selection.toggle_visible(b);
        assert!(selection.all_visible(1));
        selection.toggle_visible(b);
        assert!(!selection.all_visible(1));
        selection.exit();
        assert!(!selection.active);
        assert!(!selection.all_visible(0));
    }

    #[test]
    fn bulk_selection_uses_visible_order_membership_and_discards_hidden_selection() {
        let mut selection = Selection::<u64>::default();
        selection.enter();
        selection.toggle_all([1, 2, 3].into_iter());
        selection.summarize(1);
        assert!(!selection.all_visible(2));
        selection.toggle_all([3, 4].into_iter());
        assert_eq!(selection.len(), 2);
        assert!(selection.all_visible(2));
        assert!(!selection.contains(1));
        selection.invert([4, 5, 5].into_iter());
        assert_eq!(selection.len(), 1);
        assert!(selection.contains(5));
        selection.toggle_all(std::iter::empty());
        assert_eq!(selection.len(), 0);
        assert!(!selection.all_visible(0));
    }

    #[test]
    fn visible_commands_share_selection_ownership_and_exit_epoch() {
        let mut selection = Selection::<u64>::default();
        selection.enter();
        selection.apply_visible_command(SelectionCommand::SelectAll, [1, 2].into_iter());
        assert_eq!(selection.len(), 2);
        selection.apply_visible_command(SelectionCommand::Invert, [2, 3].into_iter());
        assert_eq!(selection.len(), 1);
        assert!(selection.contains(3));
        let epoch = selection.epoch;
        selection.apply_visible_command(SelectionCommand::Exit, std::iter::empty());
        assert!(!selection.active);
        assert_eq!(selection.epoch, epoch.wrapping_add(1));
        assert_eq!(selection.len(), 0);
    }

    #[test]
    fn refreshed_keys_do_not_inherit_selection_and_new_sessions_change_epoch() {
        let mut selection = Selection::<u64>::default();
        selection.enter();
        let previous = selection.epoch;
        selection.toggle_all([11, 12].into_iter());
        // A removed/reindexed file has a new catalog key; it is not reselected.
        selection.retain_available([12, 31].into_iter());
        selection.summarize(1);
        assert!(selection.contains(12));
        assert!(!selection.contains(11));
        assert!(!selection.contains(31));
        selection.enter();
        assert_ne!(selection.epoch, previous);
        selection.toggle_visible(31);
        selection.complete(previous);
        assert!(selection.active);
        assert!(selection.contains(31));
        selection.complete(selection.epoch);
        assert!(!selection.active);
        selection.enter();
        assert!(selection.active);
        assert_eq!(selection.len(), 0);
        assert!(!selection.all_visible(1));
    }
}

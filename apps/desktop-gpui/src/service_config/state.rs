//! Deterministic draft reconciliation; this module does not spawn or cancel work.
use super::{Configuration, EditMode};
use crate::i18n::Message;
use std::collections::VecDeque;
#[cfg(test)]
mod tests;

pub(super) enum Operation<T: Configuration> {
    Load,
    Commit { base: T, change: T::Change },
}

#[derive(Clone, Copy)]
enum Running {
    Load,
    Commit,
}

pub(super) struct State<T: Configuration> {
    pub value: Option<T>,
    pub error: Option<Message>,
    pub refresh_pending: bool,
    confirmed: Option<T>,
    pending: VecDeque<T::Change>,
    running: Option<Running>,
    commit_failed: bool,
}

impl<T: Configuration> Default for State<T> {
    fn default() -> Self {
        Self {
            value: None,
            error: None,
            refresh_pending: false,
            confirmed: None,
            pending: VecDeque::new(),
            running: None,
            commit_failed: false,
        }
    }
}

impl<T: Configuration> State<T> {
    pub fn disabled(&self) -> bool {
        self.value.is_none()
            || (matches!(T::EDIT_MODE, EditMode::Confirmed)
                && (matches!(self.running, Some(Running::Commit)) || self.error.is_some()))
    }

    pub fn retry(&mut self) {
        self.error = None;
        self.commit_failed = false;
        self.refresh_pending = true;
    }

    pub fn change(&mut self, change: T::Change) {
        if self.disabled() {
            return;
        }
        let Some(value) = self.value.as_mut() else {
            return;
        };
        value.apply(&change);
        self.pending.retain(|old| !T::same_field(old, &change));
        self.pending.push_back(change);
    }

    pub fn next(&mut self) -> Option<Operation<T>> {
        if self.running.is_some() {
            return None;
        }
        if let Some(change) = self.pending.pop_front() {
            let base = self
                .confirmed
                .clone()
                .expect("edits require a loaded value");
            self.running = Some(Running::Commit);
            return Some(Operation::Commit { base, change });
        }
        if std::mem::take(&mut self.refresh_pending) {
            self.running = Some(Running::Load);
            return Some(Operation::Load);
        }
        None
    }

    /// Returns whether a mutation committed, for the playback projection invalidation.
    pub fn complete(&mut self, result: Result<T, Message>) -> bool {
        let mutation = matches!(self.running.take(), Some(Running::Commit));
        let committed = mutation && result.is_ok();
        match result {
            Ok(value) => {
                self.confirmed = Some(value);
                if mutation || !self.commit_failed {
                    self.error = None;
                    self.commit_failed = false;
                }
            }
            Err(error) => {
                if mutation || !self.commit_failed {
                    self.error = Some(error);
                }
                if mutation {
                    self.commit_failed = true;
                    self.pending.clear();
                    // Conflicts and partially applied failures need a fresh authoritative base.
                    self.refresh_pending = true;
                }
            }
        }
        self.value = self.confirmed.clone();
        if let Some(value) = &mut self.value {
            for change in &self.pending {
                value.apply(change);
            }
        }
        committed
    }
}

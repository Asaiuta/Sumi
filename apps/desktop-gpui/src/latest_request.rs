//! Bounded work lane: one running request and one replaceable pending intent.
pub struct LatestRequest<T> {
    generation: u64,
    running: Option<u64>,
    pending: Option<(u64, T)>,
}

impl<T> Default for LatestRequest<T> {
    fn default() -> Self {
        Self {
            generation: 0,
            running: None,
            pending: None,
        }
    }
}
impl<T> LatestRequest<T> {
    pub fn invalidate(&mut self) {
        self.generation += 1;
        self.pending = None;
    }
    pub fn abandon_running(&mut self) {
        self.generation += 1;
        self.running = None;
        self.pending = None;
    }
    pub fn replace(&mut self, request: T) {
        self.invalidate();
        self.pending = Some((self.generation, request));
    }
    pub fn start(&mut self) -> Option<(u64, T)> {
        if self.running.is_some() {
            return None;
        }
        let (generation, request) = self.pending.take()?;
        self.running = Some(generation);
        Some((generation, request))
    }
    pub fn finish(&mut self, generation: u64) -> bool {
        if self.running != Some(generation) {
            return false;
        }
        self.running = None;
        generation == self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_replace_pending_work_and_reject_stale_completion() {
        let mut lane = LatestRequest::default();
        lane.replace("first");
        let (old, _) = lane.start().unwrap();
        for query in ["second", "third", "latest"] {
            lane.replace(query);
            assert!(lane.start().is_none());
        }
        assert!(!lane.finish(old));
        let (latest, query) = lane.start().unwrap();
        assert_eq!(query, "latest");
        assert!(lane.finish(latest));
        assert!(lane.start().is_none());
    }
    #[test]
    fn invalidation_does_not_interrupt_an_independent_lane() {
        let mut suggestions = LatestRequest::default();
        let mut results = LatestRequest::default();
        suggestions.replace("first");
        let (old, _) = suggestions.start().unwrap();
        suggestions.replace("pending");
        results.replace("page");
        let (page, _) = results.start().unwrap();
        suggestions.invalidate();
        assert!(!suggestions.finish(old));
        assert!(suggestions.start().is_none());
        assert!(results.finish(page));
    }

    #[test]
    fn abandoned_running_work_does_not_block_a_replacement() {
        let mut lane = LatestRequest::default();
        lane.replace("old source");
        let (old_generation, _) = lane.start().unwrap();
        lane.abandon_running();
        lane.replace("new source");
        let (new_generation, source) = lane.start().unwrap();
        assert_eq!(source, "new source");
        assert!(!lane.finish(old_generation));
        assert!(lane.finish(new_generation));
    }
}

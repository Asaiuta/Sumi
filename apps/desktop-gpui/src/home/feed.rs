use super::data::Feed;
use crate::latest_request::LatestRequest;
use std::time::{Duration, Instant};

/// One cached account, one running request and one replaceable refresh intent.
#[derive(Default)]
pub(super) struct FeedState {
    pub value: Feed,
    pub error: Option<crate::i18n::Message>,
    loaded: Option<Instant>,
    lane: LatestRequest<()>,
}

impl FeedState {
    pub fn activate(&mut self) {
        if !self
            .loaded
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1800))
        {
            self.refresh();
        }
    }

    pub fn deactivate(&mut self) {
        self.lane.invalidate();
    }

    pub fn account_changed(&mut self, active: bool) {
        self.value = Feed::default();
        self.error = None;
        self.loaded = None;
        self.lane.invalidate();
        if active {
            self.refresh();
        }
    }

    pub fn refresh(&mut self) {
        self.loaded = None;
        self.lane.replace(());
    }

    pub fn start(&mut self) -> Option<u64> {
        self.lane.start().map(|(generation, ())| generation)
    }

    pub fn finish(&mut self, generation: u64, result: Result<Feed, crate::i18n::Message>) -> bool {
        if !self.lane.finish(generation) {
            return false;
        }
        match result {
            Ok(feed) => {
                // Partial failures are visible and retryable, never cached as success.
                self.loaded = feed.errors.is_empty().then(Instant::now);
                self.value = feed;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::data::{Card, FeedError};

    fn feed(id: u64) -> Feed {
        Feed {
            authenticated: true,
            recommended_playlists: vec![Card {
                id,
                title: id.to_string(),
                subtitle: None,
                cover_url: None,
            }],
            ..Feed::default()
        }
    }

    #[test]
    fn account_switch_clears_cache_and_rejects_held_success_and_error() {
        for result in [Ok(feed(7)), Err("old account failure".into())] {
            let mut state = FeedState::default();
            state.activate();
            let first = state.start().unwrap();
            assert!(state.finish(first, Ok(feed(7))));
            state.activate();
            assert!(state.start().is_none()); // cache hit
            state.refresh();
            let held = state.start().unwrap();
            for _ in 0..100 {
                state.account_changed(true);
                assert!(state.start().is_none());
            }
            assert!(state.value.recommended_playlists.is_empty());
            assert!(!state.finish(held, result));
            assert!(state.error.is_none());
            let latest = state.start().unwrap();
            assert!(state.finish(latest, Ok(feed(8))));
            assert_eq!(state.value.recommended_playlists[0].id, 8);
            assert!(state.start().is_none());
        }
    }

    #[test]
    fn inactive_account_change_has_no_work_and_partial_failure_is_retryable() {
        let mut state = FeedState::default();
        state.activate();
        let held = state.start().unwrap();
        state.deactivate();
        state.account_changed(false);
        assert!(!state.finish(held, Ok(feed(7))));
        assert!(state.start().is_none());
        state.activate();
        let next = state.start().unwrap();
        let mut partial = feed(8);
        partial.errors.push(FeedError {
            section: "radar_playlists".into(),
            message: "fixture".into(),
        });
        assert!(state.finish(next, Ok(partial)));
        assert!(state.loaded.is_none());
        assert!(state.start().is_none()); // no automatic retry loop
        state.activate();
        assert!(state.start().is_some());
    }
}

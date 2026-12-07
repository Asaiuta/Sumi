use super::{Operation, State};
use crate::i18n::Message;
use crate::service_config::{Configuration, EditMode};
use sumi_application::application::AppServices;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    level: u8,
    enabled: bool,
    revision: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Level(u8),
    Enabled(bool),
}

impl Configuration for Draft {
    type Change = Change;
    const TOPIC: u32 = 0;
    const EDIT_MODE: EditMode = EditMode::Draft;

    async fn load(_: &AppServices) -> anyhow::Result<Self> {
        unreachable!("state tests provide load replies directly")
    }

    async fn commit(&self, _: &AppServices, _: Change) -> anyhow::Result<Self> {
        unreachable!("state tests provide commit replies directly")
    }

    fn apply(&mut self, change: &Change) {
        match *change {
            Change::Level(level) => self.level = level,
            Change::Enabled(enabled) => self.enabled = enabled,
        }
    }

    fn same_field(left: &Change, right: &Change) -> bool {
        matches!(
            (left, right),
            (Change::Level(_), Change::Level(_)) | (Change::Enabled(_), Change::Enabled(_))
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Confirmed(Draft);

impl Configuration for Confirmed {
    type Change = Change;
    const TOPIC: u32 = 0;
    const EDIT_MODE: EditMode = EditMode::Confirmed;

    async fn load(_: &AppServices) -> anyhow::Result<Self> {
        unreachable!("state tests provide load replies directly")
    }

    async fn commit(&self, _: &AppServices, _: Change) -> anyhow::Result<Self> {
        unreachable!("state tests provide commit replies directly")
    }

    fn apply(&mut self, change: &Change) {
        self.0.apply(change);
    }

    fn same_field(left: &Change, right: &Change) -> bool {
        Draft::same_field(left, right)
    }
}

fn settings(level: u8, enabled: bool, revision: u32) -> Draft {
    Draft {
        level,
        enabled,
        revision,
    }
}

fn failure(detail: &str) -> Message {
    Message::Literal(detail.to_owned())
}

fn loaded<T: Configuration>(value: T) -> State<T> {
    let mut state = State::default();
    state.retry();
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(!state.complete(Ok(value)), "a load is not a mutation");
    state
}

fn take_commit<T: Configuration>(state: &mut State<T>) -> (T, T::Change) {
    match state.next() {
        Some(Operation::Commit { base, change }) => (base, change),
        Some(Operation::Load) => panic!("expected a queued commit, got a load"),
        None => panic!("expected a queued commit, got no operation"),
    }
}

#[test]
fn draft_rejects_edits_until_initial_load_succeeds() {
    let mut state = State::<Draft>::default();
    assert!(state.disabled());
    state.change(Change::Level(20));
    assert_eq!(state.value, None);
    assert!(state.next().is_none());

    state.retry();
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(state.disabled());
    state.change(Change::Enabled(true));
    assert!(state.next().is_none(), "initial load owns the request lane");
    assert!(!state.complete(Err(failure("initial read failed"))));
    assert!(state.disabled());
    state.change(Change::Level(30));
    assert_eq!(state.value, None);
    assert!(state.next().is_none());

    state.retry();
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(!state.complete(Ok(settings(10, false, 1))));
    assert!(!state.disabled());
    assert_eq!(state.value, Some(settings(10, false, 1)));
    assert!(state.error.is_none());
    assert!(state.next().is_none(), "rejected edits must not be queued");
}

#[test]
fn confirmed_rejects_actions_before_initial_load() {
    let mut state = State::<Confirmed>::default();
    assert!(state.disabled());
    state.change(Change::Enabled(true));
    assert!(state.next().is_none());

    state.retry();
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(state.disabled());
    state.change(Change::Level(20));
    assert_eq!(state.value, None);
    assert!(!state.complete(Ok(Confirmed(settings(10, false, 1)))));
    assert!(!state.disabled());
    assert_eq!(state.value, Some(Confirmed(settings(10, false, 1))));
    assert!(
        state.next().is_none(),
        "rejected actions must not survive load"
    );
}

#[test]
fn draft_replays_edits_after_background_load_and_commits_from_new_base() {
    let mut state = loaded(settings(10, false, 1));
    state.refresh_pending = true;
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert_eq!(state.value, Some(settings(10, false, 1)));
    assert!(
        !state.disabled(),
        "retained settings remain editable during load"
    );

    state.change(Change::Level(30));
    assert_eq!(state.value, Some(settings(30, false, 1)));
    assert!(
        state.next().is_none(),
        "edits must wait for the running load"
    );
    assert!(!state.complete(Ok(settings(12, true, 2))));
    assert_eq!(state.value, Some(settings(30, true, 2)));

    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(12, true, 2));
    assert_eq!(change, Change::Level(30));
    assert!(!state.disabled());
    assert!(state.complete(Ok(settings(29, true, 3))));
    assert_eq!(state.value, Some(settings(29, true, 3)));
    assert!(state.next().is_none());
}

#[test]
fn confirmed_background_load_accepts_and_replays_queued_action() {
    let mut state = loaded(Confirmed(settings(10, false, 1)));
    state.refresh_pending = true;
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert_eq!(state.value, Some(Confirmed(settings(10, false, 1))));
    assert!(
        !state.disabled(),
        "a background read must not disable actions"
    );

    state.change(Change::Enabled(true));
    assert!(state.next().is_none());
    assert!(!state.complete(Ok(Confirmed(settings(12, false, 2)))));
    assert_eq!(state.value, Some(Confirmed(settings(12, true, 2))));

    let (base, change) = take_commit(&mut state);
    assert_eq!(base, Confirmed(settings(12, false, 2)));
    assert_eq!(change, Change::Enabled(true));
    assert!(
        state.disabled(),
        "the accepted action now owns the commit lane"
    );
    assert!(state.complete(Ok(Confirmed(settings(12, true, 3)))));
    assert!(!state.disabled());
    assert!(state.next().is_none());
}

#[test]
fn pending_assignments_coalesce_without_replacing_inflight_or_other_fields() {
    let mut state = loaded(settings(10, false, 1));
    state.change(Change::Level(20));
    let (first_base, first_change) = take_commit(&mut state);
    assert!(
        !state.disabled(),
        "draft edits remain available during commit"
    );

    state.change(Change::Level(30));
    state.change(Change::Enabled(true));
    state.change(Change::Level(40));
    assert_eq!(state.value, Some(settings(40, true, 1)));
    assert!(state.next().is_none(), "only one request may run at a time");
    assert_eq!(first_base, settings(10, false, 1));
    assert_eq!(first_change, Change::Level(20));
    assert!(state.complete(Ok(settings(21, false, 2))));
    assert_eq!(state.value, Some(settings(40, true, 2)));

    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(21, false, 2));
    assert_eq!(change, Change::Enabled(true));
    assert!(state.complete(Ok(settings(21, true, 3))));
    assert_eq!(state.value, Some(settings(40, true, 3)));

    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(21, true, 3));
    assert_eq!(
        change,
        Change::Level(40),
        "only the latest unsent level survives"
    );
    assert!(state.complete(Ok(settings(40, true, 4))));
    assert_eq!(state.value, Some(settings(40, true, 4)));
    assert!(
        state.next().is_none(),
        "superseded level must not be committed"
    );
}

#[test]
fn pending_commit_runs_before_requested_refresh() {
    let mut state = loaded(settings(10, false, 1));
    state.change(Change::Level(20));
    state.refresh_pending = true;

    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(10, false, 1));
    assert_eq!(change, Change::Level(20));
    assert!(state.next().is_none());
    assert!(state.complete(Ok(settings(20, false, 2))));

    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(!state.complete(Ok(settings(20, true, 3))));
    assert_eq!(state.value, Some(settings(20, true, 3)));
    assert!(state.next().is_none());
}

#[test]
fn later_commit_uses_previous_successful_reply_as_base() {
    let mut state = loaded(settings(10, false, 1));
    state.change(Change::Level(20));
    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(10, false, 1));
    assert_eq!(change, Change::Level(20));
    assert!(state.complete(Ok(settings(18, true, 7))));
    assert_eq!(state.value, Some(settings(18, true, 7)));

    state.change(Change::Enabled(false));
    let (base, change) = take_commit(&mut state);
    assert_eq!(
        base,
        settings(18, true, 7),
        "use the normalized service reply"
    );
    assert_eq!(change, Change::Enabled(false));
    assert!(state.complete(Ok(settings(18, false, 8))));
    assert_eq!(state.value, Some(settings(18, false, 8)));
    assert!(state.next().is_none());
}

#[test]
fn failed_load_preserves_pending_edits_and_last_successful_base() {
    let mut state = loaded(settings(10, false, 1));
    state.refresh_pending = true;
    assert!(matches!(state.next(), Some(Operation::Load)));
    state.change(Change::Level(30));
    state.change(Change::Enabled(true));

    assert!(!state.complete(Err(failure("background read failed"))));
    assert_eq!(state.error, Some(failure("background read failed")));
    assert_eq!(state.value, Some(settings(30, true, 1)));
    assert!(
        !state.disabled(),
        "a draft with a retained value remains editable"
    );

    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(10, false, 1));
    assert_eq!(change, Change::Level(30));
    assert!(state.complete(Ok(settings(28, false, 2))));
    assert_eq!(state.value, Some(settings(28, true, 2)));
    assert!(state.error.is_none());

    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(28, false, 2));
    assert_eq!(change, Change::Enabled(true));
    assert!(state.complete(Ok(settings(28, true, 3))));
    assert!(state.next().is_none());
}

#[test]
fn failed_commit_rolls_back_discards_pending_and_forces_load() {
    let mut state = loaded(settings(10, false, 1));
    state.change(Change::Level(20));
    let _ = take_commit(&mut state);
    state.change(Change::Level(30));
    state.change(Change::Enabled(true));
    assert_eq!(state.value, Some(settings(30, true, 1)));

    assert!(!state.complete(Err(failure("write failed"))));
    assert_eq!(state.value, Some(settings(10, false, 1)));
    assert_eq!(state.error, Some(failure("write failed")));
    assert!(
        !state.disabled(),
        "a draft with a value is not disabled by an error"
    );
    assert!(
        matches!(state.next(), Some(Operation::Load)),
        "failure forces a read"
    );
    assert!(state.next().is_none());
    assert!(!state.complete(Ok(settings(17, true, 2))));
    assert_eq!(state.value, Some(settings(17, true, 2)));
    assert_eq!(state.error, Some(failure("write failed")));
    assert!(
        state.next().is_none(),
        "failed and queued edits must all be discarded"
    );
}

#[test]
fn recovery_reads_preserve_write_error_until_a_new_commit_succeeds() {
    let mut state = loaded(settings(10, false, 1));
    state.change(Change::Level(20));
    let _ = take_commit(&mut state);
    assert!(!state.complete(Err(failure("write failed"))));

    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(!state.complete(Err(failure("recovery read failed"))));
    assert_eq!(state.error, Some(failure("write failed")));
    assert_eq!(state.value, Some(settings(10, false, 1)));
    assert!(
        state.next().is_none(),
        "a failed read must not start a retry loop"
    );

    state.refresh_pending = true;
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(!state.complete(Ok(settings(15, true, 2))));
    assert_eq!(state.error, Some(failure("write failed")));
    assert_eq!(state.value, Some(settings(15, true, 2)));
    assert!(!state.disabled());

    state.change(Change::Level(25));
    let (base, change) = take_commit(&mut state);
    assert_eq!(base, settings(15, true, 2));
    assert_eq!(change, Change::Level(25));
    assert!(state.complete(Ok(settings(25, true, 3))));
    assert!(state.error.is_none());
    assert_eq!(state.value, Some(settings(25, true, 3)));
    assert!(state.next().is_none());
}

#[test]
fn explicit_retry_clears_confirmed_error_and_reopens_background_load() {
    let mut state = loaded(Confirmed(settings(10, false, 1)));
    state.change(Change::Level(20));
    let _ = take_commit(&mut state);
    assert!(!state.complete(Err(failure("write failed"))));
    assert!(state.disabled());
    state.change(Change::Enabled(true));
    assert_eq!(state.value, Some(Confirmed(settings(10, false, 1))));

    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(
        state.disabled(),
        "the write error keeps confirmed actions disabled"
    );
    state.change(Change::Level(30));
    assert!(!state.complete(Ok(Confirmed(settings(12, false, 2)))));
    assert_eq!(state.error, Some(failure("write failed")));
    assert!(state.disabled());
    assert!(
        state.next().is_none(),
        "actions rejected during error must not queue"
    );

    state.retry();
    assert!(state.error.is_none());
    assert!(!state.disabled());
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(!state.disabled());
    assert!(!state.complete(Err(failure("retry read failed"))));
    assert_eq!(
        state.error,
        Some(failure("retry read failed")),
        "retry must release the write-error latch so new read errors are reported"
    );
    assert!(state.disabled());
    assert!(state.next().is_none());

    state.retry();
    assert!(state.error.is_none());
    assert!(matches!(state.next(), Some(Operation::Load)));
    assert!(!state.complete(Ok(Confirmed(settings(13, false, 3)))));
    assert!(state.error.is_none());
    assert!(!state.disabled());
    assert_eq!(state.value, Some(Confirmed(settings(13, false, 3))));
    assert!(state.next().is_none());
}

#[test]
fn confirmed_rejects_actions_while_commit_is_running() {
    let mut state = loaded(Confirmed(settings(10, false, 1)));
    state.change(Change::Level(20));
    let (base, change) = take_commit(&mut state);
    assert_eq!(base, Confirmed(settings(10, false, 1)));
    assert_eq!(change, Change::Level(20));
    assert!(state.disabled());

    let accepted_value = state.value.clone();
    state.change(Change::Level(30));
    state.change(Change::Enabled(true));
    assert_eq!(
        state.value, accepted_value,
        "disabled actions must not alter the view"
    );
    assert!(state.next().is_none());
    assert!(state.complete(Ok(Confirmed(settings(19, false, 2)))));
    assert!(!state.disabled());
    assert_eq!(state.value, Some(Confirmed(settings(19, false, 2))));
    assert!(
        state.next().is_none(),
        "disabled actions must not become later commits"
    );
}

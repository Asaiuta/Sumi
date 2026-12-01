//! Account-scoped, bounded queue for explicitly selected local audio files.
mod progress;
mod protocol;
use progress::Progress;
pub use protocol::SUPPORTED_EXTENSIONS;

use super::{
    changes::Domain, jobs::Cancellation, jobs::Ticket, state::AppState, AppError, AppServices,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
};
use tokio::sync::watch;

const LIMIT: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Account {
    pub user: u64,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadState {
    Queued,
    Checking,
    Uploading,
    Finishing,
    Done,
    Instant,
    Failed { message: Arc<str>, retryable: bool },
    Cancelled,
}

impl UploadState {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Done | Self::Instant | Self::Failed { .. } | Self::Cancelled
        )
    }

    pub fn can_cancel(&self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Checking | Self::Uploading | Self::Finishing
        )
    }

    pub fn can_retry(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                retryable: true,
                ..
            } | Self::Cancelled
        )
    }

    fn account_changed(&mut self) {
        if matches!(self, Self::Queued) {
            *self = Self::Failed {
                message: "NetEase account changed before upload started".into(),
                retryable: false,
            };
        }
    }

    fn start_checking(&mut self) {
        *self = Self::Checking;
    }

    fn cancel_queued(&mut self) -> bool {
        if !matches!(self, Self::Queued) {
            return false;
        }
        *self = Self::Cancelled;
        true
    }

    fn retry(&mut self) {
        *self = Self::Queued;
    }

    fn advance(&mut self, step: protocol::Step) -> Result<(), AppError> {
        *self = match (&*self, step) {
            (Self::Checking, protocol::Step::Uploading) => Self::Uploading,
            (Self::Checking | Self::Uploading, protocol::Step::Finishing) => Self::Finishing,
            _ => return Err(AppError::Conflict("Cloud upload phase changed".into())),
        };
        Ok(())
    }

    fn finish(&mut self, result: Result<bool, AppError>) {
        *self = match result {
            Ok(true) => Self::Instant,
            Ok(false) => Self::Done,
            Err(AppError::Cancelled) => Self::Cancelled,
            Err(error) => Self::Failed {
                retryable: !matches!(error, AppError::Conflict(_)),
                message: error.to_string().into(),
            },
        };
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: u64,
    pub name: Arc<str>,
    pub state: UploadState,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowProgress {
    pub row: Row,
    pub sent: u64,
}

#[derive(Clone, Copy)]
pub enum Action {
    Cancel(u64),
    Retry(u64),
    Remove(u64),
    ClearFinished,
}

#[derive(Clone)]
pub struct CloudUpload(pub(super) AppServices);

#[derive(Default)]
pub(super) struct Queue {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    rows: Vec<Entry>,
    next_id: u64,
    running: bool,
    active: Option<Active>,
    /// Known free cloud bytes per account.
    capacities: HashMap<Account, u64>,
    /// Finished uploads; an observation taken before the latest one is stale.
    completed: u64,
}

struct Entry {
    row: Row,
    account: Account,
    path: PathBuf,
}

#[derive(Clone)]
struct Active {
    id: u64,
    cancel: Cancellation,
    progress: Progress,
}

impl Queue {
    fn snapshot(&self, account: Account) -> Vec<RowProgress> {
        let queue = self.state.lock();
        let active = queue.active.as_ref();
        queue
            .rows
            .iter()
            .filter(|entry| entry.account == account)
            .map(|entry| RowProgress {
                row: entry.row.clone(),
                sent: active
                    .filter(|active| active.id == entry.row.id)
                    .map_or(0, |active| active.progress.sent()),
            })
            .collect()
    }

    fn publish(&self) {
        self.changed
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    pub(super) fn account_changed(&self) {
        let mut state = self.state.lock();
        for entry in &mut state.rows {
            entry.row.state.account_changed();
        }
        self.publish();
    }

    fn update(&self, id: u64, update: impl FnOnce(&mut Row)) {
        if let Some(entry) = self
            .state
            .lock()
            .rows
            .iter_mut()
            .find(|entry| entry.row.id == id)
        {
            update(&mut entry.row);
            self.publish();
        }
    }
}

impl State {
    /// Applies an authoritative reading unless an upload finished after it was taken.
    fn observe(&mut self, account: Account, seen: u64, available: Option<u64>) {
        if seen != self.completed {
            return;
        }
        match available {
            Some(bytes) => self.capacities.insert(account, bytes),
            None => self.capacities.remove(&account),
        };
    }

    fn complete(&mut self, account: Account, uploaded: u64) {
        self.completed += 1;
        if let Some(bytes) = self.capacities.get_mut(&account) {
            *bytes = bytes.saturating_sub(uploaded);
        }
    }

    /// Drops capacities whose account has no rows left.
    fn prune(&mut self) {
        let Self {
            rows, capacities, ..
        } = self;
        capacities.retain(|account, _| rows.iter().any(|entry| entry.account == *account));
    }
}

impl CloudUpload {
    pub fn subscribe(&self) -> Result<watch::Receiver<u64>, AppError> {
        Ok(self.0.state()?.online.uploads.changed.subscribe())
    }

    /// Token for [`Self::observe_capacity`], taken before the capacity read starts.
    pub fn observation(&self) -> Result<u64, AppError> {
        Ok(self.0.state()?.online.uploads.state.lock().completed)
    }

    pub fn observe_capacity(
        &self,
        account: Account,
        seen: u64,
        available: Option<u64>,
    ) -> Result<(), AppError> {
        let state = self.0.state()?;
        state
            .online
            .uploads
            .state
            .lock()
            .observe(account, seen, available);
        Ok(())
    }

    pub fn snapshot(&self, account: Account) -> Result<Vec<RowProgress>, AppError> {
        let state = self.0.state()?;
        Ok(state.online.uploads.snapshot(account))
    }

    /// Calling this method is the file selection confirmation. Paths can only
    /// be supplied by the desktop picker and are retained in memory.
    pub fn enqueue(&self, account: Account, paths: Vec<PathBuf>) -> Result<Ticket<()>, AppError> {
        if paths.is_empty() || paths.len() > LIMIT {
            return Err(AppError::InvalidInput(
                "Select between 1 and 200 audio files".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            cookie(&owned, account)?;
            let queue = &owned.online.uploads;
            let mut data = queue.state.lock();
            if paths.len() > LIMIT - data.rows.len() {
                return Err(AppError::InvalidInput(
                    "The cloud upload queue holds up to 200 files".into(),
                ));
            }
            start_worker(&owned, &mut data)?;
            for path in paths {
                if data.rows.iter().any(|entry| {
                    entry.account == account && !entry.row.state.is_terminal() && entry.path == path
                }) {
                    continue;
                }
                data.next_id += 1;
                let id = data.next_id;
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into();
                data.rows.push(Entry {
                    row: Row {
                        id,
                        name,
                        state: UploadState::Queued,
                        size: 0,
                    },
                    account,
                    path,
                });
            }
            queue.publish();
            Ok(())
        })
    }

    pub fn action(&self, account: Account, action: Action) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            owned.closing.check()?;
            let queue = &owned.online.uploads;
            let mut data = queue.state.lock();
            if matches!(action, Action::ClearFinished) {
                data.rows
                    .retain(|entry| entry.account != account || !entry.row.state.is_terminal());
                data.prune();
            } else {
                let id = match action {
                    Action::Cancel(id) | Action::Retry(id) | Action::Remove(id) => id,
                    Action::ClearFinished => unreachable!(),
                };
                let index = data
                    .rows
                    .iter()
                    .position(|entry| entry.row.id == id)
                    .ok_or_else(|| {
                        AppError::Conflict("Cloud upload row no longer exists".into())
                    })?;
                if data.rows[index].account != account {
                    return Err(account_changed());
                }
                let row = &data.rows[index].row;
                match action {
                    Action::Cancel(_) if row.state.can_cancel() => {
                        if !data.rows[index].row.state.cancel_queued() {
                            if let Some(active) = &data.active {
                                active.cancel.cancel();
                            }
                        }
                    }
                    Action::Retry(_) if row.state.can_retry() => {
                        cookie(&owned, account)?;
                        start_worker(&owned, &mut data)?;
                        let mut entry = data.rows.remove(index);
                        entry.row.state.retry();
                        data.rows.push(entry);
                    }
                    Action::Remove(_) if row.state.is_terminal() => {
                        data.rows.remove(index);
                        data.prune();
                    }
                    _ => {
                        return Err(AppError::Conflict(
                            "Cloud upload action is unavailable".into(),
                        ));
                    }
                }
            }
            queue.publish();
            Ok(())
        })
    }
}

fn account_changed() -> AppError {
    AppError::Conflict("NetEase account changed during cloud upload".into())
}

fn cookie(state: &AppState, account: Account) -> Result<String, AppError> {
    state.closing.check()?;
    if state.online.account_revision.load(Ordering::Acquire) != account.revision {
        return Err(account_changed());
    }
    state
        .app_db
        .active_ncm_account()
        .map_err(AppError::Failed)?
        .filter(|current| {
            u64::try_from(current.user_id) == Ok(account.user) && !current.cookie.trim().is_empty()
        })
        .map(|current| current.cookie)
        .ok_or_else(account_changed)
}

fn start_worker(state: &Arc<AppState>, queue: &mut State) -> Result<(), AppError> {
    if !queue.running {
        let owned = state.clone();
        state.online.jobs.spawn_drain(async move {
            run(owned).await;
            Ok(())
        })?;
        queue.running = true;
    }
    Ok(())
}

fn claim(queue: &Queue) -> Option<(Account, Active, PathBuf)> {
    let mut data = queue.state.lock();
    let Some(index) = data
        .rows
        .iter()
        .position(|entry| entry.row.state == UploadState::Queued)
    else {
        data.running = false;
        return None;
    };
    let entry = &mut data.rows[index];
    entry.row.state.start_checking();
    let account = entry.account;
    let active = Active {
        id: entry.row.id,
        cancel: Cancellation::default(),
        progress: Progress::new(queue.changed.clone()),
    };
    let path = entry.path.clone();
    data.active = Some(active.clone());
    queue.publish();
    Some((account, active, path))
}

async fn run(state: Arc<AppState>) {
    let queue = &state.online.uploads;
    let client = super::transfer_client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build();
    let mut refresh = None;
    while let Some((account, active, path)) = claim(queue) {
        let result = run_file(&state, account, &active, path, client.as_ref()).await;
        let mut data = queue.state.lock();
        data.active = None;
        if let Some(entry) = data.rows.iter_mut().find(|entry| entry.row.id == active.id) {
            if result.is_ok() {
                refresh = Some(account);
            }
            entry.row.state.finish(result);
            queue.publish();
        }
    }
    if refresh.is_some_and(|account| {
        state.online.account_revision.load(Ordering::Acquire) == account.revision
    }) {
        state.changes.publish(&[Domain::Providers]);
    }
}

async fn run_file(
    state: &AppState,
    account: Account,
    active: &Active,
    path: PathBuf,
    client: Result<&reqwest::Client, &reqwest::Error>,
) -> Result<bool, AppError> {
    let client = client.map_err(|error| AppError::Failed(error.to_string()))?;
    active.cancel.check()?;
    let secret = cookie(state, account)?;
    let space = state
        .online
        .uploads
        .state
        .lock()
        .capacities
        .get(&account)
        .copied();
    let local_cancel = active.cancel.clone();
    let shutdown = state.closing.clone();
    let mut prepare = tokio::task::spawn_blocking(move || {
        protocol::prepare(&path, space, &local_cancel, &shutdown)
    });
    let prepared = tokio::select! {
        result = &mut prepare => result,
        _ = state.closing.cancelled() => {
            active.cancel.cancel();
            prepare.await
        }
    }
    .map_err(|error| AppError::Failed(error.to_string()))??;
    active.cancel.check()?;
    state
        .online
        .uploads
        .update(active.id, |row| row.size = prepared.size);
    let api = protocol::Ncm {
        client: &state.online.ncm_client,
        cookie: secret,
    };
    let result = tokio::select! {
        result = protocol::upload(&api, client, prepared, &active.cancel, &active.progress, |step| {
            let mut queue = state.online.uploads.state.lock();
            active.cancel.check()?;
            state.closing.check()?;
            let entry = queue.rows.iter_mut().find(|entry| entry.row.id == active.id)
                .ok_or(AppError::Cancelled)?;
            entry.row.state.advance(step)?;
            state.online.uploads.publish();
            Ok(())
        }) => result,
        _ = state.closing.cancelled() => Err(AppError::Cancelled),
    }?;
    let uploaded = if result.instant { 0 } else { result.size };
    state
        .online
        .uploads
        .state
        .lock()
        .complete(account, uploaded);
    Ok(result.instant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_change_fails_waiting_rows_without_cancelling_the_active_transfer() {
        let queue = Queue::default();
        let account = Account {
            user: 17,
            revision: 4,
        };
        let active_cancel = Cancellation::default();
        let active = Active {
            id: 2,
            cancel: active_cancel.clone(),
            progress: Progress::new(queue.changed.clone()),
        };
        {
            let mut state = queue.state.lock();
            state.rows = [
                Entry {
                    row: Row {
                        id: 1,
                        name: "queued.mp3".into(),
                        state: UploadState::Queued,
                        size: 0,
                    },
                    account,
                    path: PathBuf::new(),
                },
                Entry {
                    row: Row {
                        id: 2,
                        name: "active.mp3".into(),
                        state: UploadState::Uploading,
                        size: 100,
                    },
                    account,
                    path: PathBuf::new(),
                },
            ]
            .into();
            state.active = Some(active);
        }

        queue.account_changed();
        let state = queue.state.lock();
        assert!(matches!(
            &state.rows[0].row.state,
            UploadState::Failed {
                retryable: false,
                ..
            }
        ));
        assert_eq!(state.rows[1].row.state, UploadState::Uploading);
        assert!(!active_cancel.is_cancelled());
    }

    #[test]
    fn snapshot_reads_progress_with_account_scoped_rows() {
        let queue = Queue::default();
        let other = Account {
            user: 18,
            revision: 4,
        };
        let progress = Progress::new(queue.changed.clone());
        progress.record_bytes(64, 128);
        {
            let mut state = queue.state.lock();
            let mut active_row = queued(ACCOUNT);
            active_row.row.id = 2;
            active_row.row.state = UploadState::Uploading;
            active_row.row.size = 128;
            state.rows = vec![queued(ACCOUNT), active_row, queued(other)];
            state.active = Some(Active {
                id: 2,
                cancel: Cancellation::default(),
                progress,
            });
        }

        let snapshot = queue.snapshot(ACCOUNT);
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].row.id, 1);
        assert_eq!(snapshot[0].sent, 0);
        assert_eq!(snapshot[1].row.id, 2);
        assert_eq!(snapshot[1].sent, 64);
        assert!(queue.snapshot(other).iter().all(|row| row.row.id != 2));
    }

    const ACCOUNT: Account = Account {
        user: 17,
        revision: 4,
    };

    fn queued(account: Account) -> Entry {
        Entry {
            row: Row {
                id: 1,
                name: "queued.mp3".into(),
                state: UploadState::Queued,
                size: 0,
            },
            account,
            path: PathBuf::new(),
        }
    }

    #[test]
    fn capacity_ignores_observations_older_than_a_finished_upload() {
        let mut state = State::default();
        let before_upload = state.completed;
        state.observe(ACCOUNT, before_upload, Some(100));
        state.complete(ACCOUNT, 65);
        assert_eq!(state.capacities[&ACCOUNT], 35);

        state.observe(ACCOUNT, before_upload, Some(100));
        assert_eq!(state.capacities[&ACCOUNT], 35);
    }

    #[test]
    fn capacity_applies_fresh_observations_while_rows_are_queued() {
        let mut state = State::default();
        state.rows.push(queued(ACCOUNT));
        state.observe(ACCOUNT, state.completed, Some(100));
        state.complete(ACCOUNT, 65);

        state.observe(ACCOUNT, state.completed, Some(20));
        assert_eq!(state.capacities[&ACCOUNT], 20);
        state.observe(ACCOUNT, state.completed, None);
        assert!(!state.capacities.contains_key(&ACCOUNT));
    }

    #[test]
    fn capacity_is_dropped_when_the_account_rows_drain() {
        let other = Account {
            user: 17,
            revision: 5,
        };
        let mut state = State::default();
        state.rows.push(queued(ACCOUNT));
        state.observe(ACCOUNT, 0, Some(100));
        state.observe(other, 0, Some(100));
        state.prune();
        assert_eq!(state.capacities.keys().collect::<Vec<_>>(), [&ACCOUNT]);

        state.rows.clear();
        state.prune();
        assert!(state.capacities.is_empty());
    }
}

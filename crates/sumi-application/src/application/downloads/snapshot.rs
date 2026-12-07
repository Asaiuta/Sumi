//! One service-owned, verified file projection, independent of task revisions.
use super::super::{AppError, downloaded_files, jobs::Cancellation};
use crate::{TrackId, app_database::AppDatabase};
use parking_lot::Mutex;
use std::{collections::HashSet, sync::Arc, time::Duration};

#[derive(Clone, Debug, Default)]
pub struct DownloadedSnapshot {
    pub revision: u64,
    pub ids: Arc<HashSet<TrackId>>,
}

#[derive(Default)]
struct State {
    generation: u64,
    dirty: HashSet<TrackId>,
    verified: Option<DownloadedSnapshot>,
}

#[derive(Default)]
pub(super) struct FileSnapshot {
    state: Mutex<State>,
    // Serialize verification without holding the small publication mutex on I/O.
    verification: Mutex<()>,
    #[cfg(test)]
    before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl FileSnapshot {
    pub fn invalidate(&self, tracks: impl IntoIterator<Item = TrackId>) {
        let mut state = self.state.lock();
        state.generation = state.generation.wrapping_add(1);
        state.dirty.extend(tracks);
    }

    pub fn generation(&self) -> u64 {
        self.state.lock().generation
    }

    pub fn read(
        &self,
        database: &AppDatabase,
        refresh: bool,
        cancel: &Cancellation,
        closing: &Cancellation,
    ) -> Result<DownloadedSnapshot, AppError> {
        let check = || {
            cancel.check()?;
            closing.check()
        };
        let _verification = loop {
            check()?;
            if let Some(guard) = self.verification.try_lock_for(Duration::from_millis(10)) {
                break guard;
            }
        };
        loop {
            check()?;
            let (generation, dirty, previous) = {
                let state = self.state.lock();
                if !refresh
                    && state.dirty.is_empty()
                    && let Some(snapshot) = &state.verified
                {
                    return Ok(snapshot.clone());
                }
                (
                    state.generation,
                    state.dirty.clone(),
                    state.verified.clone(),
                )
            };
            let ids = if let Some(snapshot) = &previous
                && !refresh
            {
                let mut ids = snapshot.ids.as_ref().clone();
                for track in dirty {
                    check()?;
                    if downloaded_files::find_available_file_checked(database, track, &check)?
                        .is_some()
                    {
                        ids.insert(track);
                    } else {
                        ids.remove(&track);
                    }
                }
                ids
            } else {
                downloaded_files::available_files_checked(database, &check)?
                    .into_iter()
                    .map(|file| file.track_id)
                    .collect()
            };
            #[cfg(test)]
            {
                let before_publish = self.before_publish.lock().take();
                if let Some(before_publish) = before_publish {
                    before_publish();
                }
            }
            check()?;
            let mut state = self.state.lock();
            if state.generation != generation {
                continue;
            }
            let revision = previous
                .as_ref()
                .map_or(1, |snapshot| snapshot.revision.wrapping_add(1));
            let snapshot = DownloadedSnapshot {
                revision,
                ids: Arc::new(ids),
            };
            state.dirty.clear();
            state.verified = Some(snapshot.clone());
            return Ok(snapshot);
        }
    }
}

#[cfg(test)]
mod tests;

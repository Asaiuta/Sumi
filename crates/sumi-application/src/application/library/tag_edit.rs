//! One bounded editor lane, with explicit per-file outcomes and repair semantics.
use super::LibraryService;
use crate::{
    application::{
        AppError,
        changes::{Changes, Domain},
        jobs::{Cancellation, Ticket},
        playback::tag_edit,
    },
    metadata::editor::{self, Patch, Snapshot, Version},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
pub struct Edit {
    pub media_id: String,
    pub version: Version,
    pub patch: Patch,
}
#[derive(Clone, Debug)]
pub enum SaveState {
    Saved,
    FileSavedIndexPending(String),
    Failed(String),
}
#[derive(Clone, Debug)]
pub struct SaveResult {
    pub media_id: String,
    pub state: SaveState,
    pub playback_error: Option<String>,
}

fn publish_indexed_tags(changes: &Changes, transport_changed: bool) {
    // History and listening rankings join the updated media metadata.
    let mut domains = vec![
        Domain::Catalog,
        Domain::Queue,
        Domain::Playlists,
        Domain::Metadata,
        Domain::History,
        Domain::Listening,
    ];
    if transport_changed {
        domains.push(Domain::Transport);
    }
    changes.publish(&domains);
}

impl LibraryService {
    /// Repair catalog data from the current file without writing the file again.
    pub fn refresh_tag_index(&self, id: String) -> Result<Ticket<()>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.tag_jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            let target = owned.app_db.tag_target(&id).map_err(AppError::from)?;
            let path = target.regular_path().map_err(AppError::from)?;
            let snapshot = editor::read(id, path).map_err(AppError::Failed)?;
            owned
                .app_db
                .repair_tag_edit(&snapshot, &snapshot.version, &index_metadata(&snapshot))
                .map_err(AppError::from)?;
            publish_indexed_tags(&owned.changes, false);
            Ok(())
        })
    }

    pub fn read_tags(&self, id: String) -> Result<Ticket<Snapshot>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.tag_jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            let target = owned.app_db.tag_target(&id).map_err(AppError::from)?;
            let path = target.regular_path().map_err(AppError::from)?;
            editor::read(id, path).map_err(AppError::Failed)
        })
    }

    pub fn save_tags(
        &self,
        edits: Vec<Edit>,
        cancel: Cancellation,
    ) -> Result<Ticket<Vec<SaveResult>>, AppError> {
        if edits.is_empty() || edits.len() > editor::MAX_BATCH {
            return Err(AppError::InvalidInput(
                "Select between 1 and 200 files".into(),
            ));
        }
        // Cap retained input independently of the number of concurrent workers.
        let mut covers = std::collections::HashSet::new();
        let bytes: usize = edits
            .iter()
            .map(|edit| {
                edit.patch
                    .fields
                    .iter()
                    .flatten()
                    .map(String::len)
                    .sum::<usize>()
                    + match &edit.patch.cover {
                        editor::CoverChange::Replace(b) if covers.insert(b.as_ptr()) => b.len(),
                        _ => 0,
                    }
            })
            .sum();
        if bytes > 32 * 1024 * 1024 {
            return Err(AppError::InvalidInput("Batch edits exceed 32 MiB".into()));
        }
        for edit in &edits {
            edit.patch.validate().map_err(AppError::InvalidInput)?;
        }
        let mut ids = std::collections::HashSet::with_capacity(edits.len());
        if edits.iter().any(|edit| !ids.insert(&edit.media_id)) {
            return Err(AppError::InvalidInput(
                "Batch contains duplicate files".into(),
            ));
        }
        let state = self.0.state()?;
        let owned = state.clone();
        state.tag_jobs.spawn_drain(async move {
            let mut results = Vec::with_capacity(edits.len());
            for edit in edits {
                let id = edit.media_id.clone();
                if edit.patch.is_empty() {
                    results.push(SaveResult {
                        media_id: id,
                        state: SaveState::Saved,
                        playback_error: None,
                    });
                    continue;
                }
                if cancel.is_cancelled() || owned.closing.is_cancelled() {
                    results.push(SaveResult {
                        media_id: id,
                        state: SaveState::Failed("Cancelled before writing".into()),
                        playback_error: None,
                    });
                    continue;
                }
                let worker = owned.clone();
                let cancellation = cancel.clone();
                let prepared = owned.db_jobs.spawn_blocking(move |closing| {
                    let target = worker
                        .app_db
                        .tag_target(&edit.media_id)
                        .map_err(AppError::from)?;
                    let path = target.regular_path().map_err(AppError::from)?;
                    edit.version.verify(&path).map_err(AppError::Conflict)?;
                    let snapshot = editor::read(edit.media_id, path).map_err(AppError::Failed)?;
                    if snapshot.version != edit.version {
                        return Err(AppError::Conflict("Library file changed".into()));
                    }
                    editor::prepare(snapshot, &edit.patch, || {
                        closing
                            .check()
                            .and_then(|_| cancellation.check())
                            .map_err(|e| e.to_string())
                    })
                    .map_err(AppError::Failed)
                });
                let prepared = match prepared {
                    Ok(ticket) => ticket.result().await,
                    Err(error) => Err(error),
                };
                let prepared = match prepared {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        results.push(SaveResult {
                            media_id: id,
                            state: SaveState::Failed(error.to_string()),
                            playback_error: None,
                        });
                        continue;
                    }
                };
                let resume = match tag_edit::suspend(&owned, id.clone()).await {
                    Ok(resume) => resume,
                    Err(error) => {
                        results.push(SaveResult {
                            media_id: id,
                            state: SaveState::Failed(error.to_string()),
                            playback_error: None,
                        });
                        continue;
                    }
                };
                let worker = owned.clone();
                let cancellation = cancel.clone();
                let saved = owned.db_jobs.spawn_blocking(move |closing| {
                    closing.check()?;
                    cancellation.check()?;
                    prepared
                        .wait_replaceable(|| {
                            closing
                                .check()
                                .and_then(|_| cancellation.check())
                                .map_err(|e| e.to_string())
                        })
                        .map_err(AppError::Failed)?;
                    let metadata = index_metadata(&prepared.updated);
                    let mut indexed = worker
                        .app_db
                        .commit_tag_edit(&prepared.original, &metadata, |target| {
                            if target.regular_path()? != prepared.original.path {
                                return Err(
                                    crate::app_database::TagEditError::AuthorizationChanged,
                                );
                            }
                            prepared
                                .replace()
                                .map_err(crate::app_database::TagEditError::FileOperation)
                        })
                        .map_err(AppError::from)?;
                    // Retry only the index, never the file replacement. A persistent
                    // failure stays explicit so a successful file is not resaved.
                    for delay in [100, 300] {
                        if indexed.is_ok() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(delay));
                        indexed = worker.app_db.repair_tag_edit(
                            &prepared.original,
                            &prepared.updated.version,
                            &metadata,
                        );
                    }
                    Ok(indexed)
                });
                let saved = match saved {
                    Ok(ticket) => ticket.result().await,
                    Err(error) => Err(error),
                };
                let result = match saved {
                    Ok(Ok(())) => SaveState::Saved,
                    Ok(Err(error)) => SaveState::FileSavedIndexPending(error.to_string()),
                    Err(error) => SaveState::Failed(error.to_string()),
                };
                let playback_error = match resume {
                    Some(resume) => tag_edit::restore(&owned, resume)
                        .await
                        .err()
                        .map(|e| e.to_string()),
                    None => None,
                };
                match &result {
                    SaveState::Saved => publish_indexed_tags(&owned.changes, true),
                    SaveState::FileSavedIndexPending(_) => owned
                        .changes
                        .publish(&[Domain::Transport, Domain::Metadata]),
                    SaveState::Failed(_) => {}
                }
                results.push(SaveResult {
                    media_id: id,
                    state: result,
                    playback_error,
                });
            }
            Ok(results)
        })
    }
}

fn nonempty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

fn index_metadata(snapshot: &Snapshot) -> crate::decoder::TrackMetadata {
    let fields = &snapshot.fields;
    crate::decoder::TrackMetadata {
        title: nonempty(&fields.title),
        artist: nonempty(&fields.artist),
        album: nonempty(&fields.album),
        genre: nonempty(&fields.genre),
        year: fields.year.parse().ok(),
        track_number: fields.track.parse().ok(),
        disc_number: fields.disc.parse().ok(),
        lyrics: nonempty(&fields.lyrics),
        cover_art: snapshot.cover.as_deref().map(<[u8]>::to_vec),
        cover_art_mime: snapshot
            .cover
            .as_deref()
            .and_then(|bytes| image::guess_format(bytes).ok())
            .map(|format| format.to_mime_type().into()),
        ..Default::default()
    }
}

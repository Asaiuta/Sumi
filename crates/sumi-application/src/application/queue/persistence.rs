//! Persistent queue reads and edits.
use super::{AdjacentEntries, AppError, QueueService, QueueSource};
use crate::app_database::{
    QueueEntryRecord, QueueMovePlacement, QueuePlacement, QueueSnapshotRecord,
};
use crate::application::{
    jobs::Ticket,
    playback::{load, queue_order},
};
use std::sync::Arc;
impl QueueService {
    pub fn control_page(
        &self,
        offset: Option<u64>,
        limit: u32,
    ) -> Result<Ticket<crate::app_database::ControlQueuePage>, AppError> {
        if !(1..=50).contains(&limit) {
            return Err(AppError::InvalidInput(
                "Queue page limit must be 1–50".into(),
            ));
        }
        let state = self.0.state()?;
        let app_db = Arc::clone(&state.app_db);
        state.db_jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            app_db
                .control_queue_page(offset, limit)
                .map_err(AppError::Database)
        })
    }

    pub fn entries(&self) -> Result<Ticket<Vec<QueueEntryRecord>>, AppError> {
        let state = self.0.state()?;
        let app_db = Arc::clone(&state.app_db);
        state.db_jobs.spawn_blocking(move |cancel| {
            cancel.check()?;
            app_db
                .list_queue_entries("active")
                .map_err(AppError::Database)
        })
    }

    pub fn revision(&self) -> Result<u64, AppError> {
        Ok(self.0.state()?.changes.snapshot().queue)
    }

    pub fn projection_delta(
        &self,
        from_revision: u64,
        revision: u64,
    ) -> Result<Option<crate::application::changes::QueueProjectionDelta>, AppError> {
        Ok(self.0.state()?.changes.queue_delta(from_revision, revision))
    }

    pub fn snapshot(&self) -> Result<Ticket<Option<QueueSnapshotRecord>>, AppError> {
        self.submit(|state| {
            state
                .app_db
                .get_queue_snapshot()
                .map_err(AppError::Database)
        })
    }

    pub fn replace(&self, sources: Vec<QueueSource>) -> Result<Ticket<()>, AppError> {
        self.submit(move |state| {
            let entries = super::resolve_inputs(state, &sources)?;
            super::cancel_pending_entry_before_queue_mutation(state, None)?;
            state
                .app_db
                .replace_queue_entries_with_sources("active", &entries)
                .map_err(AppError::from)?;
            crate::application::playback::radio::exit(state);
            queue_order::queue_order_changed(state);
            Ok(())
        })
    }

    pub fn enqueue(&self, sources: Vec<QueueSource>) -> Result<Ticket<()>, AppError> {
        if sources.is_empty() {
            return Err(AppError::InvalidInput(
                "queue entries cannot be empty".into(),
            ));
        }
        self.submit(move |state| {
            let entries = super::resolve_inputs(state, &sources)?;
            queue_order::append_queue_entries_with_sources_to_persistent_queue(state, &entries)
                .map_err(AppError::from)
        })
    }

    pub fn insert(
        &self,
        sources: Vec<QueueSource>,
        placement: QueuePlacement,
    ) -> Result<Ticket<Vec<i64>>, AppError> {
        if sources.is_empty() {
            return Err(AppError::InvalidInput(
                "queue entries cannot be empty".into(),
            ));
        }
        self.submit(move |state| {
            let entries = super::resolve_inputs(state, &sources)?;
            let base_revision = state.changes.snapshot().queue;
            let result = if placement == QueuePlacement::Next {
                state.app_db.insert_or_move_queue_entries_next_with_sources(
                    "active",
                    &entries,
                    entries.len() == 1,
                )
            } else {
                state
                    .app_db
                    .insert_queue_entries_with_sources("active", &entries, placement)
            }
            .map_err(AppError::from)?;
            if !result.entry_ids.is_empty() {
                super::queue_order_changed_for_entries(
                    state,
                    base_revision,
                    &result.entry_ids,
                    result.projection_requires_reload,
                );
            }
            Ok(result.entry_ids)
        })
    }

    pub fn move_entry(
        &self,
        entry_id: i64,
        placement: QueueMovePlacement,
    ) -> Result<Ticket<()>, AppError> {
        self.submit(move |state| {
            let base_revision = state.changes.snapshot().queue;
            let projection_requires_reload = state
                .app_db
                .move_queue_entry("active", entry_id, placement)
                .map_err(AppError::from)?;
            super::queue_order_changed_for_entries(
                state,
                base_revision,
                &[entry_id],
                projection_requires_reload,
            );
            Ok(())
        })
    }

    pub fn remove(&self, entry_id: i64) -> Result<Ticket<()>, AppError> {
        self.submit(move |state| {
            let (cursor, playback_state) = {
                let player = state.player.lock();
                let shared = player.shared_state();
                (shared.current_queue_entry_id(), shared.state.load())
            };
            let successor = if cursor == Some(entry_id) {
                state
                    .app_db
                    .peek_next_queue_entry("active", cursor)
                    .map_err(AppError::Database)?
            } else {
                None
            };
            super::cancel_pending_entry_before_queue_mutation(
                state,
                if cursor == Some(entry_id) {
                    None
                } else {
                    Some(entry_id)
                },
            )?;
            state
                .app_db
                .remove_queue_entry("active", entry_id)
                .map_err(AppError::from)?;
            queue_order::queue_order_changed(state);
            if cursor == Some(entry_id) {
                if let Some(successor) = successor {
                    load::load_queue_entry_for_playback_with_state(
                        state,
                        successor,
                        playback_state,
                    )?;
                } else {
                    crate::application::playback::stop_after_queue_removal(state)?;
                }
            }
            Ok(())
        })
    }

    pub fn clear(&self) -> Result<Ticket<()>, AppError> {
        self.submit(|state| {
            super::cancel_pending_entry_before_queue_mutation(state, None)?;
            state.app_db.clear_queue("active").map_err(AppError::from)?;
            queue_order::queue_order_changed(state);
            Ok(())
        })
    }

    pub fn adjacent(&self) -> Result<Ticket<AdjacentEntries>, AppError> {
        self.submit(|state| {
            let mut result = AdjacentEntries {
                previous_entry_id: None,
                next_entry_id: None,
            };
            if let Some(cursor) = queue_order::current_queue_cursor_entry_id(state) {
                result.previous_entry_id = state
                    .app_db
                    .peek_previous_queue_entry("active", Some(cursor))
                    .map_err(AppError::Database)?
                    .map(|entry| entry.entry_id);
                result.next_entry_id = state
                    .app_db
                    .peek_next_queue_entry("active", Some(cursor))
                    .map_err(AppError::Database)?
                    .map(|entry| entry.entry_id);
            }
            Ok(result)
        })
    }
}

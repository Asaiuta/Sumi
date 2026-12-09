use super::*;

impl LibraryService {
    pub fn control_track_details(
        &self,
        id: String,
    ) -> Result<Ticket<LibraryTrackDetailRecord>, AppError> {
        self.read(move |state| {
            state
                .app_db
                .control_track_details(&id)?
                .ok_or_else(|| AppError::NotFound("Local catalog track not found".into()))
        })
    }

    pub fn control_library_summary(
        &self,
    ) -> Result<Ticket<crate::library_catalog::LibrarySummaryStatsRecord>, AppError> {
        self.read(|state| {
            state
                .app_db
                .library_summary_stats()
                .map_err(AppError::Database)
        })
    }

    pub fn control_playlist_preview(&self) -> Result<Ticket<Vec<LocalPlaylistRecord>>, AppError> {
        self.read(|state| {
            state
                .app_db
                .list_local_playlist_preview()
                .map_err(AppError::Database)
        })
    }

    pub fn search_control_tracks(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Ticket<Vec<crate::app_database::ControlTrack>>, AppError> {
        if query.trim().is_empty() || query.chars().count() > 200 || !(1..=100).contains(&limit) {
            return Err(AppError::InvalidInput(
                "Search requires 1–200 characters and a limit of 1–100".into(),
            ));
        }
        self.read(move |state| {
            state
                .app_db
                .search_control_tracks(&query, limit)
                .map_err(AppError::from)
        })
    }

    pub fn resolve_control_track(&self, id: String) -> Result<Ticket<String>, AppError> {
        if id.is_empty() || id.len() > 128 {
            return Err(AppError::InvalidInput("Invalid catalog identity".into()));
        }
        self.read(move |state| {
            state
                .app_db
                .resolve_control_track(&id)
                .map_err(AppError::Database)?
                .ok_or_else(|| AppError::NotFound("Local catalog track not found".into()))
        })
    }
}

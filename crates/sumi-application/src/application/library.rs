//! Local catalog, playlists, likes and listening data, independent of transport.
pub(crate) mod catalog;
mod control;
pub mod tag_edit;
use super::{AppError, AppServices, changes::Domain, jobs::Ticket, state::AppState};
use std::sync::{Arc, atomic::Ordering};

pub use crate::app_database::{
    LibraryRootDeleteError, LibraryRootRecord, LibraryTrackDetailRecord, ListeningActivity,
    ListeningError, ListeningSummary, ListeningTopTrack, LocalPlaylistDetailRecord,
    LocalPlaylistMutationError, LocalPlaylistRecord, MediaItemRecord, OnlineTrackSourceError,
    PlaybackHistoryEntry, PlaybackSessionRecord,
};

use crate::library_catalog::{
    LibraryFolderSummaryRecord, LibrarySummaryStatsRecord, LibraryTrackGroupsQuery,
    LibraryTrackGroupsRecord, LibraryTrackSummaryRecord, LibraryTrackViewQuery,
    LibraryTrackViewRecord,
};

/// Catalog view and roots derived from one committed storage snapshot.
#[derive(Clone)]
pub struct LibraryCatalogRecord {
    pub stats: LibrarySummaryStatsRecord,
    pub tracks: Arc<[LibraryTrackSummaryRecord]>,
    pub folders: Arc<[LibraryFolderSummaryRecord]>,
    pub roots: Arc<[LibraryRootRecord]>,
}

pub use super::library_watch::LibraryScanSettings;

impl From<LocalPlaylistMutationError> for AppError {
    fn from(error: LocalPlaylistMutationError) -> Self {
        let message = error.to_string();
        match error {
            LocalPlaylistMutationError::PlaylistNotFound { .. }
            | LocalPlaylistMutationError::ItemNotFound { .. }
            | LocalPlaylistMutationError::TargetNotFound { .. } => AppError::NotFound(message),
            LocalPlaylistMutationError::StalePlaylist => AppError::Conflict(message),
            LocalPlaylistMutationError::Database(error) => AppError::Database(error),
        }
    }
}

impl From<LibraryRootDeleteError> for AppError {
    fn from(error: LibraryRootDeleteError) -> Self {
        match error {
            LibraryRootDeleteError::ScanInProgress => AppError::Conflict(
                "Library root cannot be deleted while a scan is in progress".into(),
            ),
            LibraryRootDeleteError::Database(error) => AppError::Database(error),
        }
    }
}

impl From<crate::app_database::TagEditError> for AppError {
    fn from(error: crate::app_database::TagEditError) -> Self {
        let message = error.to_string();
        use crate::app_database::TagEditError;
        match error {
            TagEditError::Database(error) => Self::Database(error),
            TagEditError::NotEditable
            | TagEditError::CueVirtualTrack
            | TagEditError::InvalidPath
            | TagEditError::LinkedPath
            | TagEditError::OutsideRoot => Self::InvalidInput(message),
            TagEditError::AuthorizationChanged => Self::Conflict(message),
            TagEditError::FileIo(_)
            | TagEditError::FileVerification(_)
            | TagEditError::FileOperation(_) => Self::Failed(message),
        }
    }
}

impl From<ListeningError> for AppError {
    fn from(error: ListeningError) -> Self {
        match error {
            ListeningError::PlaybackSessionNotFound {
                playback_session_id,
            } => Self::NotFound(format!(
                "Playback session {playback_session_id} disappeared before listening began"
            )),
            ListeningError::DurationOutOfRange => {
                Self::InvalidInput("Listening duration exceeds the database storage range".into())
            }
            ListeningError::Database(error) => Self::Database(error),
        }
    }
}

impl From<OnlineTrackSourceError> for AppError {
    fn from(error: OnlineTrackSourceError) -> Self {
        match error {
            OnlineTrackSourceError::ScrobbleDurationOutOfRange => {
                Self::InvalidInput("Scrobble duration exceeds the database storage range".into())
            }
            OnlineTrackSourceError::Database(error) => Self::Database(error),
        }
    }
}

pub struct ExternalMetadata {
    pub source_path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub artwork_url: Option<String>,
}

#[derive(Clone)]
pub struct LibraryService(AppServices);

impl LibraryService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub fn scan_settings(&self) -> Result<Ticket<LibraryScanSettings>, AppError> {
        self.read(|state| Ok(state.library_watch.settings()))
    }

    pub fn save_scan_settings(
        &self,
        settings: LibraryScanSettings,
    ) -> Result<Ticket<LibraryScanSettings>, AppError> {
        self.mutate(&[Domain::Catalog], move |state| {
            state.library_watch.save(settings)?;
            Ok(settings)
        })
    }

    pub fn catalog(&self) -> Result<Ticket<Arc<LibraryCatalogRecord>>, AppError> {
        self.read(|state| {
            catalog::catalog_if_changed(&state.app_db, None)?
                .map(Arc::new)
                .ok_or_else(|| AppError::Failed("Missing catalog snapshot".into()))
        })
    }

    pub fn catalog_if_changed(
        &self,
        known: String,
    ) -> Result<Ticket<Option<Arc<LibraryCatalogRecord>>>, AppError> {
        self.read(move |state| {
            catalog::catalog_if_changed(&state.app_db, Some(&known))
                .map(|snapshot| snapshot.map(Arc::new))
                .map_err(AppError::Database)
        })
    }

    pub fn view(
        &self,
        query: LibraryTrackViewQuery,
    ) -> Result<Ticket<LibraryTrackViewRecord>, AppError> {
        self.read(move |state| catalog::view(&state.app_db, query).map_err(AppError::Database))
    }

    pub fn groups(
        &self,
        query: LibraryTrackGroupsQuery,
    ) -> Result<Ticket<LibraryTrackGroupsRecord>, AppError> {
        self.read(move |state| catalog::groups(&state.app_db, query).map_err(AppError::Database))
    }

    pub fn track(&self, key: i64) -> Result<Ticket<LibraryTrackDetailRecord>, AppError> {
        self.read(move |state| {
            state
                .app_db
                .library_track_detail(key)?
                .ok_or_else(|| AppError::NotFound("Library track not found".into()))
        })
    }

    pub fn media(&self, limit: Option<usize>) -> Result<Ticket<Vec<MediaItemRecord>>, AppError> {
        self.read(move |state| {
            match limit {
                Some(limit) => state.app_db.recent_media_items(limit.clamp(1, 1000)),
                None => state.app_db.list_media_items(),
            }
            .map_err(AppError::Database)
        })
    }

    pub fn roots(&self) -> Result<Ticket<Vec<LibraryRootRecord>>, AppError> {
        self.read(|state| {
            state
                .app_db
                .list_library_roots()
                .map_err(AppError::Database)
        })
    }

    pub fn set_cue_encoding(
        &self,
        root_id: i64,
        encoding: crate::cue_sheet::CueTextEncoding,
    ) -> Result<Ticket<LibraryRootRecord>, AppError> {
        self.mutate(&[Domain::Catalog], move |state| {
            state
                .app_db
                .set_library_root_cue_encoding(root_id, encoding)
                .map_err(AppError::Database)?;
            state
                .app_db
                .library_root(root_id)
                .map_err(AppError::Database)?
                .ok_or_else(|| AppError::NotFound("Library root not found".into()))
        })
    }

    pub fn delete_root(
        &self,
        root_id: i64,
    ) -> Result<Ticket<crate::app_database::LibraryRootDeleteRecord>, AppError> {
        self.mutate(
            &[
                Domain::Catalog,
                Domain::Queue,
                Domain::Playlists,
                Domain::Likes,
                Domain::History,
                Domain::Listening,
                Domain::Analysis,
            ],
            move |state| {
                super::analysis::library_scheduler::prepare_root_removal(state, root_id)?;
                let deleted = state
                    .app_db
                    .delete_library_root(root_id)
                    .map_err(AppError::from)?
                    .ok_or_else(|| AppError::NotFound("Library root not found".into()))?;
                super::playback::queue_order::reconcile_runtime_after_library_cleanup(
                    state,
                    &deleted.cleanup,
                );
                state.library_watch.changed.notify_one();
                Ok(deleted)
            },
        )
    }

    pub fn history(&self, limit: usize) -> Result<Ticket<Vec<PlaybackHistoryEntry>>, AppError> {
        self.read(move |state| {
            state
                .app_db
                .recent_playback_history(limit.clamp(1, 500))
                .map_err(AppError::Database)
        })
    }

    pub fn recent_tracks(
        &self,
        limit: usize,
    ) -> Result<Ticket<Vec<PlaybackHistoryEntry>>, AppError> {
        self.read(move |state| {
            state
                .app_db
                .recent_playback_tracks(limit.clamp(1, 1000))
                .map_err(AppError::Database)
        })
    }

    pub fn sessions(&self, limit: usize) -> Result<Ticket<Vec<PlaybackSessionRecord>>, AppError> {
        self.read(move |state| {
            state
                .app_db
                .recent_playback_sessions(limit.clamp(1, 500))
                .map_err(AppError::Database)
        })
    }

    pub fn listening_summary(&self) -> Result<Ticket<ListeningSummary>, AppError> {
        self.read(|state| {
            state
                .app_db
                .listening_summary(super::playback::now_epoch_secs())
                .map_err(AppError::Database)
        })
    }

    pub fn listening_activity(&self) -> Result<Ticket<ListeningActivity>, AppError> {
        self.read(|state| {
            state
                .app_db
                .listening_activity(super::playback::now_epoch_secs())
                .map_err(AppError::Database)
        })
    }

    pub fn top_tracks(&self, limit: usize) -> Result<Ticket<Vec<ListeningTopTrack>>, AppError> {
        self.read(move |state| {
            state
                .app_db
                .top_listened_tracks(limit.clamp(1, 100))
                .map_err(AppError::Database)
        })
    }

    pub fn clear_history(&self) -> Result<Ticket<usize>, AppError> {
        self.mutate(&[Domain::History], |state| {
            let removed = state
                .app_db
                .clear_playback_history()
                .map_err(AppError::Database)?;
            state.player_shared.events.event_flags.fetch_or(
                crate::player::EVENT_PLAYBACK_HISTORY_UPDATED,
                Ordering::Release,
            );
            Ok(removed)
        })
    }

    pub fn likes(&self) -> Result<Ticket<Vec<String>>, AppError> {
        self.read(|state| {
            state
                .app_db
                .local_liked_media_ids()
                .map_err(AppError::Database)
        })
    }

    pub fn set_liked(
        &self,
        media_id: String,
        liked: bool,
    ) -> Result<Ticket<Vec<String>>, AppError> {
        if media_id.trim().is_empty() || media_id.len() > 4096 {
            return Err(AppError::InvalidInput("Invalid media_id".into()));
        }
        self.mutate(&[], move |state| {
            let love_sync = state.lastfm_settings.get();
            let love_track = love_sync
                .enabled
                .then_some(love_sync.love_sync_enabled)
                .filter(|enabled| *enabled)
                .and_then(|_| {
                    state
                        .app_db
                        .media_metadata_for_path(&media_id)
                        .ok()
                        .flatten()
                })
                .and_then(|metadata| {
                    Some(crate::application::lastfm_api::TrackMetadata {
                        artist: metadata.artist?.trim().to_owned(),
                        track: metadata.title?.trim().to_owned(),
                        album: metadata.album,
                        context: None,
                        track_auth: None,
                        track_number: metadata.track_number,
                        duration: metadata.duration_secs.and_then(|value| {
                            (value.is_finite() && value >= 0.0 && value <= (u32::MAX as f64))
                                .then_some(value.round() as u32)
                        }),
                        mbid: None,
                        album_artist: None,
                        chosen_by_user: None,
                    })
                })
                .filter(|track| !track.artist.is_empty() && !track.track.is_empty());
            let ids = state
                .app_db
                .set_local_track_liked(&media_id, liked)
                .map_err(AppError::Database)?
                .ok_or_else(|| AppError::NotFound("Local track not found".into()))?;
            state
                .changes
                .publish_event(crate::application::messages::Event::LikesUpdated);
            if let Some(track) = love_track {
                if let Some(operation) = state.lastfm.reserve_love_operation(&track) {
                    let integration = std::sync::Arc::clone(&state.lastfm);
                    if let Err(error) = state.lastfm_jobs.spawn(async move {
                        if let Err(error) = integration.set_loved(operation, &track, liked).await {
                            log::debug!("Last.fm Love Sync was not accepted: {error}");
                        }
                        Ok(())
                    }) {
                        log::debug!("Last.fm Love Sync was not admitted: {error}");
                    }
                } else {
                    log::debug!("Last.fm Love Sync was not admitted: disabled or saturated");
                }
            }
            Ok(ids)
        })
    }

    pub fn playlists(&self) -> Result<Ticket<Vec<LocalPlaylistRecord>>, AppError> {
        self.read(|state| {
            state
                .app_db
                .list_local_playlists()
                .map_err(AppError::Database)
        })
    }

    pub fn playlist(&self, id: String) -> Result<Ticket<LocalPlaylistDetailRecord>, AppError> {
        self.read(move |state| {
            state
                .app_db
                .get_local_playlist(&id)
                .map_err(AppError::Database)?
                .ok_or_else(|| AppError::NotFound("Local playlist not found".into()))
        })
    }

    pub fn create_playlist(
        &self,
        name: String,
        description: Option<String>,
    ) -> Result<Ticket<LocalPlaylistRecord>, AppError> {
        if name.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Playlist name cannot be empty".into(),
            ));
        }
        self.mutate(&[Domain::Playlists], move |state| {
            state
                .app_db
                .create_local_playlist(&name, description.as_deref())
                .map_err(AppError::Database)
        })
    }

    pub fn update_playlist(
        &self,
        id: String,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<Ticket<LocalPlaylistRecord>, AppError> {
        self.mutate(&[Domain::Playlists], move |state| {
            state
                .app_db
                .update_local_playlist(&id, name.as_deref(), description.as_deref())
                .map_err(AppError::Database)?
                .ok_or_else(|| AppError::NotFound("Local playlist not found".into()))
        })
    }

    pub fn delete_playlist(&self, id: String) -> Result<Ticket<()>, AppError> {
        self.mutate(&[Domain::Playlists], move |state| {
            if state
                .app_db
                .delete_local_playlist(&id)
                .map_err(AppError::Database)?
            {
                Ok(())
            } else {
                Err(AppError::NotFound("Local playlist not found".into()))
            }
        })
    }

    pub fn add_playlist_items(
        &self,
        id: String,
        media_ids: Vec<String>,
    ) -> Result<Ticket<u64>, AppError> {
        self.change_playlist_items(id, media_ids, true)
    }

    pub fn remove_playlist_items(
        &self,
        id: String,
        media_ids: Vec<String>,
    ) -> Result<Ticket<u64>, AppError> {
        self.change_playlist_items(id, media_ids, false)
    }

    fn change_playlist_items(
        &self,
        id: String,
        media_ids: Vec<String>,
        add: bool,
    ) -> Result<Ticket<u64>, AppError> {
        if media_ids.is_empty() {
            return Err(AppError::InvalidInput("media_ids cannot be empty".into()));
        }
        self.mutate(&[Domain::Playlists], move |state| {
            let result = if add {
                state.app_db.add_media_to_local_playlist(&id, &media_ids)
            } else {
                state
                    .app_db
                    .remove_media_from_local_playlist(&id, &media_ids)
            };
            result.map_err(AppError::from)
        })
    }

    pub fn move_playlist_item(
        &self,
        id: String,
        media_id: String,
        before: Option<String>,
        expected: Vec<String>,
    ) -> Result<Ticket<bool>, AppError> {
        self.mutate(&[Domain::Playlists], move |state| {
            state
                .app_db
                .move_local_playlist_item(&id, &media_id, before.as_deref(), &expected)
                .map_err(AppError::from)
        })
    }

    pub fn record_external_metadata(
        &self,
        input: ExternalMetadata,
    ) -> Result<Ticket<String>, AppError> {
        self.mutate(&[Domain::Catalog], move |state| {
            let path = crate::source_policy::validate_path(&input.source_path)
                .map_err(AppError::InvalidInput)?;
            state
                .app_db
                .record_external_media_metadata(
                    &path,
                    input.title.as_deref(),
                    input.artist.as_deref(),
                    input.album.as_deref(),
                    input.duration_secs,
                    input.artwork_url.as_deref(),
                )
                .map_err(AppError::Database)
        })
    }

    fn read<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let state = self.0.state()?;
        state.db_jobs.clone().spawn_blocking(move |cancel| {
            cancel.check()?;
            operation(&state)
        })
    }

    fn mutate<T: Send + 'static>(
        &self,
        domains: &'static [Domain],
        operation: impl FnOnce(&Arc<AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<Ticket<T>, AppError> {
        let state = self.0.state()?;
        let owned = state.clone();
        state.control.submit(move || {
            let result = operation(&owned)?;
            owned.changes.publish(domains);
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn typed_library_mutations_are_durable_and_publish_only_after_success() {
        let directory =
            std::env::temp_dir().join(format!("sumi-library-{}", rand::random::<u64>()));
        let options = AppOptions::in_directory(&directory);
        let (owner, services) = AppRuntime::start(options.clone()).unwrap();
        let library = services.library();
        let initial = services.subscribe().unwrap().initial;
        assert!(matches!(
            library.create_playlist("  ".into(), None),
            Err(AppError::InvalidInput(_))
        ));
        assert_eq!(
            services.subscribe().unwrap().initial.playlists,
            initial.playlists
        );

        let playlist = library
            .create_playlist("First".into(), None)
            .unwrap()
            .blocking_result()
            .unwrap();
        let revision = services.subscribe().unwrap().initial;
        assert!(revision.playlists > initial.playlists);
        assert_eq!(revision.catalog, initial.catalog);
        assert!(matches!(
            library
                .delete_playlist("missing".into())
                .unwrap()
                .blocking_result(),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(
            services.subscribe().unwrap().initial.playlists,
            revision.playlists
        );

        // An accepted write survives a dropped reply and owner close, and a
        // retained weak service cannot keep the database/lease alive afterward.
        drop(
            library
                .update_playlist(playlist.playlist_id.clone(), Some("Renamed".into()), None)
                .unwrap(),
        );
        owner.shutdown().unwrap();
        assert!(matches!(library.playlists(), Err(AppError::Closing)));
        let (owner, services) = AppRuntime::start(options).unwrap();
        let saved = services
            .library()
            .playlist(playlist.playlist_id)
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(saved.playlist.name, "Renamed");
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

pub mod files;

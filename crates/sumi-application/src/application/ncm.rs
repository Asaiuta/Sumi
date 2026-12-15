//! Account-bound typed provider operations. Upstream JSON stops at the parser.
use super::lyrics::OnlineLyricFormat;
use super::{AppError, AppServices, changes::Domain, jobs::Ticket, state::PlaybackIntentToken};
use std::{
    future::Future,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use sumi_ncm_api::{NcmApiClient, NcmApiError, NcmQuery};

pub mod browse;
mod cloud;
pub mod cloud_page;
pub mod collection;
pub(crate) mod comments;
pub mod daily;
mod discover;
pub mod favorites_page;
pub(crate) mod heartbeat;
mod home;
pub mod native_operations;
pub(crate) mod parsers;
mod playlists;
pub(crate) mod queue_resolver;
pub mod radio;
mod recognition_mapping;
mod resolution;
pub(crate) mod search;
mod song;
pub(crate) mod tracks;
pub mod types;

use parsers::*;
use types::*;

#[derive(Clone)]
pub struct NcmService(NcmRequestRunner);

#[derive(Clone)]
pub struct NcmCatalogService(NcmRequestRunner);

#[derive(Clone)]
pub struct NcmCloudService(NcmRequestRunner);

#[derive(Clone)]
pub struct NcmPlaylistService(NcmRequestRunner);

/// Shared owner for the account snapshot, request deadline, and provider worker.
#[derive(Clone)]
pub(in crate::application) struct NcmRequestRunner(AppServices);

impl NcmRequestRunner {
    pub(in crate::application) fn new(services: AppServices) -> Self {
        Self(services)
    }

    pub(in crate::application) fn perform<T, F, Fut>(
        &self,
        mutation: bool,
        request: F,
    ) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: FnOnce(RequestContext) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        perform_request(&self.0, mutation, request)
    }

    pub(in crate::application) fn perform_with_intent<T, F, Fut>(
        &self,
        mutation: bool,
        playback_intent: bool,
        request: F,
    ) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: FnOnce(RequestContext) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        perform_request_with_intent(&self.0, mutation, playback_intent, request)
    }

    fn perform_cancellable<T, F, Fut>(
        &self,
        cancel: super::jobs::Cancellation,
        request: F,
    ) -> Result<Ticket<T>, AppError>
    where
        T: Send + 'static,
        F: FnOnce(RequestContext) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        perform_cancellable_request(&self.0, cancel, request)
    }
}

impl NcmCatalogService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(NcmRequestRunner::new(services))
    }
}

impl NcmCloudService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(NcmRequestRunner::new(services))
    }
}

impl NcmPlaylistService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(NcmRequestRunner::new(services))
    }
}

#[derive(Clone)]
pub(in crate::application) struct RequestContext {
    pub(in crate::application) state: Arc<super::state::AppState>,
    client: Arc<NcmApiClient>,
    cookie: Option<String>,
    user_id: Option<i64>,
    pub(in crate::application) revision: u64,
    playback_intent: Option<PlaybackIntentToken>,
    deadline: std::time::Instant,
}

impl RequestContext {
    /// Capture the selected account and its revision while on the control lane.
    fn capture_account(
        state: Arc<super::state::AppState>,
        deadline: std::time::Instant,
        advance_playback_intent: bool,
    ) -> Result<Self, AppError> {
        // Read identity and credentials under one database lock.
        let account = state.app_db.active_ncm_account().map_err(AppError::from)?;
        let playback_intent = advance_playback_intent.then(|| state.playback.advance_intent());
        Ok(Self {
            client: state.online.ncm_client.clone(),
            user_id: account.as_ref().map(|account| account.user_id),
            cookie: account
                .map(|account| account.cookie)
                .filter(|cookie| !cookie.trim().is_empty()),
            revision: state.online.account_revision.load(Ordering::Acquire),
            state,
            playback_intent,
            deadline,
        })
    }

    pub(in crate::application) async fn commit<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Arc<super::state::AppState>) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let state = self.state.clone();
        let revision = self.revision;
        let intent = self.playback_intent;
        let deadline = self.deadline;
        self.state
            .control
            .submit_wait(move || {
                state.closing.check()?;
                if std::time::Instant::now() >= deadline {
                    return Err(AppError::Timeout("Operation timed out".into()));
                }
                if state.online.account_revision.load(Ordering::Acquire) != revision {
                    return Err(AppError::Conflict(
                        "NCM account changed while request was running".into(),
                    ));
                }
                if intent.is_some_and(|expected| !state.playback.is_intent_current(expected)) {
                    return Err(AppError::Conflict(
                        "Playback changed while resolving online track".into(),
                    ));
                }
                operation(&state)
            })
            .await?
            .result()
            .await
    }

    pub(in crate::application) fn clear_playback_intent(&mut self) {
        self.playback_intent = None;
    }
}

impl NcmService {
    pub(crate) fn new(services: AppServices) -> Self {
        Self(NcmRequestRunner::new(services))
    }
}

impl NcmCatalogService {
    pub fn search_tracks(
        &self,
        request: SearchTracksRequest,
    ) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            search::search_ncm_tracks(&context, request).await
        })
    }

    pub fn search_playlists(
        &self,
        request: SearchTracksRequest,
    ) -> Result<Ticket<Vec<NcmPlaylistSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            search::search_ncm_playlists(&context, request).await
        })
    }
}

impl NcmService {
    pub fn daily_tracks(&self, user: u64) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            tracks::list_ncm_daily_song_tracks(&context, user).await
        })
    }

    pub fn song_details(
        &self,
        request: SongDetailTracksRequest,
    ) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            tracks::list_ncm_song_detail_tracks(&context, request).await
        })
    }

    pub fn personal_fm(&self, user: u64) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            tracks::list_ncm_personal_fm_tracks(&context, user).await
        })
    }

    pub fn heartbeat(
        &self,
        request: HeartbeatTracksRequest,
    ) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            tracks::list_ncm_heartbeat_tracks(&context, request).await
        })
    }

    pub fn trash_personal_fm(
        &self,
        request: PersonalFmTrashRequest,
    ) -> Result<Ticket<()>, AppError> {
        self.0.perform(true, move |context| async move {
            tracks::trash_ncm_personal_fm_track(&context, request).await
        })
    }

    pub fn dislike_daily_song(
        &self,
        request: DailySongDislikeRequest,
    ) -> Result<Ticket<Option<NcmTrackSummary>>, AppError> {
        self.0.perform(true, move |context| async move {
            tracks::dislike_ncm_daily_song(&context, request).await
        })
    }
}

impl NcmCatalogService {
    pub fn album_tracks(
        &self,
        request: EntityTracksRequest,
    ) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            tracks::list_ncm_album_tracks(&context, request).await
        })
    }

    pub fn artist_tracks(
        &self,
        request: EntityTracksRequest,
    ) -> Result<Ticket<ArtistTracksPage>, AppError> {
        self.0.perform(false, move |context| async move {
            tracks::list_ncm_artist_tracks(&context, request).await
        })
    }
}

impl NcmPlaylistService {
    pub fn user_playlists(
        &self,
        request: UserPlaylistsRequest,
    ) -> Result<Ticket<Vec<NcmPlaylistSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            playlists::list_ncm_user_playlists(&context, request).await
        })
    }

    pub fn playlist_detail(
        &self,
        request: PlaylistDetailRequest,
    ) -> Result<Ticket<NcmPlaylistSummary>, AppError> {
        self.0.perform(false, move |context| async move {
            playlists::get_ncm_playlist_detail(&context, request).await
        })
    }

    pub fn playlist_tracks(
        &self,
        request: PlaylistTracksRequest,
    ) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            playlists::list_ncm_playlist_tracks(&context, request).await
        })
    }

    pub fn update_playlist_tracks(
        &self,
        request: PlaylistTrackUpdateRequest,
    ) -> Result<Ticket<usize>, AppError> {
        self.0.perform(true, move |context| async move {
            playlists::update_ncm_playlist_tracks(&context, request).await
        })
    }
}

impl NcmCloudService {
    pub fn liked_song_ids(
        &self,
        request: LikelistRequest,
    ) -> Result<Ticket<Vec<crate::TrackId>>, AppError> {
        self.0.perform(false, move |context| async move {
            cloud::list_ncm_likelist_ids(&context, request).await
        })
    }

    pub fn cloud_tracks(
        &self,
        request: CloudTracksRequest,
    ) -> Result<Ticket<NcmCloudTracksPage>, AppError> {
        self.0.perform(false, move |context| async move {
            cloud::list_ncm_cloud_tracks(&context, request).await
        })
    }

    pub fn delete_cloud_track(&self, request: CloudDeleteRequest) -> Result<Ticket<()>, AppError> {
        self.0.perform(true, move |context| async move {
            cloud::delete_ncm_cloud_track(&context, request).await
        })
    }

    pub fn match_cloud_track(&self, request: CloudMatchRequest) -> Result<Ticket<()>, AppError> {
        self.0.perform(true, move |context| async move {
            cloud::match_ncm_cloud_track(&context, request).await
        })
    }
}

impl NcmCatalogService {
    pub fn home_feed(&self, request: HomeFeedRequest) -> Result<Ticket<NcmHomeFeed>, AppError> {
        self.0.perform(false, move |context| async move {
            home::get_ncm_home_feed(&context, request).await
        })
    }

    pub fn discover_playlists(
        &self,
        request: DiscoverPlaylistsRequest,
    ) -> Result<Ticket<DiscoverPage>, AppError> {
        self.0.perform(false, move |context| async move {
            discover::list_ncm_discover_playlists(&context, request).await
        })
    }

    pub fn discover_albums(
        &self,
        request: DiscoverAlbumsRequest,
    ) -> Result<Ticket<DiscoverPage>, AppError> {
        self.0.perform(false, move |context| async move {
            discover::list_ncm_discover_albums(&context, request).await
        })
    }

    pub fn discover_artists(
        &self,
        request: DiscoverArtistsRequest,
    ) -> Result<Ticket<Vec<NcmDiscoverCard>>, AppError> {
        self.0.perform(false, move |context| async move {
            discover::list_ncm_discover_artists(&context, request).await
        })
    }

    pub fn discover_toplists(&self) -> Result<Ticket<Vec<NcmDiscoverToplist>>, AppError> {
        self.0.perform(false, move |context| async move {
            discover::list_ncm_discover_toplists(&context).await
        })
    }

    pub fn discover_songs(
        &self,
        request: DiscoverSongsRequest,
    ) -> Result<Ticket<Vec<NcmTrackSummary>>, AppError> {
        self.0.perform(false, move |context| async move {
            discover::list_ncm_discover_songs(&context, request).await
        })
    }

    pub fn playlist_categories(&self) -> Result<Ticket<NcmDiscoverPlaylistCategories>, AppError> {
        self.0.perform(false, move |context| async move {
            discover::get_ncm_discover_playlist_categories(&context).await
        })
    }
}

impl NcmService {
    pub(crate) fn lyrics_for_metadata(
        &self,
        title: String,
        artist: Option<String>,
        matched_id: Option<crate::TrackId>,
        format_order: Vec<OnlineLyricFormat>,
        cancel: super::jobs::Cancellation,
    ) -> Result<Ticket<Option<ResolvedNcmTrackLyrics>>, AppError> {
        self.0
            .perform_cancellable(cancel, move |context| async move {
                resolution::fetch_online_lyrics_for_metadata(
                    &context,
                    &title,
                    artist.as_deref(),
                    matched_id,
                    &format_order,
                )
                .await
            })
    }

    pub fn resolve_track(
        &self,
        request: ResolveNcmTrackRequest,
    ) -> Result<Ticket<ResolvedNcmTrack>, AppError> {
        self.0.perform(false, move |context| async move {
            let bypass_cache = request.failed_source.is_some();
            resolution::resolve(&context, request, bypass_cache).await
        })
    }

    pub fn track_supplement(
        &self,
        request: ResolveNcmTrackSupplementRequest,
    ) -> Result<Ticket<ResolvedNcmTrackSupplement>, AppError> {
        self.track_supplement_with_cancellation(request, super::jobs::Cancellation::default())
    }

    pub fn track_supplement_with_cancellation(
        &self,
        request: ResolveNcmTrackSupplementRequest,
        cancel: super::jobs::Cancellation,
    ) -> Result<Ticket<ResolvedNcmTrackSupplement>, AppError> {
        self.0
            .perform_cancellable(cancel, move |context| async move {
                resolution::resolve_ncm_track_supplement(&context, request).await
            })
    }

    pub fn track_lyrics(
        &self,
        request: ResolveNcmTrackLyricsRequest,
    ) -> Result<Ticket<ResolvedNcmTrackLyrics>, AppError> {
        self.track_lyrics_with_cancellation(request, super::jobs::Cancellation::default())
    }

    pub fn track_lyrics_with_cancellation(
        &self,
        request: ResolveNcmTrackLyricsRequest,
        cancel: super::jobs::Cancellation,
    ) -> Result<Ticket<ResolvedNcmTrackLyrics>, AppError> {
        self.0
            .perform_cancellable(cancel, move |context| async move {
                resolution::resolve_ncm_track_lyrics(&context, request).await
            })
    }
}

fn perform_cancellable_request<T, F, Fut>(
    services: &AppServices,
    cancel: super::jobs::Cancellation,
    request: F,
) -> Result<Ticket<T>, AppError>
where
    T: Send + 'static,
    F: FnOnce(RequestContext) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, AppError>> + Send + 'static,
{
    perform_request(services, false, move |context| async move {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AppError::Cancelled),
            result = request(context) => result,
        }
    })
}

fn perform_request<T, F, Fut>(
    services: &AppServices,
    mutation: bool,
    request: F,
) -> Result<Ticket<T>, AppError>
where
    T: Send + 'static,
    F: FnOnce(RequestContext) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, AppError>> + Send + 'static,
{
    perform_request_with_intent(services, mutation, false, request)
}

fn perform_request_with_intent<T, F, Fut>(
    services: &AppServices,
    mutation: bool,
    playback_intent: bool,
    request: F,
) -> Result<Ticket<T>, AppError>
where
    T: Send + 'static,
    F: FnOnce(RequestContext) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, AppError>> + Send + 'static,
{
    let state = services.state()?;
    let owned = state.clone();
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    let prepare = state.clone();
    state.online.jobs.spawn_prepared(&state.control, move || {
        prepare.closing.check()?;
        if std::time::Instant::now() >= deadline {
            return Err(AppError::Timeout("Operation timed out".into()));
        }
        RequestContext::capture_account(prepare, deadline, playback_intent)
    }, move |receive| async move {
        let context = tokio::select! {
            biased;
            _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
            prepared = tokio::time::timeout_at(deadline.into(), async {
                receive?.result().await
            }) => prepared.map_err(|_| AppError::Timeout("Operation timed out".into()))??,
        };
        let revision = context.revision;
        let identity = context.user_id.zip(context.cookie.clone());
        let result = tokio::select! {
            biased;
            _ = owned.closing.cancelled() => return Err(AppError::Cancelled),
            response = tokio::time::timeout_at(deadline.into(), request(context)) => response.map_err(|_| AppError::Timeout("Operation timed out".into()))?,
        };
        let commit = owned.clone();
        owned.control.submit_wait(move || {
            if commit.closing.is_cancelled() { return Err(AppError::Cancelled); }
            if std::time::Instant::now() >= deadline { return Err(AppError::Timeout("Operation timed out".into())); }
            if commit.online.account_revision.load(Ordering::Acquire) != revision {
                return Err(AppError::Conflict("NCM account changed while request was running".into()));
            }
            if matches!(&result, Err(AppError::NcmSessionExpired))
                && let Some((user_id, cookie)) = identity {
                    super::accounts::expire_session(&commit, user_id, &cookie)?;
                }
            let value = result?;
            if mutation { commit.changes.publish(&[Domain::Providers]); }
            Ok(value)
        }).await?.result().await
    })
}

fn active_ncm_cookie(context: &RequestContext) -> Option<String> {
    context.cookie.clone()
}

fn inject_active_ncm_cookie(context: &RequestContext, query: &mut NcmQuery) {
    query.cookie = context.cookie.clone();
}

/// NetEase endpoints address a track by its numeric id.
fn ncm_id(id: crate::TrackId) -> Result<u64, AppError> {
    id.ncm()
        .filter(|id| *id > 0)
        .ok_or_else(|| AppError::InvalidInput("Track is not a NetEase track".into()))
}
fn invalid<T>(message: impl Into<String>) -> Result<T, AppError> {
    Err(AppError::InvalidInput(message.into()))
}
fn upstream<T>(message: impl Into<String>) -> Result<T, AppError> {
    Err(AppError::Upstream(message.into()))
}
fn ncm_error<T>(error: NcmApiError) -> Result<T, AppError> {
    Err(error.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{AppOptions, AppRuntime};

    #[test]
    fn lyric_provider_cancellation_drops_the_actual_held_request() {
        struct NotifyDrop(std::sync::mpsc::Sender<()>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let directory =
            std::env::temp_dir().join(format!("sumi-provider-cancel-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let cancel = super::super::jobs::Cancellation::default();
        let (entered, observed) = std::sync::mpsc::channel();
        let (dropped, drop_observed) = std::sync::mpsc::channel();
        let ticket = services
            .ncm()
            .0
            .perform_cancellable(cancel.clone(), move |_| async move {
                let _notify = NotifyDrop(dropped);
                entered.send(()).unwrap();
                std::future::pending::<Result<(), AppError>>().await
            })
            .unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        cancel.cancel();
        drop_observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(ticket.blocking_result(), Err(AppError::Cancelled)));
        // A pre-cancelled public request also terminates before upstream dispatch.
        let request = services
            .ncm()
            .track_lyrics_with_cancellation(
                ResolveNcmTrackLyricsRequest {
                    song_id: crate::TrackId::Ncm(42),
                    format_order: OnlineLyricFormat::default_order(),
                },
                cancel,
            )
            .unwrap();
        assert!(matches!(
            request.blocking_result(),
            Err(AppError::Cancelled)
        ));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn held_reply_uses_one_identity_and_cannot_cross_account_change() {
        let directory =
            std::env::temp_dir().join(format!("sumi-provider-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let pending = services
            .ncm()
            .0
            .perform(false, move |context| async move {
                assert!(context.cookie.is_none());
                assert!(context.user_id.is_none());
                entered.send(()).unwrap();
                wait.await.unwrap();
                Ok(42)
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        services
            .accounts()
            .save(crate::app_database::NcmAccountUpsert {
                user_id: 1,
                cookie: "local-fixture".into(),
                nickname: None,
                avatar_url: None,
                vip_type: None,
                level: None,
                signin_at_ms: None,
            })
            .unwrap()
            .blocking_result()
            .unwrap();
        release.send(()).unwrap();
        assert!(matches!(
            pending.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn close_drops_held_provider_work_and_terminates_its_ticket() {
        struct NotifyDrop(std::sync::mpsc::Sender<()>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let directory =
            std::env::temp_dir().join(format!("sumi-provider-close-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (dropped, observed) = std::sync::mpsc::channel();
        let ticket = services
            .ncm()
            .0
            .perform(false, move |_| async move {
                let _drop = NotifyDrop(dropped);
                entered.send(()).unwrap();
                std::future::pending::<Result<(), AppError>>().await
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        owner.shutdown().unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(ticket.blocking_result(), Err(AppError::Cancelled)));
        assert!(matches!(
            services.ncm().daily_tracks(42),
            Err(AppError::Closing)
        ));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn only_successful_provider_mutations_publish_a_revision() {
        let directory =
            std::env::temp_dir().join(format!("sumi-provider-revision-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let revision = || services.subscribe().unwrap().initial.providers;
        let before = revision();
        services
            .ncm()
            .0
            .perform(false, |_| async { Ok(()) })
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(revision(), before);
        let failed = services
            .ncm()
            .0
            .perform(true, |_| async {
                Err::<(), _>(AppError::Upstream("fixture".into()))
            })
            .unwrap()
            .blocking_result();
        assert!(failed.is_err());
        assert_eq!(revision(), before);
        services
            .ncm()
            .0
            .perform(true, |_| async { Ok(()) })
            .unwrap()
            .blocking_result()
            .unwrap();
        assert!(revision() > before);
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pending_resolution_cannot_commit_after_a_transport_intent() {
        let directory =
            std::env::temp_dir().join(format!("sumi-provider-intent-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let committed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let wrote = committed.clone();
        let ticket = services
            .ncm()
            .0
            .perform_with_intent(false, true, move |context| async move {
                entered.send(()).unwrap();
                wait.await.unwrap();
                context
                    .commit(move |_| {
                        wrote.store(true, Ordering::Release);
                        Ok(())
                    })
                    .await
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        services
            .playback()
            .stop()
            .unwrap()
            .blocking_result()
            .unwrap();
        release.send(()).unwrap();
        assert!(matches!(
            ticket.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert!(!committed.load(Ordering::Acquire));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn pending_resolution_cannot_commit_after_queue_play() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-provider-queue-intent-{}",
            rand::random::<u64>()
        ));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let path = directory.join("queued.wav");
        std::fs::write(&path, b"local invalid audio fixture").unwrap();
        services
            .queue()
            .replace(vec![crate::application::queue::QueueSource {
                path: path.to_string_lossy().into_owned(),
                source_key: None,
            }])
            .unwrap()
            .blocking_result()
            .unwrap();
        let entries = services
            .queue()
            .entries()
            .unwrap()
            .blocking_result()
            .unwrap();
        let (entered, started) = std::sync::mpsc::channel();
        let (release, wait) = tokio::sync::oneshot::channel();
        let committed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let wrote = committed.clone();
        let ticket = services
            .ncm()
            .0
            .perform_with_intent(false, true, move |context| async move {
                entered.send(()).unwrap();
                wait.await.unwrap();
                context
                    .commit(move |_| {
                        wrote.store(true, Ordering::Release);
                        Ok(())
                    })
                    .await
            })
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let played = services
            .queue()
            .play(Some(entries[0].entry_id), None)
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(played.current_queue_entry_id, Some(entries[0].entry_id));
        release.send(()).unwrap();
        assert!(matches!(
            ticket.blocking_result(),
            Err(AppError::Conflict(_))
        ));
        assert!(!committed.load(Ordering::Acquire));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn expired_resolution_cannot_commit_queued_side_effects() {
        let directory =
            std::env::temp_dir().join(format!("sumi-provider-deadline-{}", rand::random::<u64>()));
        let (owner, services) = AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let committed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let wrote = committed.clone();
        let ticket = services
            .ncm()
            .0
            .perform(false, move |mut context| async move {
                context.deadline = std::time::Instant::now();
                context
                    .commit(move |_| {
                        wrote.store(true, Ordering::Release);
                        Ok(())
                    })
                    .await
            })
            .unwrap();
        assert!(matches!(
            ticket.blocking_result(),
            Err(AppError::Timeout(_))
        ));
        assert!(!committed.load(Ordering::Acquire));
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod parser_tests;

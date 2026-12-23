use crate::{
    local_catalog::{Collections, Library, empty_library},
    lyric_content::{LyricLine, validate_lyrics},
};
use anyhow::{Result, ensure};
use async_channel::Sender;
#[cfg(test)]
use std::sync::mpsc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use sumi_application::app_database::QueueEntryRecord;
use sumi_application::application::{AppError, AppServices, jobs::Cancellation};
mod commands;
mod next;
mod online;
mod projection;
mod reads;
pub mod state;
use projection::{fetch_library, fetch_lyrics};

#[derive(Clone)]
pub enum Command {
    Load {
        path: String,
        source_key: Option<String>,
    },
    TogglePlay,
    SetPlaying(bool),
    PreparedOnline {
        generation: u64,
        items: Vec<sumi_application::application::queue::QueueItem>,
        account: Option<sumi_application::application::ncm::types::NcmAccountIdentity>,
        action: sumi_application::application::queue::QueueAction,
    },
    Seek(f64),
    SeekRequest {
        position: f64,
        request: u64,
    },
    Volume(f64),
    CycleRepeat,
    ToggleShuffle,
    Repeat(sumi_application::player::RepeatMode),
    Shuffle(sumi_application::player::ShuffleMode),
    Next,
    Previous,
    Refresh,
    Library,

    PlayLibrary {
        ids: Vec<String>,
        start: String,
    },
    PlayMediaNow(String),
    PlaySourceNow(sumi_application::application::queue::QueueSource),
    PlayQueue(i64),
    RemoveQueue(i64),
    MoveQueue {
        entry_id: i64,
        placement: sumi_application::app_database::QueueMovePlacement,
    },
    ClearQueue,
    EnqueueMedia(Vec<String>),
    EnqueueNextMedia(Vec<String>),
}
#[derive(Clone)]
pub struct Catalog {
    pub(crate) status: CatalogStatus,
    pub library: Arc<Library>,
    pub collections: Arc<Collections>,
    pub queue: Arc<Vec<Arc<QueueEntryRecord>>>,
    pub revision: u64,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            status: CatalogStatus::default(),
            library: Arc::new(empty_library()),
            collections: Arc::new(Collections::default()),
            queue: Arc::new(Vec::new()),
            revision: 0,
        }
    }
}
#[derive(Clone, Default, PartialEq)]
pub(crate) struct CatalogStatus {
    accepted: bool,
    pub error: Option<crate::i18n::Message>,
}

impl CatalogStatus {
    pub(crate) fn loading(&self) -> bool {
        !self.accepted && self.error.is_none()
    }

    fn begin_retry(&mut self) -> bool {
        if self.accepted || self.error.is_none() {
            return false;
        }
        self.error = None;
        true
    }

    fn accept(&mut self) -> bool {
        let changed = !self.accepted || self.error.is_some();
        self.accepted = true;
        self.error = None;
        changed
    }

    fn fail(&mut self, error: crate::i18n::Message) -> bool {
        let changed = self.error.as_ref() != Some(&error);
        self.error = Some(error);
        changed
    }
}

#[cfg(test)]
mod catalog_status_tests {
    use super::CatalogStatus;

    #[test]
    fn initial_load_failure_retry_and_acceptance_have_one_transition_owner() {
        let mut status = CatalogStatus::default();
        assert!(status.loading());
        assert!(status.fail("failed".into()));
        assert!(!status.loading());

        assert!(status.begin_retry());
        assert!(status.loading());
        assert!(!status.begin_retry());

        assert!(status.accept());
        assert!(!status.loading());
        assert!(status.error.is_none());
        assert!(!status.accept());
    }
}

#[derive(Clone, Default)]
pub struct Lyrics {
    pub format: Option<&'static str>,
    pub source: Option<String>,
    pub track: Option<String>,
    pub lines: Arc<Vec<LyricLine>>,
    pub revision: u64,
    pub error: Option<crate::i18n::Message>,
}
#[derive(Clone, Default)]
pub struct Artwork {
    pub media_id: Option<String>,
    pub bytes: Arc<[u8]>,
    pub pending: bool,
    pub revision: u64,
}
pub struct Client {
    pub feedback: crate::feedback::Inbox,
    pub mcp: Arc<crate::mcp::Mcp>,
    pub vcp: Arc<crate::vcp::Vcp>,
    pub likes: crate::likes::Likes,
    pub online_likes: crate::online_likes::OnlineLikes,
    pub services: AppServices,
    pub updates: crate::updates::Updates,
    pub state: state::State,
    seek_requests: AtomicU64,
    reads: reads::ReadService,
    online: online::OnlineResolver,
    pub covers: Arc<crate::cover_cache::CoverCache>,
    commands: commands::CommandSender,
    workers: crate::workers::Workers,
}
impl Client {
    pub(crate) fn start_updater(
        &self,
        directory: std::path::PathBuf,
    ) -> crate::software_update::Updater {
        crate::software_update::Updater::start(self.services.clone(), &self.workers, directory)
    }

    pub fn spawn_joined_worker(
        &self,
        name: &str,
        operation: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<()> {
        self.workers.spawn(name, operation)
    }

    pub fn next_seek_request(&self) -> u64 {
        self.seek_requests
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    pub fn seek_completion(&self) -> Option<reads::SeekCompletion> {
        self.reads.seek_completion()
    }

    pub fn configure_lyrics(&self, config: &crate::preferences::LocalLyricLibrary) {
        self.reads.lyrics_changed(Some(if config.enabled {
            config.directories.clone()
        } else {
            vec![]
        }));
    }
    pub fn configure_lyric_exclusion(&self, config: &crate::preferences::LyricExclusion) {
        self.reads
            .set_lyric_filter(crate::lyric_content::Filter::new(config));
    }
    pub fn configure_lyric_resolution(&self, options: &crate::preferences::LyricResolutionOptions) {
        self.reads.lyric_resolution_changed(options.clone());
    }
    pub fn configure_lyric_processing(&self, options: crate::preferences::LyricProcessing) {
        self.reads.lyric_processing_changed(options);
    }
    pub fn refresh_lyrics(&self) {
        if let Err(error) = self.services.assets().refresh_local_lyrics() {
            log::warn!("Could not refresh local lyrics: {error}");
        }
        self.reads.lyrics_changed(None);
    }
    pub fn new(services: AppServices) -> Result<Self> {
        let workers = crate::workers::Workers::new(services.background_executor()?);
        let mut subscription = services.subscribe()?;
        let mut events = services.playback().events()?;
        let event_cancel = Cancellation::default();
        let updates = crate::updates::Updates::default();
        let feedback = crate::feedback::Inbox::new(updates.clone());
        let state = state::State::default();
        let stop = Arc::new(AtomicBool::new(false));
        let online_generation = Arc::new(AtomicU64::new(0));
        let close_stop = stop.clone();
        let close_events = event_cancel.clone();
        workers.on_shutdown(move || {
            close_stop.store(true, Ordering::Release);
            close_events.cancel();
        });
        let app = services.clone();
        let likes = crate::likes::Likes::start(
            app.clone(),
            &workers,
            updates.clone(),
            stop.clone(),
            feedback.clone(),
        );
        let online_likes = crate::online_likes::OnlineLikes::start(
            app.clone(),
            &workers,
            updates.clone(),
            stop.clone(),
            feedback.clone(),
        );
        let thumbnail_app = services.clone();
        let covers = Arc::new(crate::cover_cache::CoverCache::new(&workers, move |id| {
            let app = thumbnail_app.clone();
            async move {
                if id.starts_with("http://") || id.starts_with("https://") {
                    let url = thumbnail_remote_url(&id);
                    Ok(app
                        .assets()
                        .remote_cover(url)
                        .map_err(anyhow::Error::from)?
                        .result()
                        .await?
                        .map(|cover| cover.bytes))
                } else {
                    match app
                        .assets()
                        .cover(id)
                        .map_err(anyhow::Error::from)?
                        .result()
                        .await
                    {
                        Ok(cover) => Ok(Some(cover.bytes)),
                        Err(AppError::NotFound(_)) => Ok(None),
                        Err(error) => Err(error.into()),
                    }
                }
            }
        }));
        let reads = reads::ReadService::start(
            app.clone(),
            &workers,
            reads::Snapshots {
                state: state.clone(),
                queue_revision: subscription.initial.queue,
            },
            covers.clone(),
            updates.clone(),
            stop.clone(),
        );
        let next_track = next::Next::start(
            &workers,
            reads.clone(),
            online_generation.clone(),
            stop.clone(),
            feedback.clone(),
        );
        let command_sender = commands::CommandSender::start(
            &workers,
            commands::CommandInputs {
                app: app.clone(),
                reader: reads.clone(),
                next_track: next_track.clone(),
                online_generation: online_generation.clone(),
                stop: stop.clone(),
                feedback: feedback.clone(),
            },
        );
        let online = online::OnlineResolver::start(
            app,
            &workers,
            command_sender.clone(),
            online_generation.clone(),
            stop.clone(),
        );
        let event_reads = reads.clone();
        let event_updates = updates.clone();
        let event_likes = likes.clone();
        let event_online_likes = online_likes.clone();
        let cancelled = event_cancel.clone();
        let event_feedback = feedback.clone();
        workers.spawn_task(async move {
            let mut revisions = subscription.initial;
            loop {
                tokio::select! {
                    biased;
                    _ = cancelled.cancelled() => break,
                    changed = subscription.changed() => {
                        let Ok(next) = changed else { break };
                        if next.catalog != revisions.catalog { event_reads.library(); }
                        if next.metadata != revisions.metadata { event_reads.tags_changed(); }
                        if next.queue != revisions.queue { event_reads.queue_at_revision(next.queue); }
                        // Revision publication owns snapshot invalidation, including periodic clock updates.
                        if next.transport != revisions.transport || next.settings != revisions.settings || next.clock != revisions.clock { event_reads.refresh(); }
                        if next.likes != revisions.likes {
                            event_likes.refresh();
                            event_updates.publish(crate::updates::LOCAL_LIKES);
                        }
                        if next.history != revisions.history { event_updates.publish(crate::updates::HISTORY); }
                        if next.listening != revisions.listening { event_updates.publish(crate::updates::LISTENING); }
                        if next.playlists != revisions.playlists { event_updates.publish(crate::updates::PLAYLISTS); }
                        if next.accounts != revisions.accounts { event_reads.account_changed(); event_updates.publish(crate::updates::ACCOUNTS); }
                        if next.providers != revisions.providers { event_online_likes.refresh(); event_updates.publish(crate::updates::PROVIDERS); }
                        if next.settings != revisions.settings { event_updates.publish(crate::updates::SETTINGS); }
                        if next.downloads != revisions.downloads { event_updates.publish(crate::updates::DOWNLOADS); }
                        if next.transport != revisions.transport { event_updates.publish(crate::updates::OUTPUT); }
                        revisions = next;
                    }
                    event = events.recv() => match event {
                        Ok(event) => {
                            if let sumi_application::application::messages::Event::LoadError(error) = &event {
                                event_feedback.report(crate::i18n::error(error));
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        });
        let client = Self {
            feedback,
            mcp: Arc::new(crate::mcp::Mcp::new(services.clone())),
            vcp: Arc::new(crate::vcp::Vcp::new(services.clone())),
            likes,
            online_likes,
            services,
            updates,
            reads,
            online,
            covers,
            state,
            seek_requests: AtomicU64::new(0),
            commands: command_sender,
            workers,
        };
        client.reads.queue();
        client.send(Command::Refresh);
        client.send(Command::Library);
        Ok(client)
    }
    pub fn send(&self, command: Command) {
        self.commands.send(command);
    }
    pub fn report_message(&self, message: crate::i18n::Message) {
        self.commands.report_message(message);
    }
    pub fn row_play_scope(
        &self,
        current: bool,
        cx: &gpui_kit::App,
    ) -> Option<crate::preferences::PlayScope> {
        if current {
            self.send(Command::TogglePlay);
            None
        } else {
            Some(
                cx.global::<crate::preferences::Preferences>()
                    .song_list_play_scope,
            )
        }
    }
    pub fn play_online(&self, song: sumi_application::TrackId) {
        let generation = self.begin_online_preparation();
        self.online.request(online::Intent {
            generation,
            song,
            failed_source: None,
        });
    }
    pub fn begin_online_preparation(&self) -> u64 {
        self.commands.begin_online_preparation()
    }
    pub fn online_preparation_current(&self, generation: u64) -> bool {
        self.commands.online_preparation_current(generation)
    }
}
impl Client {
    /// Signal on close, then join from the host after the GPUI event loop exits.
    pub fn request_shutdown(&self) {
        self.mcp.request_shutdown();
        self.vcp.request_shutdown();
        self.workers.request_shutdown();
        self.covers.request_shutdown();
    }
    pub fn shutdown(&self) -> Result<()> {
        self.request_shutdown();
        let mcp = self.mcp.shutdown();
        self.vcp.shutdown();
        let workers = self.workers.join();
        mcp.and(workers)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

fn thumbnail_remote_url(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return url.to_owned();
    };
    if rest.contains('?') || rest.contains('#') {
        return url.to_owned();
    }
    let authority = rest.split('/').next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let host = host_port
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host == "music.126.net" || host.ends_with(".music.126.net") {
        format!("{url}?param=320y320")
    } else {
        url.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::thumbnail_remote_url;

    #[test]
    fn netease_thumbnail_urls_request_320px_variants_without_mutating_signed_or_other_hosts() {
        assert_eq!(
            thumbnail_remote_url("https://p1.music.126.net/abc/123.jpg"),
            "https://p1.music.126.net/abc/123.jpg?param=320y320"
        );
        assert_eq!(
            thumbnail_remote_url("http://P2.MUSIC.126.NET/abc/123.jpg"),
            "http://P2.MUSIC.126.NET/abc/123.jpg?param=320y320"
        );
        assert_eq!(
            thumbnail_remote_url("https://p1.music.126.net/abc/123.jpg?param=180y180"),
            "https://p1.music.126.net/abc/123.jpg?param=180y180"
        );
        assert_eq!(
            thumbnail_remote_url("https://p1.music.126.net/abc/123.jpg#frag"),
            "https://p1.music.126.net/abc/123.jpg#frag"
        );
        assert_eq!(
            thumbnail_remote_url("https://cdn.example.com/music.126.net/cover.jpg"),
            "https://cdn.example.com/music.126.net/cover.jpg"
        );
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

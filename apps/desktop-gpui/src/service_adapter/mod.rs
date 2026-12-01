use crate::{
    local_catalog::Collections,
    model::{Library, LyricLine, QueueEntry, validate_lyrics},
};
use anyhow::{Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, SyncSender},
};
use sumi_application::application::{AppError, AppServices, jobs::Cancellation};
mod commands;
mod next;
mod online;
mod projection;
mod reads;
pub mod state;
use projection::{fetch_artwork, fetch_library, fetch_lyrics};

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
        paths: Vec<String>,
        start: usize,
        append: bool,
    },
    Seek(f64),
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
    pub queue: Arc<Vec<Arc<QueueEntry>>>,
    pub revision: u64,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            status: CatalogStatus::default(),
            library: Arc::new(crate::model::empty_library()),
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
    pub revision: u64,
}
pub struct Client {
    pub feedback: crate::feedback::Inbox,
    pub mcp: Arc<crate::mcp::Mcp>,
    pub likes: crate::likes::Likes,
    pub online_likes: crate::online_likes::OnlineLikes,
    pub services: AppServices,
    pub updates: crate::updates::Updates,
    pub state: state::State,
    reads: reads::ReadService,
    online: online::OnlineResolver,
    pub covers: Arc<crate::cover_cache::CoverCache>,
    commands: commands::CommandSender,
    workers: crate::workers::Workers,
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) probe_actions: Option<async_channel::Receiver<crate::actions::Action>>,
}
impl Client {
    pub fn configure_lyrics(&self, config: &crate::preferences::LocalLyricLibrary) {
        self.reads.lyrics_changed(Some(if config.enabled {
            config.directories.clone()
        } else {
            vec![]
        }));
    }
    pub fn refresh_lyrics(&self) {
        if let Err(error) = self.services.assets().refresh_local_lyrics() {
            log::warn!("Could not refresh local lyrics: {error}");
        }
        self.reads.lyrics_changed(None);
    }
    #[cfg(all(windows, feature = "native-probe"))]
    pub fn start_probe(&mut self, directory: std::path::PathBuf) -> Result<()> {
        let (actions, receiver) = async_channel::bounded(1);
        crate::native_probe::start(
            self.services.clone(),
            &self.workers,
            directory,
            actions,
            crate::native_probe::Metadata {
                state: self.state.clone(),
            },
        )?;
        self.probe_actions = Some(receiver);
        Ok(())
    }
    pub fn new(services: AppServices) -> Result<Self> {
        let workers = crate::workers::Workers::default();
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
        )?;
        let online_likes = crate::online_likes::OnlineLikes::start(
            app.clone(),
            &workers,
            updates.clone(),
            stop.clone(),
            feedback.clone(),
        )?;
        let thumbnail_app = services.clone();
        let covers = Arc::new(crate::cover_cache::CoverCache::new(
            move |id| {
                if id.starts_with("http://") || id.starts_with("https://") {
                    let cover = thumbnail_app
                        .assets()
                        .remote_cover(id.to_owned())?
                        .blocking_result()?;
                    Ok(cover.map(|cover| cover.bytes))
                } else {
                    fetch_artwork(&thumbnail_app, id)
                }
            },
            updates.clone(),
        )?);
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
        )?;
        let next_track = next::Next::start(
            &workers,
            reads.clone(),
            online_generation.clone(),
            stop.clone(),
            feedback.clone(),
        )?;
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
        )?;
        let online = online::OnlineResolver::start(
            app,
            &workers,
            command_sender.clone(),
            online_generation.clone(),
            stop.clone(),
        )
        .inspect_err(|_| reads.shutdown())?;
        let event_reads = reads.clone();
        let event_updates = updates.clone();
        let event_likes = likes.clone();
        let event_online_likes = online_likes.clone();
        let cancelled = event_cancel.clone();
        let event_feedback = feedback.clone();
        workers.spawn("sumi-events", move || futures_lite::future::block_on(async move {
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
                        if next.transport != revisions.transport || next.settings != revisions.settings { event_reads.refresh(); }
                        if next.likes != revisions.likes { event_likes.refresh(); }
                        if next.history != revisions.history || next.listening != revisions.listening { event_updates.publish(crate::updates::HISTORY); }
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
                            if matches!(
                                event,
                                sumi_application::application::messages::Event::Position { .. }
                                    | sumi_application::application::messages::Event::LoadComplete { .. }
                                    | sumi_application::application::messages::Event::LoadError(_)
                                    | sumi_application::application::messages::Event::TrackChanged(_)
                                    | sumi_application::application::messages::Event::PlaybackEnded(_)
                                    | sumi_application::application::messages::Event::Play { .. }
                                    | sumi_application::application::messages::Event::Pause { .. }
                                    | sumi_application::application::messages::Event::Stop { .. }
                                    | sumi_application::application::messages::Event::Seek { .. }
                            ) {
                                event_reads.refresh();
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => { event_reads.refresh(); event_reads.queue(); }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }))?;
        let client = Self {
            feedback,
            mcp: Arc::new(crate::mcp::Mcp::new(services.clone())),
            likes,
            online_likes,
            services,
            updates,
            reads,
            online,
            covers,
            state,
            commands: command_sender,
            #[cfg(all(windows, feature = "native-probe"))]
            probe_actions: None,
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
        self.workers.request_shutdown();
        self.covers.request_shutdown();
    }
    pub fn shutdown(&self) -> Result<()> {
        self.request_shutdown();
        let mcp = self.mcp.shutdown();
        let workers = self.workers.join();
        let covers = self.covers.join();
        mcp.and(workers).and(covers)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

use crate::{
    local_catalog::Collections,
    model::{Library, LyricLine, Playback, QueueEntry, validate_lyrics},
};
use anyhow::{Context, Result, ensure};
use lyne_app::application::{AppError, AppServices, jobs::Cancellation};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Instant,
};
mod commands;
mod next;
mod online;
mod projection;
mod reads;
use projection::{fetch_artwork, fetch_library, fetch_lyrics};

#[derive(Clone)]
pub enum Command {
    Load {
        path: String,
        source_key: Option<String>,
    },
    TogglePlay,
    SetPlaying(bool),
    PlayOnline(lyne_app::TrackId),
    ResolvedOnline {
        intent: online::Intent,
        result: std::result::Result<String, crate::i18n::Message>,
    },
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
    Repeat(lyne_app::player::RepeatMode),
    Shuffle(lyne_app::player::ShuffleMode),
    Next,
    Previous,
    Refresh,
    Library,

    PlayLibrary {
        ids: Vec<String>,
        start: String,
    },
    PlayQueue(u64),
    RemoveQueue(u64),
    MoveQueue {
        entry_id: u64,
        placement: lyne_app::app_database::QueueMovePlacement,
    },
    ClearQueue,
    EnqueueMedia(Vec<String>),
    EnqueueNextMedia(Vec<String>),
}
#[derive(Clone, Default)]
pub struct Catalog {
    pub library: Arc<Library>,
    pub collections: Arc<Collections>,
    pub visible: Arc<Vec<usize>>,
    pub queue: Arc<Vec<Arc<QueueEntry>>>,
    pub queue_domain_revision: u64,
    pub queue_loaded: bool,
    pub revision: u64,
    pub loading: bool,
    pub error: Option<crate::i18n::Message>,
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
    pub bytes: Arc<Vec<u8>>,
    pub mime: String,
    pub revision: u64,
}
pub struct Client {
    pub mcp: Arc<crate::mcp::Mcp>,
    pub likes: crate::likes::Likes,
    pub online_likes: crate::online_likes::OnlineLikes,
    pub services: AppServices,
    pub updates: crate::updates::Updates,
    reads: reads::ReadService,
    online: online::OnlineResolver,
    pub covers: Arc<crate::cover_cache::CoverCache>,
    pub playback: Arc<Mutex<Playback>>,
    pub catalog: Arc<Mutex<Catalog>>,
    pub lyrics: Arc<Mutex<Lyrics>>,
    pub artwork: Arc<Mutex<Artwork>>,
    tx: SyncSender<Command>,
    stop: Arc<AtomicBool>,
    event_cancel: Cancellation,
    workers: crate::workers::Workers,
    online_generation: Arc<AtomicU64>,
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
                lyrics: self.lyrics.clone(),
                artwork: self.artwork.clone(),
            },
        )?;
        self.probe_actions = Some(receiver);
        Ok(())
    }
    pub fn connect(services: AppServices) -> Result<Self> {
        let workers = crate::workers::Workers::default();
        let mut subscription = services.subscribe()?;
        let mut events = services.playback().events()?;
        let event_cancel = Cancellation::default();
        let updates = crate::updates::Updates::default();
        let playback = Arc::new(Mutex::new(Playback {
            connected: true,
            ..Playback::default()
        }));
        let initial_catalog = Catalog {
            queue_domain_revision: subscription.initial.queue,
            ..Catalog::default()
        };
        let catalog = Arc::new(Mutex::new(initial_catalog));
        let lyrics = Arc::new(Mutex::new(Lyrics::default()));
        let artwork = Arc::new(Mutex::new(Artwork::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let online_generation = Arc::new(AtomicU64::new(0));
        let preparation_generation = online_generation.clone();
        let (tx, rx) = mpsc::sync_channel(32);
        let close_commands = tx.clone();
        let close_stop = stop.clone();
        let close_events = event_cancel.clone();
        workers.on_shutdown(move || {
            close_stop.store(true, Ordering::Release);
            close_events.cancel();
            let _ = close_commands.try_send(Command::Refresh);
        });
        let app = services.clone();
        let likes = crate::likes::Likes::start(
            app.clone(),
            &workers,
            updates.clone(),
            stop.clone(),
            playback.clone(),
        )?;
        let online_likes = crate::online_likes::OnlineLikes::start(
            app.clone(),
            &workers,
            updates.clone(),
            stop.clone(),
            playback.clone(),
        )?;
        let thumbnail_app = services.clone();
        let remote_artwork = crate::remote_artwork::RemoteArtwork::new()?;
        let covers = Arc::new(crate::cover_cache::CoverCache::new(
            move |id| {
                if id.starts_with("http://") || id.starts_with("https://") {
                    remote_artwork.fetch(id)
                } else {
                    fetch_artwork(&thumbnail_app, id).map(|image| image.map(|(bytes, _)| bytes))
                }
            },
            updates.clone(),
        )?);
        let reads = reads::ReadService::start(
            app.clone(),
            &workers,
            reads::Snapshots {
                playback: playback.clone(),
                catalog: catalog.clone(),
                lyrics: lyrics.clone(),
                artwork: artwork.clone(),
            },
            covers.clone(),
            updates.clone(),
            stop.clone(),
        )?;
        let next_track = next::Next::start(
            &workers,
            playback.clone(),
            reads.clone(),
            online_generation.clone(),
            stop.clone(),
        )?;
        let reader = reads.clone();
        let online = online::OnlineResolver::start(
            app.clone(),
            &workers,
            tx.clone(),
            online_generation.clone(),
            stop.clone(),
            playback.clone(),
            updates.clone(),
        )
        .inspect_err(|_| reads.shutdown())?;
        let commands = commands::CommandWorker {
            app,
            state: playback.clone(),
            reader,
            resolve_retry: online.clone(),
            next_track,
            preparation_generation,
            cancelled: stop.clone(),
        };
        workers
            .spawn("lyne-service", move || commands.run(rx))
            .context("Start audio command worker")?;
        let state = playback.clone();
        let event_reads = reads.clone();
        let event_updates = updates.clone();
        let event_likes = likes.clone();
        let event_online_likes = online_likes.clone();
        let cancelled = event_cancel.clone();
        workers.spawn("lyne-events", move || futures_lite::future::block_on(async move {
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
                            let changed = state.lock().expect("playback state poisoned").apply_application_event(&event, Instant::now());
                            if changed { event_reads.playback_changed(); }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => { event_reads.refresh(); event_reads.queue(); }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }))?;
        let client = Self {
            mcp: Arc::new(crate::mcp::Mcp::new(services.clone())),
            likes,
            online_likes,
            services,
            updates,
            reads,
            online,
            covers,
            playback,
            catalog,
            lyrics,
            artwork,
            tx,
            stop,
            online_generation,
            #[cfg(all(windows, feature = "native-probe"))]
            probe_actions: None,
            event_cancel,
            workers,
        };
        client.reads.queue();
        client.send(Command::Refresh);
        client.send(Command::Library);
        Ok(client)
    }
    pub fn send(&self, command: Command) {
        match command {
            Command::PlayOnline(song) => {
                self.online.request(online::Intent {
                    generation: self.begin_online_preparation(),
                    song,
                    failed_source: None,
                });
                return;
            }
            Command::Refresh => {
                self.reads.refresh();
                return;
            }
            Command::Library => {
                self.reads.library();
                return;
            }
            _ => {}
        }
        if matches!(
            command,
            Command::Load { .. }
                | Command::TogglePlay
                | Command::SetPlaying(_)
                | Command::PlayOnline(_)
                | Command::PlayLibrary { .. }
                | Command::PlayQueue(_)
                | Command::Next
                | Command::Previous
                | Command::Seek(_)
                | Command::ClearQueue
                | Command::RemoveQueue(_)
                | Command::MoveQueue { .. }
                | Command::EnqueueMedia(_)
                | Command::EnqueueNextMedia(_)
        ) {
            self.online_generation.fetch_add(1, Ordering::AcqRel);
        }
        if self.tx.try_send(command).is_err()
            && let Ok(mut p) = self.playback.lock()
        {
            p.error = Some(crate::tm!("client.too_many_requests_try_again_shortly"));
            p.revision += 1;
        }
        self.updates.publish(crate::updates::PLAYBACK);
    }
    pub fn begin_online_preparation(&self) -> u64 {
        self.online_generation.fetch_add(1, Ordering::AcqRel) + 1
    }
    pub fn online_preparation_current(&self, generation: u64) -> bool {
        !self.stop.load(Ordering::Relaxed)
            && self.online_generation.load(Ordering::Acquire) == generation
    }
}
impl Client {
    /// Signal on close, then join from the host after the GPUI event loop exits.
    pub fn request_shutdown(&self) {
        self.mcp.request_shutdown();
        self.workers.request_shutdown();
        self.stop.store(true, Ordering::Release);
        self.event_cancel.cancel();
        let _ = self.tx.try_send(Command::Refresh);
        self.reads.wake_shutdown();
        self.online.wake_shutdown();
        self.likes.shutdown();
        self.online_likes.shutdown();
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

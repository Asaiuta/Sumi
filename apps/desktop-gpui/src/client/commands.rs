//! Submit mutations directly to sumi-app and serialize their terminal replies.
use super::{AppServices, Command, Playback, next, online, reads};
use anyhow::{Context, Result};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Instant,
};
use sumi_app::application::{
    AppError, jobs::Ticket, playback::PlaybackSnapshot, queue::QueueSource,
};

const MAX_PENDING_REPLIES: usize = 33;

type ReplyWork = Box<dyn FnOnce() -> Result<Option<PlaybackSnapshot>, AppError> + Send + 'static>;

pub(super) struct CommandInputs {
    pub(super) app: AppServices,
    pub(super) state: Arc<Mutex<Playback>>,
    pub(super) reader: reads::ReadService,
    pub(super) next_track: next::Next,
    pub(super) online_generation: Arc<AtomicU64>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) feedback: crate::feedback::Inbox,
}

enum Message {
    Reply {
        scope: crate::model::ReplyScope,
        work: ReplyWork,
        _permit: ReplyPermit,
    },
    Stop,
}

struct ReplyPermit(Arc<AtomicUsize>);

impl Drop for ReplyPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub(super) struct CommandSender {
    app: AppServices,
    state: Arc<Mutex<Playback>>,
    reader: reads::ReadService,
    next_track: next::Next,
    online_generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    feedback: crate::feedback::Inbox,
    replies: SyncSender<Message>,
    pending_replies: Arc<AtomicUsize>,
    admission: Arc<Mutex<()>>,
}

impl CommandSender {
    pub fn start(workers: &crate::workers::Workers, inputs: CommandInputs) -> Result<Self> {
        let CommandInputs {
            app,
            state,
            reader,
            next_track,
            online_generation,
            stop,
            feedback,
        } = inputs;
        let (replies, receiver) = mpsc::sync_channel(MAX_PENDING_REPLIES);
        let pending_replies = Arc::new(AtomicUsize::new(0));
        let worker_state = state.clone();
        let worker_reader = reader.clone();
        let worker_stop = stop.clone();
        let worker_feedback = feedback.clone();
        workers
            .spawn("sumi-command-replies", move || {
                while let Ok(message) = receiver.recv() {
                    match message {
                        Message::Stop => break,
                        Message::Reply { scope, work, .. }
                            if worker_stop.load(Ordering::Acquire) =>
                        {
                            drop((scope, work));
                            break;
                        }
                        Message::Reply { scope, work, .. } => {
                            let before = worker_state
                                .lock()
                                .expect("playback state poisoned")
                                .stamp();
                            let result = work();
                            if worker_stop.load(Ordering::Acquire) {
                                break;
                            }
                            match result {
                                Ok(snapshot) => {
                                    if let Ok(mut playback) = worker_state.lock() {
                                        if let Some(snapshot) = snapshot {
                                            playback.apply_snapshot_reply(
                                                &snapshot,
                                                &before,
                                                scope,
                                                Instant::now(),
                                            );
                                        }
                                        playback.revision += 1;
                                    }
                                }
                                Err(error) => {
                                    worker_feedback.report(Self::error_message(&error));
                                }
                            }
                            worker_reader.playback_changed();
                        }
                    }
                }
            })
            .context("Start audio command reply worker")?;

        let shutdown_replies = replies.clone();
        let shutdown_stop = stop.clone();
        workers.on_shutdown(move || {
            shutdown_stop.store(true, Ordering::Release);
            let _ = shutdown_replies.try_send(Message::Stop);
        });

        Ok(Self {
            app,
            state,
            reader,
            next_track,
            online_generation,
            stop,
            feedback,
            replies,
            pending_replies,
            admission: Arc::new(Mutex::new(())),
        })
    }

    pub fn send(&self, command: Command) {
        let _admission = self.admission.lock();
        if self.stop.load(Ordering::Acquire) {
            return;
        }

        if Self::invalidates_online_preparation(&command) {
            self.online_generation.fetch_add(1, Ordering::AcqRel);
        }

        let result = match command {
            Command::Refresh => {
                self.reader.refresh();
                return;
            }
            Command::Library => {
                self.reader.library();
                return;
            }
            Command::Next => {
                let stamp = self.state.lock().expect("playback state poisoned").stamp();
                self.next_track
                    .submit(
                        &self.app,
                        stamp,
                        self.online_generation.load(Ordering::Acquire),
                    )
                    .map_err(|error| AppError::Failed(error.to_string()))
            }
            Command::Load { path, source_key } => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| {
                    app.playback()
                        .load(sumi_app::application::playback::LoadTrack {
                            path,
                            source_key,
                            autoplay: true,
                        })
                },
                |result| result.map(Some),
            ),
            Command::TogglePlay => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                |app| app.playback().toggle_play(),
                |result| result.map(Some),
            ),
            Command::SetPlaying(playing) => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| {
                    if playing {
                        app.playback().play()
                    } else {
                        app.playback().pause()
                    }
                },
                |result| result.map(Some),
            ),
            Command::Seek(position) => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| app.playback().seek(position),
                |result| result.map(Some),
            ),
            Command::Volume(volume) => {
                if !volume.is_finite() || !(0. ..=1.).contains(&volume) {
                    Err(AppError::InvalidInput("Invalid volume".into()))
                } else {
                    self.submit_reply(
                        crate::model::ReplyScope::Volume,
                        move |app| {
                            app.settings().commit(
                                sumi_app::settings::PersistentSettingsUpdate {
                                    volume: Some(volume as f32),
                                    ..Default::default()
                                },
                                None,
                                None,
                            )
                        },
                        |result| {
                            result?.map_err(|error| {
                                AppError::Failed(crate::i18n::error(&error).to_string())
                            })?;
                            Ok(None)
                        },
                    )
                }
            }
            Command::Repeat(mode) => self.submit_reply(
                crate::model::ReplyScope::Repeat,
                move |app| app.playback().repeat(mode),
                |result| result.map(Some),
            ),
            Command::Shuffle(mode) => self.submit_reply(
                crate::model::ReplyScope::Shuffle,
                move |app| app.playback().shuffle(mode),
                |result| result.map(Some),
            ),
            Command::CycleRepeat => self.submit_reply(
                crate::model::ReplyScope::Repeat,
                |app| app.playback().cycle_repeat(),
                |result| result.map(Some),
            ),
            Command::ToggleShuffle => self.submit_reply(
                crate::model::ReplyScope::Shuffle,
                |app| app.playback().toggle_shuffle(),
                |result| result.map(Some),
            ),
            Command::EnqueueMedia(ids) => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| app.queue().enqueue_media(ids),
                |result| result.map(|_| None),
            ),
            Command::EnqueueNextMedia(ids) => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| app.queue().insert_media_next(ids),
                |result| result.map(|_| None),
            ),
            Command::MoveQueue {
                entry_id,
                placement,
            } => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| app.queue().move_entry(entry_id, placement),
                |result| result.map(|_| None),
            ),
            Command::Previous => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                |app| app.queue().previous(),
                |result| result.map(Some),
            ),
            Command::PlayQueue(entry) => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| app.queue().play(Some(entry), None),
                |result| result.map(Some),
            ),
            Command::RemoveQueue(entry) => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| app.queue().remove(entry),
                |result| result.map(|_| None),
            ),
            Command::ClearQueue => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                |app| app.queue().clear(),
                |result| result.map(|_| None),
            ),
            Command::PlayLibrary { ids, start } => self.submit_reply(
                crate::model::ReplyScope::Snapshot,
                move |app| app.queue().replace_from_media(ids, Some(start)),
                |result| result.map(|playback| Some(playback.state)),
            ),
            Command::PreparedOnline {
                generation,
                paths,
                start,
                append,
            } => {
                if !self.online_preparation_current(generation) {
                    return;
                }
                match paths.get(start) {
                    None => Err(AppError::InvalidInput(
                        "Prepared start track is missing".into(),
                    )),
                    Some(_) => {
                        let sources = paths
                            .into_iter()
                            .map(|path| QueueSource {
                                path,
                                source_key: None,
                            })
                            .collect::<Vec<_>>();
                        if append {
                            self.submit_reply(
                                crate::model::ReplyScope::Snapshot,
                                move |app| app.queue().enqueue(sources),
                                |result| result.map(|_| None),
                            )
                        } else {
                            self.submit_reply(
                                crate::model::ReplyScope::Snapshot,
                                move |app| app.queue().replace_and_play(sources, start),
                                |result| result.map(Some),
                            )
                        }
                    }
                }
            }
        };

        if let Err(error) = result {
            self.report_error(error);
        }
    }

    pub fn submit_online_load(
        &self,
        intent: online::Intent,
        path: String,
        retry: online::OnlineResolver,
    ) {
        let _admission = self.admission.lock();
        if !self.online_preparation_current(intent.generation) {
            return;
        }

        let generation = intent.generation;
        let failed_source = intent.failed_source.clone();
        let retry_path = path.clone();
        let current = self.clone();
        let result = self.submit_reply(
            crate::model::ReplyScope::Snapshot,
            move |app| {
                app.playback()
                    .load(sumi_app::application::playback::LoadTrack {
                        path,
                        source_key: None,
                        autoplay: true,
                    })
            },
            move |result| match result {
                Ok(snapshot) => Ok(Some(snapshot)),
                Err(_) if !current.online_preparation_current(generation) => Ok(None),
                Err(_) if failed_source.is_none() => {
                    retry.request(online::Intent {
                        failed_source: Some(retry_path),
                        ..intent
                    });
                    Ok(None)
                }
                Err(error) => Err(error),
            },
        );

        if let Err(error) = result {
            self.report_error(error);
        }
    }

    pub fn report_message(&self, message: crate::i18n::Message) {
        self.feedback.report(message);
    }

    pub fn begin_online_preparation(&self) -> u64 {
        let _admission = self.admission.lock();
        self.online_generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn online_preparation_current(&self, generation: u64) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self.online_generation.load(Ordering::Acquire) == generation
    }

    fn submit_reply<T: Send + 'static>(
        &self,
        scope: crate::model::ReplyScope,
        start: impl FnOnce(&AppServices) -> Result<Ticket<T>, AppError>,
        finish: impl FnOnce(Result<T, AppError>) -> Result<Option<PlaybackSnapshot>, AppError>
        + Send
        + 'static,
    ) -> Result<(), AppError> {
        let permit = self.reserve_reply()?;
        let ticket = start(&self.app)?;
        let work = Box::new(move || finish(ticket.blocking_result()));
        self.replies
            .try_send(Message::Reply {
                scope,
                work,
                _permit: permit,
            })
            .map_err(|_| AppError::Closing)
    }

    fn reserve_reply(&self) -> Result<ReplyPermit, AppError> {
        let pending = self.pending_replies.load(Ordering::Acquire);
        if pending >= MAX_PENDING_REPLIES {
            return Err(AppError::Busy);
        }
        self.pending_replies.fetch_add(1, Ordering::AcqRel);
        Ok(ReplyPermit(self.pending_replies.clone()))
    }

    fn report_error(&self, error: AppError) {
        self.feedback.report(Self::error_message(&error));
    }

    fn error_message(error: &AppError) -> crate::i18n::Message {
        if matches!(error, AppError::Busy) {
            crate::tm!("client.too_many_requests_try_again_shortly")
        } else {
            crate::i18n::error(error)
        }
    }

    fn invalidates_online_preparation(command: &Command) -> bool {
        match command {
            Command::Load { .. }
            | Command::TogglePlay
            | Command::SetPlaying(_)
            | Command::PlayLibrary { .. }
            | Command::PlayQueue(_)
            | Command::Next
            | Command::Previous
            | Command::Seek(_)
            | Command::ClearQueue
            | Command::RemoveQueue(_)
            | Command::MoveQueue { .. }
            | Command::EnqueueMedia(_)
            | Command::EnqueueNextMedia(_) => true,
            Command::PreparedOnline { .. }
            | Command::Volume(_)
            | Command::CycleRepeat
            | Command::ToggleShuffle
            | Command::Repeat(_)
            | Command::Shuffle(_)
            | Command::Refresh
            | Command::Library => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use sumi_app::application::{AppOptions, AppRuntime, jobs::Jobs};

    #[test]
    fn shutdown_discards_a_ticket_reply_already_in_flight() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-command-reply-shutdown-{}",
            rand::random::<u64>()
        ));
        let (mut owner, services) =
            AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let client = crate::client::Client::new(services.clone()).unwrap();
        let workers = crate::workers::Workers::default();
        let state = Arc::new(Mutex::new(Playback::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let sender = CommandSender::start(
            &workers,
            CommandInputs {
                app: services,
                state: state.clone(),
                reader: client.reads.clone(),
                next_track: client.commands.next_track.clone(),
                online_generation: Arc::new(AtomicU64::new(0)),
                stop,
                feedback: client.feedback.clone(),
            },
        )
        .unwrap();

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let jobs = Jobs::new(runtime.handle().clone(), 1);
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let ticket = jobs
            .spawn(async move {
                let _ = wait.await;
                Ok::<(), AppError>(())
            })
            .unwrap();
        let (reply_started, reply_started_rx) = mpsc::channel();
        let work = Box::new(move || {
            let _ = reply_started.send(());
            ticket.blocking_result().map(|_| None)
        });
        let permit = sender.reserve_reply().unwrap();
        assert!(
            sender
                .replies
                .try_send(Message::Reply {
                    scope: crate::model::ReplyScope::Snapshot,
                    work,
                    _permit: permit,
                })
                .is_ok()
        );

        reply_started_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        workers.request_shutdown();
        client.request_shutdown();
        owner.request_shutdown();
        release.send(()).unwrap();
        jobs.close();
        runtime.block_on(jobs.drain()).unwrap();
        workers.join().unwrap();

        assert_eq!(state.lock().unwrap().revision, 0);

        client.shutdown().unwrap();
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

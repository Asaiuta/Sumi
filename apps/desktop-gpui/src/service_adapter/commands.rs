//! Submit mutations directly to sumi-application and serialize their terminal replies.
use super::{AppServices, Command, next, online, reads};
use anyhow::{Context, Result};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    mpsc::{self, SyncSender},
};
use sumi_application::application::{AppError, jobs::Ticket, queue::QueueSource};

const MAX_PENDING_REPLIES: usize = 33;

type ReplyWork = Box<dyn FnOnce() -> Result<(), AppError> + Send + 'static>;

pub(super) struct CommandInputs {
    pub(super) app: AppServices,
    pub(super) reader: reads::ReadService,
    pub(super) next_track: next::Next,
    pub(super) online_generation: Arc<AtomicU64>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) feedback: crate::feedback::Inbox,
}

enum Message {
    Reply {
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
            reader,
            next_track,
            online_generation,
            stop,
            feedback,
        } = inputs;
        let (replies, receiver) = mpsc::sync_channel(MAX_PENDING_REPLIES);
        let pending_replies = Arc::new(AtomicUsize::new(0));
        let worker_reader = reader.clone();
        let worker_stop = stop.clone();
        let worker_feedback = feedback.clone();
        workers
            .spawn("sumi-command-replies", move || {
                while let Ok(message) = receiver.recv() {
                    match message {
                        Message::Stop => break,
                        Message::Reply { work, .. } if worker_stop.load(Ordering::Acquire) => {
                            drop(work);
                            break;
                        }
                        Message::Reply { work, .. } => {
                            let result = work();
                            if worker_stop.load(Ordering::Acquire) {
                                break;
                            }
                            match result {
                                Ok(()) => worker_reader.refresh(),
                                Err(error) => {
                                    worker_feedback.report(Self::error_message(&error));
                                }
                            }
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
        let _admission = self
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stop.load(Ordering::Acquire) {
            if let Command::SeekRequest { request, .. } = command {
                self.reader.seek_completed(request, false);
            }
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
            Command::Next => self
                .next_track
                .submit(&self.app, self.online_generation.load(Ordering::Acquire))
                .map_err(|error| AppError::Failed(error.to_string())),
            Command::Load { path, source_key } => self.submit_reply(
                move |app| {
                    app.playback()
                        .load(sumi_application::application::playback::LoadTrack {
                            path,
                            source_key,
                            autoplay: true,
                        })
                },
                |result| result.map(|_| ()),
            ),
            Command::TogglePlay => self.submit_reply(
                |app| app.playback().toggle_play(),
                |result| result.map(|_| ()),
            ),
            Command::SetPlaying(playing) => self.submit_reply(
                move |app| {
                    if playing {
                        app.playback().play()
                    } else {
                        app.playback().pause()
                    }
                },
                |result| result.map(|_| ()),
            ),
            Command::Seek(position) => self.submit_reply(
                move |app| app.playback().seek(position),
                |result| result.map(|_| ()),
            ),
            Command::SeekRequest { position, request } => {
                let reader = self.reader.clone();
                let result = self.submit_reply(
                    move |app| app.playback().seek(position),
                    move |result| {
                        reader.seek_completed(request, result.is_ok());
                        result.map(|_| ())
                    },
                );
                if result.is_err() {
                    self.reader.seek_completed(request, false);
                }
                result
            }
            Command::Volume(volume) => {
                if !volume.is_finite() || !(0. ..=1.).contains(&volume) {
                    Err(AppError::InvalidInput("Invalid volume".into()))
                } else {
                    self.submit_reply(
                        move |app| {
                            app.settings().commit(
                                sumi_application::config::EngineSettingsUpdate {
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
                            Ok(())
                        },
                    )
                }
            }
            Command::Repeat(mode) => self.submit_reply(
                move |app| app.playback().repeat(mode),
                |result| result.map(|_| ()),
            ),
            Command::Shuffle(mode) => self.submit_reply(
                move |app| app.playback().shuffle(mode),
                |result| result.map(|_| ()),
            ),
            Command::CycleRepeat => self.submit_reply(
                |app| app.playback().cycle_repeat(),
                |result| result.map(|_| ()),
            ),
            Command::ToggleShuffle => self.submit_reply(
                |app| app.playback().toggle_shuffle(),
                |result| result.map(|_| ()),
            ),
            Command::EnqueueMedia(ids) => self.submit_reply(
                move |app| app.queue().enqueue_media(ids),
                |result| result.map(|_| ()),
            ),
            Command::EnqueueNextMedia(ids) => self.submit_reply(
                move |app| app.queue().insert_media_next(ids),
                |result| result.map(|_| ()),
            ),
            Command::MoveQueue {
                entry_id,
                placement,
            } => self.submit_reply(
                move |app| app.queue().move_entry(entry_id, placement),
                |result| result.map(|_| ()),
            ),
            Command::Previous => {
                self.submit_reply(|app| app.queue().previous(), |result| result.map(|_| ()))
            }
            Command::PlayQueue(entry) => self.submit_reply(
                move |app| app.queue().play(Some(entry), None),
                |result| result.map(|_| ()),
            ),
            Command::RemoveQueue(entry) => self.submit_reply(
                move |app| app.queue().remove(entry),
                |result| result.map(|_| ()),
            ),
            Command::ClearQueue => {
                self.submit_reply(|app| app.queue().clear(), |result| result.map(|_| ()))
            }
            Command::PlayLibrary { ids, start } => self.submit_reply(
                move |app| app.queue().replace_from_media(ids, Some(start)),
                |result| result.map(|_| ()),
            ),
            Command::PlayMediaNow(id) => self.submit_reply(
                move |app| app.queue().play_media_now(id),
                |result| result.map(|_| ()),
            ),
            Command::PlaySourceNow(source) => self.submit_reply(
                move |app| app.queue().play_source_now(source),
                |result| result.map(|_| ()),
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
                                move |app| app.queue().enqueue(sources),
                                |result| result.map(|_| ()),
                            )
                        } else {
                            self.submit_reply(
                                move |app| app.queue().replace_and_play(sources, start),
                                |result| result.map(|_| ()),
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
        let _admission = self
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self.online_preparation_current(intent.generation) {
            return;
        }

        let generation = intent.generation;
        let failed_source = intent.failed_source.clone();
        let retry_path = path.clone();
        let current = self.clone();
        let result = self.submit_reply(
            move |app| {
                app.playback()
                    .load(sumi_application::application::playback::LoadTrack {
                        path,
                        source_key: None,
                        autoplay: true,
                    })
            },
            move |result| match result {
                Ok(_snapshot) => Ok(()),
                Err(_) if !current.online_preparation_current(generation) => Ok(()),
                Err(_) if failed_source.is_none() => {
                    retry.request(online::Intent {
                        failed_source: Some(retry_path),
                        ..intent
                    });
                    Ok(())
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
        let _admission = self
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.online_generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn online_preparation_current(&self, generation: u64) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self.online_generation.load(Ordering::Acquire) == generation
    }

    fn submit_reply<T: Send + 'static>(
        &self,
        start: impl FnOnce(&AppServices) -> Result<Ticket<T>, AppError>,
        finish: impl FnOnce(Result<T, AppError>) -> Result<(), AppError> + Send + 'static,
    ) -> Result<(), AppError> {
        let permit = self.reserve_reply()?;
        let ticket = start(&self.app)?;
        let work = Box::new(move || finish(ticket.blocking_result()));
        self.replies
            .try_send(Message::Reply {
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
            | Command::PlayMediaNow(_)
            | Command::PlaySourceNow(_)
            | Command::PlayQueue(_)
            | Command::Next
            | Command::Previous
            | Command::Seek(_)
            | Command::SeekRequest { .. }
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
    use sumi_application::application::{AppOptions, AppRuntime, jobs::Jobs};

    #[test]
    fn shutdown_discards_a_ticket_reply_already_in_flight() {
        let directory = std::env::temp_dir().join(format!(
            "sumi-command-reply-shutdown-{}",
            rand::random::<u64>()
        ));
        let (mut owner, services) =
            AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let client = crate::service_adapter::Client::new(services.clone()).unwrap();
        let workers = crate::workers::Workers::default();
        let stop = Arc::new(AtomicBool::new(false));
        let sender = CommandSender::start(
            &workers,
            CommandInputs {
                app: services,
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
            ticket.blocking_result().map(|_| ())
        });
        let permit = sender.reserve_reply().unwrap();
        assert!(
            sender
                .replies
                .try_send(Message::Reply {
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

        assert_eq!(client.state.snapshot().playback.seek_revision, 0);

        client.shutdown().unwrap();
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

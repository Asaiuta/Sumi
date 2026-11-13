//! Ordered native command delivery. Provider resolution and preload waiting
//! have separate bounded workers so transport controls remain responsive.
use super::*;

pub(super) struct CommandWorker {
    pub app: AppServices,
    pub state: Arc<Mutex<Playback>>,
    pub reader: reads::ReadService,
    pub resolve_retry: online::OnlineResolver,
    pub next_track: next::Next,
    pub preparation_generation: Arc<AtomicU64>,
    pub cancelled: Arc<AtomicBool>,
}
impl CommandWorker {
    pub fn run(self, rx: mpsc::Receiver<Command>) {
        let Self {
            app,
            state,
            reader,
            resolve_retry,
            next_track,
            preparation_generation,
            cancelled,
        } = self;
        while let Ok(command) = rx.recv() {
            if cancelled.load(Ordering::Acquire) {
                break;
            }
            let queue_changed = !matches!(
                command,
                Command::Play
                    | Command::Pause
                    | Command::Seek(_)
                    | Command::Volume(_)
                    | Command::Repeat(_)
                    | Command::Shuffle(_)
            );
            let stamp = state.lock().expect("playback state poisoned").stamp();
            let scope = match command {
                Command::Volume(_) => crate::model::ReplyScope::Volume,
                Command::Repeat(_) => crate::model::ReplyScope::Repeat,
                Command::Shuffle(_) => crate::model::ReplyScope::Shuffle,
                _ => crate::model::ReplyScope::Snapshot,
            };
            let result = (|| -> Result<()> {
                use lyne_app::{
                    application::{playback::LoadTrack, queue::QueueSource},
                    player::{RepeatMode, ShuffleMode},
                };
                let value = match command {
                    Command::PreparedOnline {
                        generation,
                        paths,
                        start,
                        append,
                    } => {
                        if preparation_generation.load(Ordering::Acquire) != generation {
                            return Ok(());
                        }
                        let first = paths
                            .get(start)
                            .context("Prepared start track is missing")?
                            .clone();
                        let sources = paths
                            .into_iter()
                            .map(|path| QueueSource {
                                path,
                                source_key: None,
                            })
                            .collect();
                        if append {
                            app.queue().enqueue(sources)?.blocking_result()?;
                            None
                        } else {
                            app.queue().replace(sources)?.blocking_result()?;
                            if preparation_generation.load(Ordering::Acquire) != generation {
                                return Ok(());
                            }
                            Some(app.queue().play(None, Some(first))?.blocking_result()?)
                        }
                    }
                    Command::Load { path, source_key } => Some(
                        app.playback()
                            .load(LoadTrack {
                                path,
                                source_key,
                                autoplay: true,
                            })?
                            .blocking_result()?,
                    ),
                    Command::Play => Some(app.playback().play()?.blocking_result()?),
                    Command::ResolvedOnline { intent, result } => {
                        if preparation_generation.load(Ordering::Acquire) != intent.generation {
                            return Ok(());
                        }
                        let path = result.map_err(anyhow::Error::msg)?;
                        match app
                            .playback()
                            .load(LoadTrack {
                                path: path.clone(),
                                source_key: None,
                                autoplay: true,
                            })
                            .and_then(|ticket| ticket.blocking_result())
                        {
                            Ok(value) => Some(value),
                            Err(_)
                                if preparation_generation.load(Ordering::Acquire)
                                    != intent.generation =>
                            {
                                return Ok(());
                            }
                            Err(_) if intent.failed_source.is_none() => {
                                resolve_retry.request(online::Intent {
                                    failed_source: Some(path),
                                    ..intent
                                });
                                return Ok(());
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    Command::Pause => Some(app.playback().pause()?.blocking_result()?),
                    Command::Seek(position) => {
                        Some(app.playback().seek(position)?.blocking_result()?)
                    }
                    Command::Volume(volume) => {
                        ensure!(
                            volume.is_finite() && (0. ..=1.).contains(&volume),
                            "Invalid volume"
                        );
                        app.settings()
                            .commit(
                                lyne_app::settings::PersistentSettingsUpdate {
                                    volume: Some(volume as f32),
                                    ..Default::default()
                                },
                                None,
                                None,
                            )?
                            .blocking_result()?
                            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                        Some(app.playback().snapshot()?.blocking_result()?)
                    }
                    Command::Repeat(mode) => Some(
                        app.playback()
                            .repeat(match mode.as_str() {
                                "all" => RepeatMode::All,
                                "one" => RepeatMode::One,
                                _ => RepeatMode::Off,
                            })?
                            .blocking_result()?,
                    ),
                    Command::Shuffle(mode) => Some(
                        app.playback()
                            .shuffle(match mode.as_str() {
                                "on" => ShuffleMode::On,
                                "heartbeat" => ShuffleMode::Heartbeat,
                                _ => ShuffleMode::Off,
                            })?
                            .blocking_result()?,
                    ),
                    Command::EnqueueMedia(ids) => {
                        app.queue().enqueue_media(ids)?.blocking_result()?;
                        None
                    }
                    Command::Next => {
                        next_track.submit(
                            &app,
                            state.lock().expect("playback state poisoned").stamp(),
                            preparation_generation.load(Ordering::Acquire),
                        )?;
                        None
                    }
                    Command::Previous => Some(app.queue().previous()?.blocking_result()?),
                    Command::PlayQueue(entry) => Some(
                        app.queue()
                            .play(Some(entry as i64), None)?
                            .blocking_result()?,
                    ),
                    Command::RemoveQueue(entry) => {
                        app.queue().remove(entry as i64)?.blocking_result()?;
                        None
                    }
                    Command::ClearQueue => {
                        app.queue().clear()?.blocking_result()?;
                        None
                    }
                    Command::PlayLibrary { ids, start } => Some(
                        app.queue()
                            .replace_from_media(ids, Some(start))?
                            .blocking_result()?
                            .state,
                    ),

                    Command::Refresh
                    | Command::Library
                    | Command::Filter(_)
                    | Command::PlayOnline(_) => unreachable!("intent routed before command lane"),
                };
                if let Ok(mut p) = state.lock() {
                    if let Some(value) = value {
                        p.apply_snapshot_reply(&value, &stamp, scope, Instant::now());
                    }
                    p.error = None;
                    p.revision += 1;
                }
                Ok(())
            })();
            if let Err(error) = result
                && let Ok(mut p) = state.lock()
            {
                p.error = Some(error.to_string());
                p.revision += 1;
            }
            reader.playback_changed();
            if queue_changed {
                reader.queue();
            }
        }
    }
}

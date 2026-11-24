//! One running URL resolution and one replaceable intent, independent of transport.
use super::*;

#[derive(Clone)]
pub struct Intent {
    pub generation: u64,
    pub song: sumi_app::TrackId,
    pub failed_source: Option<String>,
}

#[derive(Clone)]
pub(super) struct OnlineResolver {
    pending: Arc<Mutex<Option<Intent>>>,
    wake: SyncSender<()>,
}

impl OnlineResolver {
    pub fn start(
        app: AppServices,
        workers: &crate::workers::Workers,
        commands: SyncSender<Command>,
        generation: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
        playback: Arc<Mutex<Playback>>,
        updates: crate::updates::Updates,
    ) -> Result<Self> {
        let pending = Arc::new(Mutex::new(None::<Intent>));
        let work = pending.clone();
        let (wake, receiver) = mpsc::sync_channel(1);
        let close_wake = wake.clone();
        let close_stop = stop.clone();
        workers.on_shutdown(move || {
            close_stop.store(true, Ordering::Release);
            let _ = close_wake.try_send(());
        });
        workers
            .spawn("sumi-online-resolve", move || {
                while receiver.recv().is_ok() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(intent) = work.lock().ok().and_then(|mut p| p.take()) else {
                        continue;
                    };
                    if generation.load(Ordering::Acquire) != intent.generation {
                        continue;
                    }
                    let result =
                        futures_lite::future::block_on(crate::online_playback::resolve_track(
                            &app,
                            intent.song,
                            intent.failed_source.as_deref(),
                        ))
                        .map_err(|error| crate::i18n::error(&error));
                    if stop.load(Ordering::Acquire)
                        || generation.load(Ordering::Acquire) != intent.generation
                    {
                        continue;
                    }
                    let intent_generation = intent.generation;
                    if commands
                        .try_send(Command::ResolvedOnline { intent, result })
                        .is_err()
                        && let Ok(mut state) = playback.lock()
                        && generation.load(Ordering::Acquire) == intent_generation
                    {
                        state.error =
                            Some(crate::tm!("client.too_many_requests_try_again_shortly"));
                        state.revision += 1;
                        updates.publish(crate::updates::PLAYBACK);
                    }
                }
            })
            .context("Start online resolution worker")?;
        Ok(Self { pending, wake })
    }

    pub fn request(&self, intent: Intent) {
        if let Ok(mut pending) = self.pending.lock() {
            // A failed old load cannot overwrite a newer user request.
            if pending
                .as_ref()
                .is_none_or(|p| p.generation <= intent.generation)
            {
                *pending = Some(intent);
            }
        }
        let _ = self.wake.try_send(());
    }

    pub fn wake_shutdown(&self) {
        let _ = self.wake.try_send(());
    }
}

//! Resolve one online track at a time and retain only the latest pending intent.
use super::{AppServices, commands::CommandSender};
use anyhow::{Context, Result};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, SyncSender},
};

#[derive(Clone)]
pub struct Intent {
    pub generation: u64,
    pub song: sumi_application::TrackId,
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
        commands: CommandSender,
        online_generation: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let pending = Arc::new(Mutex::new(None::<Intent>));
        let work = pending.clone();
        let (wake, receiver) = mpsc::sync_channel(1);
        let resolver = Self {
            pending: pending.clone(),
            wake: wake.clone(),
        };
        let retry = resolver.clone();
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
                    let Some(intent) = work.lock().ok().and_then(|mut pending| pending.take())
                    else {
                        continue;
                    };
                    if online_generation.load(Ordering::Acquire) != intent.generation {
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
                        || online_generation.load(Ordering::Acquire) != intent.generation
                    {
                        continue;
                    }
                    match result {
                        Ok(path) => commands.submit_online_load(intent, path, retry.clone()),
                        Err(error) => commands.report_message(error),
                    }
                }
            })
            .context("Start online resolution worker")?;
        Ok(resolver)
    }

    pub fn request(&self, intent: Intent) {
        if let Ok(mut pending) = self.pending.lock()
            && pending
                .as_ref()
                .is_none_or(|current| current.generation <= intent.generation)
        {
            *pending = Some(intent);
        }
        let _ = self.wake.try_send(());
    }
}

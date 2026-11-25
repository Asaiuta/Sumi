//! Manual preload waiting must not occupy the playback reply worker.
use super::*;
use sumi_app::application::{jobs::Ticket, queue::QueueStart};
struct Pending {
    ticket: Ticket<QueueStart>,
    stamp: crate::model::StateStamp,
    generation: u64,
}
#[derive(Clone)]
pub(super) struct Next {
    sender: SyncSender<Option<Pending>>,
    busy: Arc<AtomicBool>,
}
impl Next {
    pub fn start(
        workers: &crate::workers::Workers,
        state: Arc<Mutex<Playback>>,
        reads: reads::ReadService,
        online_generation: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
        feedback: crate::feedback::Inbox,
    ) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Option<Pending>>(1);
        let busy = Arc::new(AtomicBool::new(false));
        let occupied = busy.clone();
        let close = sender.clone();
        let closing = stop.clone();
        workers.on_shutdown(move || {
            closing.store(true, Ordering::Release);
            let _ = close.try_send(None);
        });
        workers.spawn("sumi-next-track", move || {
            while let Ok(Some(pending)) = receiver.recv() {
                let result = pending.ticket.blocking_result();
                occupied.store(false, Ordering::Release);
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if online_generation.load(Ordering::Acquire) == pending.generation {
                    if let Ok(mut p) = state.lock() {
                        match result {
                            Ok(value) => {
                                p.apply_snapshot_reply(
                                    &value.snapshot,
                                    &pending.stamp,
                                    crate::model::ReplyScope::Snapshot,
                                    Instant::now(),
                                );
                            }
                            Err(error) => {
                                feedback.report(crate::i18n::error(&error));
                            }
                        }
                    }
                    reads.playback_changed();
                }
            }
        })?;
        Ok(Self { sender, busy })
    }
    pub fn submit(
        &self,
        app: &AppServices,
        stamp: crate::model::StateStamp,
        generation: u64,
    ) -> Result<()> {
        self.submit_with(|| app.queue().next(), stamp, generation)
    }
    fn submit_with(
        &self,
        prepare: impl FnOnce() -> std::result::Result<Ticket<QueueStart>, AppError>,
        stamp: crate::model::StateStamp,
        generation: u64,
    ) -> Result<()> {
        ensure!(
            !self.busy.swap(true, Ordering::AcqRel),
            crate::tr!("client.the_next_track_is_still_being_prepared")
        );
        let ticket = match prepare() {
            Ok(ticket) => ticket,
            Err(error) => {
                self.busy.store(false, Ordering::Release);
                return Err(error.into());
            }
        };
        if self
            .sender
            .try_send(Some(Pending {
                ticket,
                stamp,
                generation,
            }))
            .is_err()
        {
            self.busy.store(false, Ordering::Release);
            anyhow::bail!(crate::tm!("client.the_next_track_service_has_closed"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use sumi_app::application::{AppOptions, AppRuntime, jobs::Jobs};

    #[test]
    fn held_next_is_bounded_and_does_not_block_transport_or_shutdown() {
        let directory =
            std::env::temp_dir().join(format!("sumi-next-lane-{}", rand::random::<u64>()));
        let (mut owner, services) =
            AppRuntime::start(AppOptions::in_directory(&directory)).unwrap();
        let client = Client::new(services.clone()).unwrap();
        let workers = crate::workers::Workers::default();
        let stop = Arc::new(AtomicBool::new(false));
        let next = Next::start(
            &workers,
            client.playback.clone(),
            client.reads.clone(),
            Arc::new(AtomicU64::new(0)),
            stop,
            client.feedback.clone(),
        )
        .unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let jobs = Jobs::new(runtime.handle().clone(), 1);
        let (entered, observed) = mpsc::channel();
        let (_release, wait) = tokio::sync::oneshot::channel::<()>();
        let held = jobs
            .spawn(async move {
                entered.send(()).unwrap();
                let _ = wait.await;
                Err(AppError::Cancelled)
            })
            .unwrap();
        next.submit_with(|| Ok(held), client.playback.lock().unwrap().stamp(), 0)
            .unwrap();
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            next.submit_with(
                || panic!("busy next must reject before admission"),
                client.playback.lock().unwrap().stamp(),
                0
            )
            .is_err()
        );

        // Exercise the actual client transport lane without requiring output
        // hardware or faking a Playing engine in this unloaded fixture.
        let updates = client.updates.subscribe(crate::updates::PLAYBACK);
        client.send(Command::CycleRepeat);
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    updates.recv().await.unwrap();
                    if services
                        .playback()
                        .snapshot()
                        .unwrap()
                        .result()
                        .await
                        .unwrap()
                        .repeat_mode
                        == sumi_app::player::RepeatMode::All
                    {
                        break;
                    }
                }
            })
            .await
            .unwrap();
        });
        assert!(
            next.busy.load(Ordering::Acquire),
            "next is still held while a client transport command completes"
        );
        // Closing must wake both an idle lane and an accepted held completion.
        workers.request_shutdown();
        jobs.close();
        runtime.block_on(jobs.drain()).unwrap();
        workers.join().unwrap();
        owner.request_shutdown();
        client.shutdown().unwrap();
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

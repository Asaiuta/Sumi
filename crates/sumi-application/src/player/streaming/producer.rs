//! Persistent streaming producer lifecycle and latest-wins control.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle, Thread};
use std::time::Duration;

use crate::decoder::DecodeCancelToken;
use crossbeam::channel::{RecvTimeoutError, Sender, TrySendError, bounded};
use parking_lot::Mutex;

#[cfg(test)]
use super::memory::DecodedMemoryOwner;
use super::pcm_window::{
    PcmWindowAccessError, PublishedSlot, writer::OwnedWriteSlot, writer::PcmWindowWriter,
};

const PRODUCER_LIMIT: usize = 8;

#[derive(Clone, Default)]
pub(crate) struct ProducerAdmission {
    occupied: Arc<AtomicUsize>,
}

impl ProducerAdmission {
    pub(crate) fn try_acquire(&self) -> std::io::Result<ProducerSlot> {
        self.occupied
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < PRODUCER_LIMIT).then_some(count + 1)
            })
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "Streaming producer capacity exhausted",
                )
            })?;
        Ok(ProducerSlot(self.clone()))
    }
}

/// One slot covers setup, installed sessions and retirement until joined.
pub(crate) struct ProducerSlot(ProducerAdmission);

impl Drop for ProducerSlot {
    fn drop(&mut self) {
        self.0.occupied.fetch_sub(1, Ordering::Release);
    }
}

struct ProducerJoin {
    thread: JoinHandle<()>,
    _slot: ProducerSlot,
}

impl ProducerJoin {
    fn join(self) {
        if self.thread.join().is_err() {
            log::error!("Streaming producer panicked");
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct WindowPublishProgress {
    pub consumed_samples: usize,
    pub published_slots: u64,
    pub produced_end_frame: u64,
}

#[derive(Debug)]
pub(crate) struct WindowPublishError {
    pub progress: WindowPublishProgress,
    pub source: PcmWindowAccessError,
}

/// Producer-owned final-storage publisher. It keeps an owned Writing claim
/// across decoder calls, so packet tails do not require a staging Vec.
pub(crate) struct WindowSlotPublisher {
    writer: PcmWindowWriter,
    epoch: u64,
    origin_frame: u64,
    next_sequence: u64,
    reclaim_before_sequence: u64,
    current: Option<OwnedWriteSlot>,
    produced_end_frame: u64,
}

impl WindowSlotPublisher {
    pub(crate) fn new(writer: PcmWindowWriter, epoch: u64, origin_frame: u64) -> Self {
        Self {
            writer,
            epoch,
            origin_frame,
            next_sequence: 0,
            reclaim_before_sequence: 0,
            current: None,
            produced_end_frame: origin_frame,
        }
    }

    pub(crate) fn set_reclaim_before_sequence(&mut self, sequence: u64) {
        self.reclaim_before_sequence = sequence;
    }

    pub(crate) fn geometry(&self) -> super::pcm_window::geometry::PcmWindowGeometry {
        self.writer.geometry()
    }

    pub(crate) fn reset_epoch(
        &mut self,
        epoch: u64,
        origin_frame: u64,
    ) -> Result<(), PcmWindowAccessError> {
        self.current.take();
        self.writer.try_reset_epoch(epoch, origin_frame)?;
        self.epoch = epoch;
        self.origin_frame = origin_frame;
        self.next_sequence = 0;
        self.reclaim_before_sequence = 0;
        self.produced_end_frame = origin_frame;
        Ok(())
    }

    pub(crate) fn append_borrowed(
        &mut self,
        samples: &[f64],
    ) -> Result<WindowPublishProgress, WindowPublishError> {
        let channels = self.writer.geometry().channels();
        if !samples.len().is_multiple_of(channels) {
            return Err(WindowPublishError {
                progress: self.progress(0, 0),
                source: PcmWindowAccessError::IncompleteFrame {
                    samples: samples.len(),
                    channels,
                },
            });
        }

        let mut consumed_samples = 0;
        let mut published_slots = 0;
        while consumed_samples < samples.len() {
            if self.current.is_none() {
                match self.writer.try_claim_owned(
                    self.epoch,
                    self.next_sequence,
                    self.reclaim_before_sequence,
                ) {
                    Ok(slot) => self.current = Some(slot),
                    Err(source) => {
                        return Err(WindowPublishError {
                            progress: self.progress(consumed_samples, published_slots),
                            source,
                        });
                    }
                }
            }

            let Some(slot) = self.current.as_mut() else {
                continue;
            };
            let copy_samples = slot
                .remaining_samples()
                .min(samples.len() - consumed_samples);
            if let Err(source) =
                slot.append_interleaved(&samples[consumed_samples..consumed_samples + copy_samples])
            {
                return Err(WindowPublishError {
                    progress: self.progress(consumed_samples, published_slots),
                    source,
                });
            }
            consumed_samples += copy_samples;

            if slot.remaining_samples() == 0 {
                let published = self
                    .publish_current()
                    .map_err(|source| WindowPublishError {
                        progress: self.progress(consumed_samples, published_slots),
                        source,
                    })?;
                published_slots += 1;
                self.update_produced_end(published);
            }
        }

        Ok(self.progress(consumed_samples, published_slots))
    }

    pub(crate) fn finish_partial(&mut self) -> Result<WindowPublishProgress, WindowPublishError> {
        let Some(_) = self.current else {
            return Ok(self.progress(0, 0));
        };
        let published = self
            .publish_current()
            .map_err(|source| WindowPublishError {
                progress: self.progress(0, 0),
                source,
            })?;
        self.update_produced_end(published);
        Ok(self.progress(0, 1))
    }

    fn publish_current(&mut self) -> Result<PublishedSlot, PcmWindowAccessError> {
        let slot = self
            .current
            .take()
            .ok_or(PcmWindowAccessError::EmptyPublication)?;
        let published = slot.publish()?;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        Ok(published)
    }

    fn update_produced_end(&mut self, published: PublishedSlot) {
        let slot_frames = self.writer.geometry().slot_frames() as u64;
        self.produced_end_frame = self
            .origin_frame
            .saturating_add(published.sequence.saturating_mul(slot_frames))
            .saturating_add(published.valid_frames as u64);
    }

    fn progress(&self, consumed_samples: usize, published_slots: u64) -> WindowPublishProgress {
        WindowPublishProgress {
            consumed_samples,
            published_slots,
            produced_end_frame: self.produced_end_frame,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum ProducerCommandKind {
    Wake = 0,
    SourceSeek = 1,
}

impl ProducerCommandKind {
    fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::SourceSeek,
            _ => Self::Wake,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProducerCommand {
    pub serial: u64,
    pub generation: u64,
    pub target_frame: u64,
    pub kind: ProducerCommandKind,
}

#[repr(C, align(64))]
struct ProducerCommandMailbox {
    generation: AtomicU64,
    target_frame: AtomicU64,
    kind: AtomicU8,
    serial: AtomicU64,
}

struct ProducerControl {
    mailbox: ProducerCommandMailbox,
    applied_source_seek_serial: AtomicU64,
    cancel: DecodeCancelToken,
    worker_thread: std::sync::OnceLock<Thread>,
    /// Serialises the command owner and the worker over the RT view's identity
    /// and seek-request slots, so each has one writer at a time and an
    /// activation cannot interleave with a newer command. Never taken by a
    /// callback.
    seek_publication: Mutex<()>,
    /// Latest geometry replacement, applied at a source-seek epoch boundary.
    pending_window: Mutex<Option<super::pcm_window::PcmWindowParts>>,
    /// Runs on the worker after its last command/cancel check, immediately
    /// before it activates an applied source seek.
    #[cfg(test)]
    before_source_seek_activation: Mutex<Option<Box<dyn FnMut() + Send>>>,
}

impl ProducerControl {
    fn new(cancel: DecodeCancelToken) -> Self {
        Self {
            mailbox: ProducerCommandMailbox {
                generation: AtomicU64::new(0),
                target_frame: AtomicU64::new(0),
                kind: AtomicU8::new(ProducerCommandKind::Wake as u8),
                serial: AtomicU64::new(0),
            },
            applied_source_seek_serial: AtomicU64::new(0),
            cancel,
            worker_thread: std::sync::OnceLock::new(),
            seek_publication: Mutex::new(()),
            pending_window: Mutex::new(None),
            #[cfg(test)]
            before_source_seek_activation: Mutex::new(None),
        }
    }

    fn bind_current_thread(&self) {
        let _ = self.worker_thread.set(thread::current());
    }

    fn publish(&self, generation: u64, target_frame: u64, kind: ProducerCommandKind) -> u64 {
        // The command owner is the sole publisher. Odd serials mark an
        // in-flight write, so readers never combine two command payloads.
        self.mailbox.serial.fetch_add(1, Ordering::AcqRel);
        self.mailbox.generation.store(generation, Ordering::Relaxed);
        self.mailbox
            .target_frame
            .store(target_frame, Ordering::Relaxed);
        self.mailbox.kind.store(kind as u8, Ordering::Relaxed);
        let serial = self
            .mailbox
            .serial
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.unpark();
        serial
    }

    fn latest_after(&self, consumed_serial: u64) -> Option<ProducerCommand> {
        let serial = self.mailbox.serial.load(Ordering::Acquire);
        if serial == 0 || serial == consumed_serial || serial & 1 != 0 {
            return None;
        }
        let command = ProducerCommand {
            serial,
            generation: self.mailbox.generation.load(Ordering::Relaxed),
            target_frame: self.mailbox.target_frame.load(Ordering::Relaxed),
            kind: ProducerCommandKind::from_raw(self.mailbox.kind.load(Ordering::Relaxed)),
        };
        (self.mailbox.serial.load(Ordering::Acquire) == serial).then_some(command)
    }

    fn cancel(&self) {
        self.cancel.cancel();
        self.unpark();
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn unpark(&self) {
        if let Some(worker) = self.worker_thread.get() {
            worker.unpark();
        }
    }
}

/// Producer-thread view of the control plane.
pub(crate) struct ProducerWorkerControl {
    control: Arc<ProducerControl>,
    consumed_serial: u64,
}

impl ProducerWorkerControl {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.control.is_cancelled()
    }

    /// Observe the latest command once. A raced publication is deferred to the
    /// next producer phase boundary rather than returning mixed payload fields.
    pub(crate) fn take_latest(&mut self) -> Option<ProducerCommand> {
        let command = self.control.latest_after(self.consumed_serial)?;
        self.consumed_serial = command.serial;
        Some(command)
    }

    pub(crate) fn lock_seek_publication(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.control.seek_publication.lock()
    }

    /// Under `lock_seek_publication`: a command newer than the one this worker
    /// applied is waiting, or the session is being retired.
    pub(crate) fn is_superseded(&self) -> bool {
        self.is_cancelled() || self.control.latest_after(self.consumed_serial).is_some()
    }

    pub(crate) fn park_timeout(&self, timeout: Duration) {
        if !self.is_cancelled() {
            thread::park_timeout(timeout);
        }
    }

    pub(crate) fn park(&self) {
        if !self.is_cancelled() {
            thread::park();
        }
    }

    /// Caller holds seek_publication and has rechecked supersession.
    pub(crate) fn take_pending_window(&self) -> Option<super::pcm_window::PcmWindowParts> {
        self.control.pending_window.lock().take()
    }

    pub(crate) fn publish_source_seek_applied(&self, serial: u64) {
        self.control
            .applied_source_seek_serial
            .store(serial, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn before_source_seek_activation(&self) {
        if let Some(hook) = self.control.before_source_seek_activation.lock().as_mut() {
            hook();
        }
    }
}

pub(crate) struct PersistentProducerHandle {
    generation: u64,
    control: Arc<ProducerControl>,
    join: Option<ProducerJoin>,
}

impl PersistentProducerHandle {
    pub(crate) fn spawn(
        generation: u64,
        slot: ProducerSlot,
        cancel: DecodeCancelToken,
        worker: impl FnOnce(ProducerWorkerControl) + Send + 'static,
    ) -> std::io::Result<Self> {
        let control = Arc::new(ProducerControl::new(cancel));
        let worker_control = Arc::clone(&control);
        let join = thread::Builder::new()
            .name(format!("sumi-stream-producer-{generation}"))
            .spawn(move || {
                worker_control.bind_current_thread();
                worker(ProducerWorkerControl {
                    control: worker_control,
                    consumed_serial: 0,
                });
            })?;
        Ok(Self {
            generation,
            control,
            join: Some(ProducerJoin {
                thread: join,
                _slot: slot,
            }),
        })
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Caller holds seek_publication; the next source seek consumes this window.
    pub(crate) fn replace_window_on_seek(&self, parts: super::pcm_window::PcmWindowParts) {
        *self.control.pending_window.lock() = Some(parts);
    }

    pub(crate) fn request_source_seek(&self, target_frame: u64) -> u64 {
        let serial = self.control.publish(
            self.generation,
            target_frame,
            ProducerCommandKind::SourceSeek,
        );
        log::debug!(
            "windowed src-seek: published serial={serial} gen={} target={target_frame}",
            self.generation
        );
        serial
    }

    /// Held by the command owner while it publishes a seek to the RT view or
    /// the mailbox.
    pub(crate) fn lock_seek_publication(&self) -> parking_lot::MutexGuard<'_, ()> {
        self.control.seek_publication.lock()
    }

    pub(crate) fn applied_source_seek_serial(&self) -> u64 {
        self.control
            .applied_source_seek_serial
            .load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) {
        self.control.cancel();
    }

    #[cfg(test)]
    pub(crate) fn set_before_source_seek_activation(&self, hook: impl FnMut() + Send + 'static) {
        *self.control.before_source_seek_activation.lock() = Some(Box::new(hook));
    }

    pub(crate) fn retire(mut self, reaper: &ProducerReaperHandle) -> Result<(), Self> {
        self.cancel();
        let Some(join) = self.join.take() else {
            return Ok(());
        };
        match reaper.try_submit(join) {
            Ok(()) => Ok(()),
            Err(join) => {
                self.join = Some(join);
                Err(self)
            }
        }
    }
}

impl Drop for PersistentProducerHandle {
    fn drop(&mut self) {
        self.control.cancel();
        // Handles are owned exclusively by non-realtime session/control code.
        // Normal retirement uses the reaper; failed installation and shutdown
        // must also join instead of silently detaching a live producer.
        if let Some(join) = self.join.take() {
            join.join();
        }
    }
}

#[derive(Clone)]
pub(crate) struct ProducerReaperHandle {
    sender: Arc<Mutex<Option<Sender<ProducerJoin>>>>,
    #[cfg(test)]
    submitted: Arc<AtomicU64>,
    #[cfg(test)]
    reaped: Arc<AtomicU64>,
}

impl ProducerReaperHandle {
    fn try_submit(&self, join: ProducerJoin) -> Result<(), ProducerJoin> {
        let sender = self.sender.lock();
        let Some(sender) = sender.as_ref() else {
            return Err(join);
        };
        match sender.try_send(join) {
            Ok(()) => {
                #[cfg(test)]
                self.submitted.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(TrySendError::Full(join) | TrySendError::Disconnected(join)) => Err(join),
        }
    }

    #[cfg(test)]
    pub(crate) fn submitted_count(&self) -> u64 {
        self.submitted.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn reaped_count(&self) -> u64 {
        self.reaped.load(Ordering::Acquire)
    }
}

pub(crate) struct ProducerReaper {
    admission: ProducerAdmission,
    handle: Option<ProducerReaperHandle>,
    worker: Option<JoinHandle<()>>,
}

impl ProducerReaper {
    pub(crate) fn new() -> std::io::Result<Self> {
        let (sender, receiver) = bounded::<ProducerJoin>(PRODUCER_LIMIT);
        #[cfg(test)]
        let submitted = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let reaped = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let worker_reaped = Arc::clone(&reaped);
        let worker = thread::Builder::new()
            .name("sumi-stream-producer-reaper".to_string())
            .spawn(move || {
                let mut retired: Vec<ProducerJoin> = Vec::with_capacity(PRODUCER_LIMIT);
                loop {
                    let result = if retired.is_empty() {
                        receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    } else {
                        receiver.recv_timeout(Duration::from_millis(10))
                    };
                    match result {
                        Ok(join) => retired.push(join),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    let mut index = 0;
                    while index < retired.len() {
                        if retired[index].thread.is_finished() {
                            retired.swap_remove(index).join();
                            #[cfg(test)]
                            worker_reaped.fetch_add(1, Ordering::Release);
                        } else {
                            index += 1;
                        }
                    }
                }
                for join in retired {
                    join.join();
                    #[cfg(test)]
                    worker_reaped.fetch_add(1, Ordering::Release);
                }
            })?;
        Ok(Self {
            admission: ProducerAdmission::default(),
            handle: Some(ProducerReaperHandle {
                sender: Arc::new(Mutex::new(Some(sender))),
                #[cfg(test)]
                submitted,
                #[cfg(test)]
                reaped,
            }),
            worker: Some(worker),
        })
    }

    pub(crate) fn admission(&self) -> ProducerAdmission {
        self.admission.clone()
    }

    pub(crate) fn handle(&self) -> Option<ProducerReaperHandle> {
        self.handle.clone()
    }
}

impl Drop for ProducerReaper {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            // Close admission even when external handles remain. recv drains
            // all accepted jobs, then disconnects without a polling timer.
            handle.sender.lock().take();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    use super::*;
    use crate::player::streaming::pcm_window::{PcmWindow, geometry::PcmWindowGeometry};

    fn spawn_producer(
        generation: u64,
        worker: impl FnOnce(ProducerWorkerControl) + Send + 'static,
    ) -> std::io::Result<PersistentProducerHandle> {
        PersistentProducerHandle::spawn(
            generation,
            ProducerAdmission::default().try_acquire()?,
            DecodeCancelToken::new(),
            worker,
        )
    }

    fn wait_until(timeout: Duration, predicate: impl Fn() -> bool) {
        let deadline = Instant::now() + timeout;
        while !predicate() {
            assert!(Instant::now() < deadline, "condition timed out");
            thread::yield_now();
        }
    }

    #[test]
    fn producer_mailbox_is_latest_wins_without_worker_replacement() {
        let observed = Arc::new(std::sync::Mutex::new(None));
        let worker_observed = Arc::clone(&observed);
        let producer = spawn_producer(9, move |mut control| {
            while !control.is_cancelled() {
                if let Some(command) = control.take_latest() {
                    *worker_observed.lock().expect("observed lock") = Some(command);
                }
                control.park_timeout(Duration::from_millis(1));
            }
        })
        .expect("spawn producer");

        for target in 1..=100 {
            producer.request_source_seek(target);
        }
        wait_until(Duration::from_secs(1), || {
            observed
                .lock()
                .expect("observed lock")
                .is_some_and(|command| command.target_frame == 100)
        });
        assert_eq!(producer.generation(), 9);
        producer.cancel();
    }

    #[test]
    fn producer_cancel_wakes_a_parked_worker() {
        let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_exited = Arc::clone(&exited);
        let producer = spawn_producer(1, move |control| {
            while !control.is_cancelled() {
                control.park_timeout(Duration::from_secs(30));
            }
            worker_exited.store(true, Ordering::Release);
        })
        .expect("spawn producer");

        producer.cancel();
        wait_until(Duration::from_secs(1), || exited.load(Ordering::Acquire));
    }

    #[test]
    fn retired_producer_is_joined_by_bounded_reaper() {
        let reaper = ProducerReaper::new().expect("start reaper");
        let reaper_handle = reaper.handle().expect("reaper handle");
        let exited = Arc::new(AtomicUsize::new(0));
        let worker_exited = Arc::clone(&exited);
        let producer = spawn_producer(4, move |control| {
            while !control.is_cancelled() {
                control.park_timeout(Duration::from_secs(30));
            }
            worker_exited.fetch_add(1, Ordering::Release);
        })
        .expect("spawn producer");

        assert!(producer.retire(&reaper_handle).is_ok());
        wait_until(Duration::from_secs(1), || reaper_handle.reaped_count() == 1);
        assert_eq!(reaper_handle.submitted_count(), 1);
        assert_eq!(exited.load(Ordering::Acquire), 1);
    }

    #[test]
    fn stalled_retirement_holds_admission_without_blocking_finished_producer_joins() {
        let reaper = ProducerReaper::new().unwrap();
        let handle = reaper.handle().unwrap();
        let admission = reaper.admission();
        let cancel = DecodeCancelToken::new();
        let source_cancel = cancel.clone();
        let (started, running) = std::sync::mpsc::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let stalled = PersistentProducerHandle::spawn(
            1,
            admission.try_acquire().unwrap(),
            cancel,
            move |control| {
                started.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(control.is_cancelled());
            },
        )
        .unwrap();
        running.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(stalled.retire(&handle).is_ok());
        assert!(source_cancel.is_cancelled());

        let slots: Vec<_> = (1..PRODUCER_LIMIT)
            .map(|_| admission.try_acquire().unwrap())
            .collect();
        assert_eq!(
            admission.try_acquire().err().unwrap().kind(),
            std::io::ErrorKind::WouldBlock
        );
        for slot in slots {
            let producer =
                PersistentProducerHandle::spawn(2, slot, DecodeCancelToken::new(), |_| {}).unwrap();
            assert!(producer.retire(&handle).is_ok());
        }
        wait_until(Duration::from_secs(2), || {
            handle.reaped_count() == (PRODUCER_LIMIT - 1) as u64
        });
        let released: Vec<_> = (1..PRODUCER_LIMIT)
            .map(|_| admission.try_acquire().unwrap())
            .collect();
        assert!(
            admission.try_acquire().is_err(),
            "blocked producer retains its slot"
        );
        release.send(()).unwrap();
        wait_until(Duration::from_secs(2), || {
            handle.reaped_count() == PRODUCER_LIMIT as u64
        });
        assert!(admission.try_acquire().is_ok());
        drop(released);
    }

    #[test]
    fn producer_mailbox_and_cancel_are_cache_line_separated_from_handle_state() {
        assert_eq!(std::mem::align_of::<ProducerCommandMailbox>(), 64);
        assert_eq!(std::mem::size_of::<ProducerCommandMailbox>() % 64, 0);
        let control = ProducerControl::new(DecodeCancelToken::new());
        let base = &control as *const ProducerControl as usize;
        let mailbox = &control.mailbox as *const ProducerCommandMailbox as usize - base;
        let cancelled = &control.cancel as *const DecodeCancelToken as usize - base;
        assert_eq!(mailbox % 64, 0);
        assert!(cancelled >= mailbox + 64);
    }

    #[test]
    fn reaper_shutdown_does_not_wait_for_external_sender_clone() {
        let reaper = ProducerReaper::new().expect("start reaper");
        let external = reaper.handle().expect("reaper handle");
        drop(reaper);

        let producer = spawn_producer(8, |_| {}).expect("spawn producer");
        assert!(producer.retire(&external).is_err());
    }

    #[test]
    fn borrowed_spans_publish_directly_across_owned_slot_boundaries() {
        let geometry = PcmWindowGeometry::for_slot_count(2, 4).expect("geometry");
        let mut parts = PcmWindow::create(geometry, 3, 1_000, DecodedMemoryOwner::ActiveWindow)
            .expect("window");
        let mut publisher = WindowSlotPublisher::new(parts.writer, 3, 1_000);
        let half_slot = geometry.slot_samples() / 2;
        let first = vec![1.0; half_slot];
        let second = vec![2.0; half_slot + 4];

        let first_progress = publisher.append_borrowed(&first).expect("first span");
        assert_eq!(first_progress.published_slots, 0);
        let second_progress = publisher.append_borrowed(&second).expect("second span");
        assert_eq!(second_progress.published_slots, 1);
        assert_eq!(
            second_progress.produced_end_frame,
            1_000 + geometry.slot_frames() as u64
        );
        let final_progress = publisher.finish_partial().expect("partial EOF");
        assert_eq!(final_progress.published_slots, 1);
        assert_eq!(
            final_progress.produced_end_frame,
            1_002 + geometry.slot_frames() as u64
        );

        let first_slot = parts
            .reader
            .try_claim_sequence(3, 0)
            .expect("first published slot");
        assert_eq!(&first_slot.samples()[..half_slot], &first);
        assert_eq!(&first_slot.samples()[half_slot..], &second[..half_slot]);
        drop(first_slot);
        let final_slot = parts
            .reader
            .try_claim_sequence(3, 1)
            .expect("partial final slot");
        assert_eq!(final_slot.samples(), &second[half_slot..]);
    }

    #[test]
    fn publisher_epoch_reset_reuses_window_and_restarts_absolute_coordinates() {
        let geometry = PcmWindowGeometry::for_slot_count(2, 4).expect("geometry");
        let parts =
            PcmWindow::create(geometry, 3, 100, DecodedMemoryOwner::ActiveWindow).expect("window");
        let window = Arc::clone(&parts.window);
        let mut reader = parts.reader;
        let mut publisher = WindowSlotPublisher::new(parts.writer, 3, 100);
        publisher
            .append_borrowed(&vec![0.25; geometry.slot_samples()])
            .expect("publish old epoch");

        publisher.reset_epoch(4, 10_000).expect("reset epoch");
        assert_eq!(window.epoch(), 4);
        assert_eq!(window.origin_frame(), 10_000);
        let progress = publisher
            .append_borrowed(&vec![0.5; geometry.slot_samples()])
            .expect("publish new epoch");
        assert_eq!(
            progress.produced_end_frame,
            10_000 + geometry.slot_frames() as u64
        );

        assert!(reader.try_claim_frame(3, 100).is_err());
        let slot = reader
            .try_claim_frame(4, 10_000)
            .expect("claim new epoch origin");
        assert_eq!(slot.samples()[0], 0.5);
        slot.release();
    }

    #[test]
    fn window_backpressure_reports_exact_unconsumed_progress() {
        let geometry = PcmWindowGeometry::for_slot_count(2, 2).expect("geometry");
        let parts =
            PcmWindow::create(geometry, 1, 0, DecodedMemoryOwner::ActiveWindow).expect("window");
        let mut publisher = WindowSlotPublisher::new(parts.writer, 1, 0);
        let two_slots = vec![0.5; geometry.slot_samples() * 2];
        let progress = publisher.append_borrowed(&two_slots).expect("fill window");
        assert_eq!(progress.published_slots, 2);

        let next = vec![1.0; geometry.slot_samples()];
        let blocked = publisher.append_borrowed(&next).expect_err("window full");
        assert_eq!(blocked.progress.consumed_samples, 0);
        assert_eq!(blocked.progress.published_slots, 0);
        assert!(matches!(
            blocked.source,
            PcmWindowAccessError::SlotNotReclaimable { .. }
        ));
    }
}

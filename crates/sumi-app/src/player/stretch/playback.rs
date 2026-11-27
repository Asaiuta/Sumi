//! Production ownership and Copy-only callback requests for stretch delivery.
use super::{
    delivery::{Consumer, Delivery, DeliveryIdentity, Port, Request, RequestSource, Worker},
    stream::{Controls, Source, SourceRead},
    window_source::WindowSource,
};
use crate::player::state::SharedState;
use crossbeam::queue::ArrayQueue;
use parking_lot::Mutex;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Weak,
};

// Cold -12-semitone kernels can exceed 250 ms on this backend. Keep startup
// bounded off the callback, and give a playing entry time to prepare while its
// source PCM remains audible. These do not increase either output queue.
const STARTUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);
const ENTRY_PREROLL_MS: u64 = 500;

fn pack(controls: Controls) -> u64 {
    u64::from(controls.speed.to_bits())
        | (u64::from((controls.semitones + 12) as u8) << 32)
        | (u64::from(controls.preserve_pitch) << 40)
}
fn unpack(value: u64) -> Controls {
    Controls {
        speed: f32::from_bits(value as u32),
        semitones: ((value >> 32) & 255) as i8 - 12,
        preserve_pitch: value & (1 << 40) != 0,
    }
}

/// Off realtime admission, shared by edits and newly resolved sources.
pub(crate) fn validate_window(
    rt: &crate::player::streaming::rt_view::StreamingRtView,
    rate: u32,
) -> Result<(), String> {
    use crate::player::streaming::rt_view::StreamingDecodeState;
    if let Some(window) = rt.window_snapshot() {
        let geometry = window.geometry();
        let required = rate as usize * 2 * super::delivery::BUFFER_MS / 1000
            + if rate == 96_000 { 25_600 } else { 12_800 }
            + geometry.slot_frames();
        if rt.producer().decode_state != StreamingDecodeState::EndOfStream
            && geometry.slot_frames() * (geometry.slot_count() / 2) < required
        {
            return Err("Resident audio window is too small for playback speed".into());
        }
    }
    Ok(())
}

pub(crate) struct State {
    desired: AtomicU64,
    revision: AtomicU64,
    effective: AtomicU64,
    rate: AtomicU64,
    failed: AtomicBool,
    changed: AtomicBool,
    workers: Mutex<Vec<(Arc<AtomicBool>, Worker)>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            desired: AtomicU64::new(pack(Controls::default())),
            revision: AtomicU64::new(0),
            effective: AtomicU64::new(pack(Controls::default())),
            rate: AtomicU64::new(1.0f64.to_bits()),
            failed: AtomicBool::new(false),
            changed: AtomicBool::new(false),
            workers: Mutex::new(Vec::new()),
        }
    }
}
impl State {
    pub(crate) fn desired(&self) -> Controls {
        unpack(self.desired.load(Ordering::Acquire))
    }
    pub(crate) fn effective(&self) -> Controls {
        unpack(self.effective.load(Ordering::Acquire))
    }
    pub(crate) fn rate(&self) -> f64 {
        f64::from_bits(self.rate.load(Ordering::Acquire))
    }
    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    pub(crate) fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
    fn fail(&self) {
        if !self.failed.swap(true, Ordering::AcqRel) {
            self.changed.store(true, Ordering::Release);
        }
    }
    pub(crate) fn set(&self, controls: Controls) -> Result<(), String> {
        controls.validate().map_err(|error| error.to_string())?;
        self.desired.store(pack(controls), Ordering::Release);
        self.revision.fetch_add(1, Ordering::Release);
        self.failed.store(false, Ordering::Release);
        self.changed.store(true, Ordering::Release);
        for (_, worker) in self.workers.lock().iter() {
            worker.wake();
        }
        Ok(())
    }
    pub(crate) fn publish(&self, controls: Controls, rate: f64) {
        let controls_changed =
            self.effective.swap(pack(controls), Ordering::AcqRel) != pack(controls);
        let rate_changed = self.rate.swap(rate.to_bits(), Ordering::AcqRel) != rate.to_bits();
        if controls_changed || rate_changed {
            self.changed.store(true, Ordering::Release);
        }
    }
    pub(crate) fn reap(&self, shutdown: bool) {
        self.workers
            .lock()
            .retain_mut(|(closed, _)| !shutdown && !closed.load(Ordering::Acquire));
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Key {
    pointer: usize,
    generation: u64,
    epoch: u64,
    seek: u64,
    window_seek: u64,
}
impl Key {
    fn capture(shared: &SharedState) -> Self {
        let generation = shared.load_generation.load(Ordering::Acquire);
        let seek = shared
            .playback_clock
            .requested
            .seek_slot_serial
            .load(Ordering::Acquire);
        if shared.streaming_v2_enabled.load(Ordering::Acquire) {
            let rt = shared.streaming_v2_rt.load();
            if let Some(rt) = rt.as_ref() {
                return Self {
                    pointer: Arc::as_ptr(rt) as usize,
                    generation,
                    epoch: rt.identity().epoch,
                    seek,
                    window_seek: rt.applied_seek().map_or(0, |seek| seek.serial),
                };
            }
        }
        Self {
            pointer: Arc::as_ptr(&shared.audio_buffer.load()) as usize,
            generation,
            seek,
            ..Self::default()
        }
    }
    fn delivery(self, revision: u64) -> DeliveryIdentity {
        DeliveryIdentity {
            track_identity: self.pointer as u64,
            seek_serial: self.seek,
            window_seek_serial: self.window_seek,
            parameter_revision: revision,
        }
    }
}

#[derive(Clone, Copy)]
struct Command {
    key: Key,
    epoch: u64,
    origin: u64,
    controls: Controls,
    replace: bool,
    fade_in: bool,
    idle: bool,
}
struct Resolver {
    shared: Weak<SharedState>,
    commands: Arc<ArrayQueue<Command>>,
    pending: Option<Command>,
    channels: usize,
    rate: u32,
    resolved_epoch: u64,
    retained_return: Option<(Key, u64)>,
}
struct BufferSource {
    buffer: Arc<Vec<f64>>,
    channels: usize,
}
impl Source for BufferSource {
    fn read(&self, frame: u64, output: &mut [f64]) -> SourceRead {
        let end = self.buffer.len() / self.channels;
        let start = (frame as usize).min(end);
        let frames = (output.len() / self.channels).min(end - start);
        output[..frames * self.channels]
            .copy_from_slice(&self.buffer[start * self.channels..(start + frames) * self.channels]);
        SourceRead {
            frames,
            eof: start + frames == end,
        }
    }
}
impl RequestSource for Resolver {
    fn poll(&mut self) -> Option<Request> {
        if let Some(command) = self.commands.pop() {
            self.pending = Some(command);
        }
        let command = self.pending?;
        let shared = self.shared.upgrade()?;
        if command.idle {
            self.pending = None;
            return Some(Request::Idle {
                epoch: command.epoch,
            });
        }
        if Key::capture(&shared) != command.key {
            self.pending = None;
            return None;
        }
        let identity = command.key.delivery(pack(command.controls));
        if !command.replace && self.resolved_epoch == command.epoch {
            self.pending = None;
            return Some(Request::Transition {
                epoch: command.epoch,
                identity,
                controls: command.controls,
            });
        }
        let source: Arc<dyn Source> = if shared.streaming_v2_enabled.load(Ordering::Acquire) {
            let rt = shared.streaming_v2_rt.load_full()?;
            if !command.controls.bypass() && validate_window(&rt, self.rate).is_err() {
                self.pending = None;
                return Some(Request::Failed {
                    epoch: command.epoch,
                });
            }
            Arc::new(WindowSource::capture(rt)?)
        } else {
            Arc::new(BufferSource {
                buffer: shared.audio_buffer.load_full(),
                channels: self.channels,
            })
        };
        if Key::capture(&shared) != command.key {
            return None;
        }
        self.pending = None;
        self.resolved_epoch = command.epoch;
        Some(Request::Replace {
            epoch: command.epoch,
            identity,
            controls: command.controls,
            origin: command.origin,
            source,
            fade_in: command.fade_in,
        })
    }
    fn successor(&mut self) -> Option<Request> {
        let shared = self.shared.upgrade()?;
        // AB retention already excludes queue preloading. Reuse the second lane
        // to warm A before the control-side loop submits its ordinary seek.
        if let Some(rt) = shared.streaming_v2_rt.load_full() {
            if let Some(origin) = rt.retention_floor() {
                let mut key = Key::capture(&shared);
                key.window_seek = key.window_seek.wrapping_add(1);
                self.retained_return = Some((key, origin));
                let controls = shared.stretch.desired();
                return Some(Request::Replace {
                    epoch: self.resolved_epoch,
                    identity: key.delivery(pack(controls)),
                    controls,
                    origin,
                    source: Arc::new(WindowSource::capture(rt)?),
                    fade_in: false,
                });
            }
        }
        self.retained_return = None;
        if !shared.streaming_v2_enabled.load(Ordering::Acquire) {
            if !shared.pending_ready.load(Ordering::Acquire) {
                return None;
            }
            let buffer = shared.pending_buffer.load_full()?;
            let pointer = Arc::as_ptr(&buffer) as usize;
            let mut key = Key::capture(&shared);
            if key.pointer == pointer {
                return None;
            }
            key.pointer = pointer;
            key.seek += 1;
            let controls = shared.stretch.desired();
            return Some(Request::Replace {
                epoch: self.resolved_epoch,
                identity: key.delivery(pack(controls)),
                controls,
                origin: 0,
                source: Arc::new(BufferSource {
                    buffer,
                    channels: self.channels,
                }),
                fade_in: false,
            });
        }
        let pending = shared.streaming_pending_v2_rt.load_full()?;
        let identity = pending.pending_preload_identity()?;
        let pointer = Arc::as_ptr(&pending) as usize;
        if pointer == Key::capture(&shared).pointer
            || identity.load_generation != shared.load_generation.load(Ordering::Acquire)
            || identity.preload_generation != shared.preload_generation.load(Ordering::Acquire)
            || identity.queue_entry_id != shared.pending_queue_entry_id()
        {
            return None;
        }
        let key = Key {
            pointer,
            generation: identity.load_generation,
            epoch: pending.identity().epoch,
            seek: shared
                .playback_clock
                .requested
                .seek_slot_serial
                .load(Ordering::Acquire)
                + 1,
            window_seek: pending.seek_request().map_or(0, |request| request.serial),
        };
        let controls = shared.stretch.desired();
        let source = Arc::new(WindowSource::capture(pending)?);
        Some(Request::Replace {
            epoch: self.resolved_epoch,
            identity: key.delivery(pack(controls)),
            controls,
            origin: 0,
            source,
            fade_in: false,
        })
    }
    fn successor_current(&self, identity: DeliveryIdentity) -> bool {
        let Some(shared) = self.shared.upgrade() else {
            return false;
        };
        let active = Key::capture(&shared);
        if let Some((prepared, origin)) = self.retained_return {
            if prepared.delivery(identity.parameter_revision) == identity {
                return active.pointer == prepared.pointer
                    && active.generation == prepared.generation
                    && active.epoch == prepared.epoch
                    && active.seek == prepared.seek
                    && (active.window_seek == prepared.window_seek
                        || active.window_seek.wrapping_add(1) == prepared.window_seek)
                    && shared
                        .streaming_v2_rt
                        .load()
                        .as_ref()
                        .is_some_and(|rt| rt.retention_floor() == Some(origin));
            }
        }
        if active.pointer as u64 == identity.track_identity {
            return true;
        }
        let pending_matches = if shared.streaming_v2_enabled.load(Ordering::Acquire) {
            shared
                .streaming_pending_v2_rt
                .load()
                .as_ref()
                .is_some_and(|rt| {
                    Arc::as_ptr(rt) as u64 == identity.track_identity
                        && rt.pending_preload_identity().is_some_and(|pending| {
                            pending.load_generation
                                == shared.load_generation.load(Ordering::Acquire)
                                && pending.preload_generation
                                    == shared.preload_generation.load(Ordering::Acquire)
                                && pending.queue_entry_id == shared.pending_queue_entry_id()
                        })
                })
        } else {
            shared
                .pending_buffer
                .load()
                .as_ref()
                .is_some_and(|buffer| Arc::as_ptr(buffer) as u64 == identity.track_identity)
        };
        // The callback removes the pending slot before publishing the active
        // source. The existing claim protects that in-between state. Parameter
        // edits retain prepared audio and transition after the adopted prefix.
        pending_matches
            || shared.preload_swap_claimed()
            || Key::capture(&shared).pointer as u64 == identity.track_identity
    }
    fn active_identity(&self) -> Option<DeliveryIdentity> {
        let shared = self.shared.upgrade()?;
        let mut key = Key::capture(&shared);
        if let Some(rt) = shared.streaming_v2_rt.load().as_ref() {
            key.window_seek = rt.applied_seek().map_or(0, |seek| seek.serial);
        }
        Some(key.delivery(0))
    }
    fn adopted_source(&self) -> Option<Arc<dyn Source>> {
        let shared = self.shared.upgrade()?;
        let rt = shared.streaming_v2_rt.load_full()?;
        Some(Arc::new(WindowSource::capture(rt)?))
    }
    fn needs_poll(&self) -> bool {
        !self.commands.is_empty()
            || self
                .shared
                .upgrade()
                .is_some_and(|shared| !shared.stretch.desired().bypass())
    }
}

pub(crate) struct Playback {
    consumer: Consumer,
    port: Port,
    commands: Arc<ArrayQueue<Command>>,
    closed: Arc<AtomicBool>,
    key: Key,
    epoch: u64,
    controls: Controls,
    boundary: Option<u64>,
    active: bool,
    rate: u32,
    origin: u64,
    fade_in: bool,
    revision: u64,
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}
impl Playback {
    /// Output construction only. The owner registry is reaped on the audio
    /// control thread, so callback/consumer destruction never joins a worker.
    pub(crate) fn new(
        shared: &Arc<SharedState>,
        rate: u32,
        channels: usize,
    ) -> Result<Option<Self>, String> {
        if ![44_100, 48_000, 96_000].contains(&rate) || !(1..=2).contains(&channels) {
            if !shared.stretch.desired().bypass() {
                shared.stretch.fail();
                shared.stretch.publish(Controls::default(), 1.0);
            }
            return Ok(None);
        }
        let commands = Arc::new(ArrayQueue::new(1));
        let resolver = Resolver {
            shared: Arc::downgrade(shared),
            commands: Arc::clone(&commands),
            pending: None,
            channels,
            rate,
            resolved_epoch: 0,
            retained_return: None,
        };
        let (worker, consumer, port) = Worker::with_requests(rate, channels, Box::new(resolver))?;
        let closed = Arc::new(AtomicBool::new(false));
        shared
            .stretch
            .workers
            .lock()
            .push((Arc::clone(&closed), worker));
        let mut playback = Self {
            consumer,
            port,
            commands,
            closed,
            key: Key::default(),
            epoch: 0,
            controls: Controls::default(),
            boundary: None,
            active: false,
            rate,
            origin: 0,
            fade_in: false,
            revision: 0,
        };
        playback.sync(shared, shared.position_frames());
        if playback.active {
            let deadline = std::time::Instant::now() + STARTUP_TIMEOUT;
            while !playback.port.ready(playback.epoch) {
                if playback.port.failed(playback.epoch) || std::time::Instant::now() >= deadline {
                    return Err("Could not prepare playback speed output".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        Ok(Some(playback))
    }
    fn replace(&mut self, position: u64, fade_in: bool, idle: bool) {
        self.origin = position;
        self.fade_in = fade_in;
        self.epoch = self.epoch.wrapping_add(1).max(1);
        self.port.invalidate(self.epoch);
        self.commands.force_push(Command {
            key: self.key,
            epoch: self.epoch,
            origin: position,
            controls: self.controls,
            replace: true,
            fade_in,
            idle,
        });
    }
    fn transition(&self) {
        self.commands.force_push(Command {
            key: self.key,
            epoch: self.epoch,
            // A coalesced edit may overtake an unresolved replace. Keep its
            // original seek/bypass boundary rather than the next render cursor.
            origin: self.origin,
            controls: self.controls,
            replace: false,
            fade_in: self.fade_in,
            idle: false,
        });
    }
    pub(crate) fn sync(&mut self, shared: &SharedState, position: u64) {
        let key = Key::capture(shared);
        let desired = shared.stretch.desired();
        let revision = shared.stretch.revision.load(Ordering::Acquire);
        let retry = revision != self.revision && self.port.failed(self.epoch);
        self.revision = revision;
        if key != self.key {
            let track_prepared = self.active
                && key.pointer != self.key.pointer
                && self.port.successor_ready(key.pointer as u64)
                && key.seek == self.key.seek + 1;
            let return_prepared = self.active
                && key.pointer == self.key.pointer
                && key.generation == self.key.generation
                && key.epoch == self.key.epoch
                && key.seek == self.key.seek
                && key.window_seek == self.key.window_seek.wrapping_add(1)
                && self.port.return_ready(key.delivery(0), position);
            let prepared = track_prepared || return_prepared;
            // A playing source seek may expose its new PCM window before the
            // worker has warmed the transformed prefix. Bridge from that new
            // source position using the ordinary bounded entry transition.
            // Paused seeks and output construction can prepare at the exact
            // origin; staged AB/preload returns already have their prefix.
            let warm_entry = !prepared
                && self.epoch != 0
                && !desired.bypass()
                && shared.state.load() == crate::player::PlayerState::Playing;
            self.key = key;
            self.controls = desired;
            self.active = prepared || (!desired.bypass() && !warm_entry);
            self.boundary = None;
            if prepared {
                self.origin = position;
                self.fade_in = false;
                self.transition();
            } else if warm_entry {
                let boundary = position + u64::from(self.rate) * ENTRY_PREROLL_MS / 1000;
                self.boundary = Some(boundary);
                self.replace(boundary, true, false);
                shared.stretch.publish(Controls::default(), 1.0);
            } else {
                self.replace(position, false, desired.bypass());
            }
            if desired.bypass() && !prepared {
                shared.stretch.publish(desired, 1.0);
            }
        } else if desired != self.controls || retry {
            self.controls = desired;
            if self.port.failed(self.epoch) {
                self.active = !desired.bypass();
                self.boundary = None;
                self.replace(position, false, desired.bypass());
                if desired.bypass() {
                    shared.stretch.publish(desired, 1.0);
                }
            } else if self.active {
                self.transition();
            } else if desired.bypass() {
                self.boundary = None;
                self.replace(position, false, true);
                shared.stretch.publish(desired, 1.0);
            } else {
                let boundary = position + u64::from(self.rate) * ENTRY_PREROLL_MS / 1000;
                self.boundary = Some(boundary);
                self.replace(boundary, true, false);
            }
        }
        if let Some(boundary) = self.boundary {
            if position >= boundary {
                if self.port.ready(self.epoch) {
                    self.active = true;
                    self.boundary = None;
                } else {
                    let next = position + u64::from(self.rate) * ENTRY_PREROLL_MS / 1000;
                    self.boundary = Some(next);
                    self.replace(next, true, false);
                }
            }
        }
        if self.port.failed(self.epoch) && !self.controls.bypass() {
            shared.stretch.fail();
        }
    }
    pub(crate) fn direct_limit(&self, position: u64, frames: usize) -> usize {
        self.boundary.map_or(frames, |boundary| {
            frames.min(boundary.saturating_sub(position) as usize)
        })
    }
    pub(crate) fn active(&self) -> bool {
        self.active
    }
    pub(crate) fn successor_ready(&self, pointer: usize) -> bool {
        !self.active || self.port.successor_ready(pointer as u64)
    }
    pub(crate) fn read(&mut self, output: &mut [f64]) -> Delivery {
        self.consumer
            .read_next(self.epoch, self.key.delivery(0), output)
    }
    pub(crate) fn leave_unity(&mut self, delivery: Delivery) -> bool {
        if delivery.span.frames > 0
            && delivery.controls == self.controls
            && delivery.controls.bypass()
            && !delivery.transitioning
        {
            self.active = false;
            self.replace(delivery.span.source_end.round() as u64, false, true);
            true
        } else {
            false
        }
    }
}

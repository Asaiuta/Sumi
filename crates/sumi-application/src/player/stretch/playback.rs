//! Production ownership and Copy-only callback requests for stretch delivery.
use super::{
    delivery::{Consumer, Delivery, DeliveryIdentity, Port, Request, RequestSource, Worker},
    stream::{Controls, Source},
    window_source::WindowSource,
};
use crate::player::state::SharedState;
use crossbeam::queue::ArrayQueue;
use parking_lot::Mutex;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

// Bound source progress while the worker catches up to the audible cursor.
// Pausing does not consume this budget.
const ENTRY_CATCHUP_MS: u64 = 1_500;

fn pack(controls: Controls) -> u64 {
    u64::from(controls.speed.to_bits())
        | (u64::from((controls.semitones + 12) as u8) << 32)
        | (u64::from(controls.preserve_pitch) << 40)
}

#[cfg(test)]
mod tests;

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
        // Keep the processor's source-prefill reserve constant in time across
        // every supported native rate (12,800 frames at 48 kHz = 8/30 s).
        let required = rate as usize * 2 * super::delivery::BUFFER_MS / 1000
            + rate as usize * 8 / 30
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
    fn clear_failure(&self) {
        if self.failed.swap(false, Ordering::AcqRel) {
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
        let generation = shared.loading.load_generation.load(Ordering::Acquire);
        let seek = shared
            .playback_clock
            .requested
            .seek_slot_serial
            .load(Ordering::Acquire);
        let Some(rt) = shared.streaming.windowed_session_rt.load_full() else {
            return Self {
                generation,
                seek,
                ..Self::default()
            };
        };
        Self {
            pointer: Arc::as_ptr(&rt) as usize,
            generation,
            epoch: rt.identity().epoch,
            seek,
            window_seek: rt.applied_seek().map_or(0, |seek| seek.serial),
        }
    }
    fn delivery(self, segment_serial: u64, revision: u64) -> DeliveryIdentity {
        DeliveryIdentity {
            track_identity: self.pointer as u64,
            segment_serial,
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
    idle: bool,
    identity: DeliveryIdentity,
    fade_in: bool,
}
struct Resolver {
    shared: Weak<SharedState>,
    commands: Arc<ArrayQueue<Command>>,
    pending: Option<Command>,
    rate: u32,
    resolved: Option<(u64, u64)>,
    retained_return: Option<(Key, u64)>,
    prepared_preload: Option<crate::player::streaming::rt_view::PendingPreloadIdentity>,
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
        let identity = command.identity;
        if self.resolved == Some((command.epoch, identity.segment_serial)) {
            self.pending = None;
            return Some(Request::Transition {
                epoch: command.epoch,
                identity,
                controls: command.controls,
            });
        }
        let rt = shared.streaming.windowed_session_rt.load_full()?;
        if !command.controls.bypass() && validate_window(&rt, self.rate).is_err() {
            self.pending = None;
            return Some(Request::Failed {
                epoch: command.epoch,
            });
        }
        let source: Arc<dyn Source> = Arc::new(WindowSource::capture(rt)?);
        if Key::capture(&shared) != command.key {
            return None;
        }
        self.pending = None;
        let adopt = self
            .resolved
            .is_some_and(|(epoch, _)| epoch == command.epoch);
        self.resolved = Some((command.epoch, identity.segment_serial));
        if adopt {
            return Some(Request::Adopt {
                epoch: command.epoch,
                identity,
                controls: command.controls,
                source,
            });
        }
        Some(Request::Replace {
            epoch: command.epoch,
            identity,
            controls: command.controls,
            origin: command.origin,
            source,
            fade_in: command.fade_in,
        })
    }
    fn successor(&mut self, segment_serial: u64) -> Option<Request> {
        let shared = self.shared.upgrade()?;
        // AB retention already excludes queue preloading. Reuse the second lane
        // to warm A before the control-side loop submits its ordinary seek.
        if let Some(rt) = shared.streaming.windowed_session_rt.load_full()
            && let Some(origin) = rt.retention_floor()
        {
            let key = Key::capture(&shared);
            self.prepared_preload = None;
            self.retained_return = Some((key, origin));
            let controls = shared.stretch.desired();
            return Some(Request::Replace {
                epoch: self.resolved?.0,
                identity: key.delivery(segment_serial, pack(controls)),
                controls,
                origin,
                source: Arc::new(WindowSource::capture(rt)?),
                fade_in: false,
            });
        }
        self.retained_return = None;
        let pending = shared.preload.windowed_pending_rt.load_full()?;
        let identity = pending.pending_preload_identity()?;
        let pointer = Arc::as_ptr(&pending) as usize;
        if pointer == Key::capture(&shared).pointer
            || identity.load_generation != shared.loading.load_generation.load(Ordering::Acquire)
            || identity.preload_generation != shared.preload_generation()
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
                .load(Ordering::Acquire),
            window_seek: pending.seek_request().map_or(0, |request| request.serial),
        };
        self.prepared_preload = Some(identity);
        let controls = shared.stretch.desired();
        let source = Arc::new(WindowSource::capture(pending)?);
        Some(Request::Replace {
            epoch: self.resolved?.0,
            identity: key.delivery(segment_serial, pack(controls)),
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
            // Resident seeks do not alter the retained source PCM. The callback
            // adopts the exact prepared segment only when its new cursor is A.
            return active.pointer == prepared.pointer
                && active.generation == prepared.generation
                && active.epoch == prepared.epoch
                && shared
                    .streaming
                    .windowed_session_rt
                    .load()
                    .as_ref()
                    .is_some_and(|rt| rt.retention_floor() == Some(origin));
        }
        if active.pointer as u64 == identity.track_identity {
            return true;
        }
        // The owner's preload generation survives the pending-slot claim and
        // changes on invalidation. Slot emptiness is not a cancellation signal.
        self.prepared_preload.is_some_and(|prepared| {
            prepared.load_generation == shared.loading.load_generation.load(Ordering::Acquire)
                && prepared.preload_generation == shared.preload_generation()
        })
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
    delivery: DeliveryIdentity,
    epoch: u64,
    controls: Controls,
    entry_origin: Option<u64>,
    entry_blend: Option<usize>,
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
            rate,
            resolved: None,
            retained_return: None,
            prepared_preload: None,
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
            delivery: DeliveryIdentity::default(),
            epoch: 0,
            controls: Controls::default(),
            entry_origin: None,
            entry_blend: None,
            active: false,
            rate,
            origin: 0,
            fade_in: false,
            revision: 0,
        };
        playback.sync(shared, shared.position_frames());
        Ok(Some(playback))
    }
    fn replace(&mut self, position: u64, fade_in: bool, idle: bool) {
        self.entry_blend = None;
        self.origin = position;
        self.fade_in = fade_in;
        self.epoch = self.epoch.wrapping_add(1).max(1);
        self.delivery = self
            .key
            .delivery(self.port.next_segment(), pack(self.controls));
        self.port.invalidate(self.epoch);
        self.request(idle);
    }
    fn request(&self, idle: bool) {
        self.commands.force_push(Command {
            key: self.key,
            epoch: self.epoch,
            origin: self.origin,
            controls: self.controls,
            idle,
            identity: DeliveryIdentity {
                parameter_revision: pack(self.controls),
                ..self.delivery
            },
            fade_in: self.fade_in,
        });
    }
    fn transition(&self) {
        self.request(false);
    }
    fn begin_entry(&mut self, shared: &SharedState, position: u64) {
        self.active = false;
        let playing = shared.state.load() == crate::player::PlayerState::Playing;
        self.entry_origin = Some(position);
        self.replace(position, playing, false);
        shared.stretch.publish(Controls::default(), 1.0);
    }
    fn fail(&mut self, shared: &SharedState, position: u64) {
        self.active = false;
        self.entry_origin = None;
        self.replace(position, false, true);
        self.port.fail(self.epoch);
        shared.stretch.fail();
        shared.stretch.publish(Controls::default(), 1.0);
    }
    pub(crate) fn sync(&mut self, shared: &SharedState, position: u64) {
        let key = Key::capture(shared);
        let desired = shared.stretch.desired();
        let revision = shared.stretch.revision.load(Ordering::Acquire);
        let retry = revision != self.revision && self.port.failed(self.epoch);
        self.revision = revision;
        if key != self.key {
            shared.stretch.clear_failure();
            let prepared = (self.active
                && (key.pointer != self.key.pointer
                    || (key.generation == self.key.generation && key.epoch == self.key.epoch)))
                .then(|| {
                    self.port
                        .prepared(key.pointer as u64, position, self.delivery.segment_serial)
                })
                .flatten();
            // A playing source seek may expose its new PCM window before the
            // worker has warmed the transformed prefix. Bridge from that new
            // source position using the ordinary bounded entry transition.
            // Paused seeks and output construction can prepare at the exact
            // origin; staged AB/preload returns already have their prefix.
            let warm_entry = prepared.is_none() && !desired.bypass();
            self.key = key;
            self.controls = desired;
            self.active = prepared.is_some() || (!desired.bypass() && !warm_entry);
            self.entry_origin = None;
            self.entry_blend = None;
            if let Some(identity) = prepared {
                self.delivery = identity;
                self.origin = position;
                self.fade_in = false;
                self.request(false);
            } else if warm_entry {
                self.begin_entry(shared, position);
            } else {
                self.replace(position, false, desired.bypass());
            }
            if desired.bypass() && prepared.is_none() {
                shared.stretch.publish(desired, 1.0);
            }
        } else if desired != self.controls || retry {
            self.controls = desired;
            if self.port.failed(self.epoch) {
                if !desired.bypass() {
                    self.begin_entry(shared, position);
                } else {
                    self.active = !desired.bypass();
                    self.entry_origin = None;
                    self.replace(position, false, desired.bypass());
                    if desired.bypass() {
                        shared.stretch.publish(desired, 1.0);
                    }
                }
            } else if self.active {
                self.transition();
            } else if desired.bypass() {
                self.entry_origin = None;
                self.replace(position, false, true);
                shared.stretch.publish(desired, 1.0);
            } else {
                self.begin_entry(shared, position);
            }
        }
        if let Some(entry_origin) = self.entry_origin
            && position >= entry_origin
        {
            if self.consumer.align_to(self.epoch, self.delivery, position) {
                self.active = true;
                self.entry_origin = None;
                // The original worker fade may already be behind the audible
                // cursor. Blend the late handover against resident direct PCM.
                if position > entry_origin {
                    self.entry_blend = Some(0);
                }
            } else if position.saturating_sub(entry_origin)
                >= u64::from(self.rate) * ENTRY_CATCHUP_MS / 1000
            {
                self.fail(shared, position);
            }
        }
        if self.port.failed(self.epoch) {
            if self.active || self.entry_origin.is_some() {
                self.fail(shared, position);
            } else if !self.controls.bypass() {
                shared.stretch.fail();
            }
        }
    }
    pub(crate) fn direct_limit(&self, position: u64, frames: usize) -> usize {
        self.entry_origin
            .filter(|entry_origin| position < *entry_origin)
            .map_or(frames, |entry_origin| {
                frames.min((entry_origin - position) as usize)
            })
    }
    pub(crate) fn active(&self) -> bool {
        self.active
    }
    pub(crate) fn successor_ready(&self, pointer: usize) -> bool {
        !self.active || self.port.successor_ready(pointer as u64)
    }
    pub(crate) fn read(&mut self, output: &mut [f64]) -> Delivery {
        self.consumer.read_next(self.epoch, self.delivery, output)
    }
    pub(crate) fn blend_entry(
        &mut self,
        output: &mut [f64],
        channels: usize,
        span: crate::player::stretch::stream::Rendered,
        mut read: impl FnMut(u64, &mut [f64]) -> usize,
    ) {
        let Some(mut completed) = self.entry_blend else {
            return;
        };
        let total = (self.rate as usize / 100).max(1);
        let mut direct = [0.; super::delivery::BLOCK_FRAMES * 4 + 16];
        let output_frames = output.len() / channels;
        let source_span = span.source_end - span.source_start;
        for (chunk_index, chunk) in output
            .chunks_mut(super::delivery::BLOCK_FRAMES * channels)
            .enumerate()
        {
            let output_start = chunk_index * super::delivery::BLOCK_FRAMES;
            let frames = (chunk.len() / channels).min(total - completed);
            let first =
                span.source_start + source_span * output_start as f64 / output_frames as f64;
            let last = span.source_start
                + source_span * (output_start + frames) as f64 / output_frames as f64;
            let source_start = first.floor() as u64;
            let source_frames =
                ((last - source_start as f64).ceil() as usize + 1).min(direct.len() / channels);
            direct[..source_frames * channels].fill(0.);
            let copied = read(source_start, &mut direct[..source_frames * channels]);
            let mut blended = 0;
            for frame in 0..frames {
                let output_index = output_start + frame;
                let source =
                    span.source_start + source_span * output_index as f64 / output_frames as f64;
                let offset = source - source_start as f64;
                let low = offset.floor() as usize;
                if low >= copied {
                    break;
                }
                let high = (low + 1).min(copied.saturating_sub(1));
                let fraction = offset.fract();
                let weight = (completed + frame + 1) as f64 / total as f64;
                for channel in 0..channels {
                    let i = frame * channels + channel;
                    let source_sample = direct[low * channels + channel]
                        + (direct[high * channels + channel] - direct[low * channels + channel])
                            * fraction;
                    chunk[i] = source_sample + (chunk[i] - source_sample) * weight;
                }
                blended += 1;
            }
            completed += blended;
            if completed == total
                || blended < frames
                || output_start + chunk.len() / channels >= output_frames
            {
                break;
            }
        }
        self.entry_blend = (completed < total).then_some(completed);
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

//! Bounded worker delivery for the player callback.
use super::stream::{Controls, Rendered, Source};
use super::transition::TransitionStream;
use crossbeam::queue::ArrayQueue;
use parking_lot::Mutex;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const BLOCK_FRAMES: usize = 256;
pub const BUFFER_MS: usize = 200;

struct Block {
    samples: [f64; BLOCK_FRAMES * 2],
    epoch: u64,
    identity: DeliveryIdentity,
    span: Rendered,
    controls: Controls,
    speed: f64,
    transitioning: bool,
}
struct Job {
    epoch: u64,
    identity: DeliveryIdentity,
    controls: Controls,
    origin: u64,
    source: Arc<dyn Source>,
    fade_in: bool,
}

/// Sources are resolved by the worker, never by the realtime request sender.
pub(super) trait RequestSource: Send + 'static {
    fn poll(&mut self) -> Option<Request>;
    fn successor(&mut self, _segment_serial: u64) -> Option<Request> {
        None
    }
    fn successor_current(&self, _identity: DeliveryIdentity) -> bool {
        true
    }
    fn needs_poll(&self) -> bool {
        true
    }
}
pub(super) enum Request {
    Adopt {
        epoch: u64,
        identity: DeliveryIdentity,
        controls: Controls,
        source: Arc<dyn Source>,
    },
    Replace {
        epoch: u64,
        identity: DeliveryIdentity,
        controls: Controls,
        origin: u64,
        source: Arc<dyn Source>,
        fade_in: bool,
    },
    Transition {
        epoch: u64,
        identity: DeliveryIdentity,
        controls: Controls,
    },
    Idle {
        epoch: u64,
    },
    Failed {
        epoch: u64,
    },
}

#[derive(Clone)]
pub(super) struct Port(Arc<Shared>);
impl Port {
    #[cfg(test)]
    pub(super) fn ready(&self, epoch: u64) -> bool {
        self.0.epoch.load(Ordering::Acquire) == epoch
            && self.0.prepared_epoch.load(Ordering::Acquire) == epoch
            && !self.0.ready[0].is_empty()
    }
    pub(super) fn invalidate(&self, epoch: u64) {
        self.0.epoch.store(epoch, Ordering::Release);
    }
    pub(super) fn failed(&self, epoch: u64) -> bool {
        epoch != 0 && self.0.failed.load(Ordering::Acquire) == epoch
    }
    pub(super) fn fail(&self, epoch: u64) {
        self.0.failed.store(epoch, Ordering::Release);
    }
    pub(super) fn next_segment(&self) -> u64 {
        self.0
            .next_segment
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
    }
    pub(super) fn successor_ready(&self, identity: u64) -> bool {
        identity != 0
            && (0..2).any(|lane| {
                self.0.lane_identity[lane].load(Ordering::Acquire) == identity
                    && self.0.lane_prepared[lane].load(Ordering::Acquire)
                    && !self.0.ready[lane].is_empty()
            })
    }
    pub(super) fn prepared(
        &self,
        track: u64,
        origin: u64,
        current_segment: u64,
    ) -> Option<DeliveryIdentity> {
        (0..2).find_map(|lane| {
            let segment = self.0.lane_segment[lane].load(Ordering::Acquire);
            (segment != current_segment
                && self.0.lane_prepared[lane].load(Ordering::Acquire)
                && self.0.lane_identity[lane].load(Ordering::Acquire) == track
                && self.0.lane_origin[lane].load(Ordering::Acquire) == origin
                && !self.0.ready[lane].is_empty()
                && self.0.lane_segment[lane].load(Ordering::Acquire) == segment)
                .then_some(DeliveryIdentity {
                    track_identity: track,
                    segment_serial: segment,
                    parameter_revision: 0,
                })
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DeliveryIdentity {
    pub track_identity: u64,
    /// Identity of this prepared source segment, independent of transport seeks.
    pub segment_serial: u64,
    pub parameter_revision: u64,
}
impl DeliveryIdentity {
    fn same_segment(self, other: Self) -> bool {
        self.track_identity == other.track_identity && self.segment_serial == other.segment_serial
    }
}

struct Shared {
    free: ArrayQueue<Box<Block>>,
    ready: [ArrayQueue<Box<Block>>; 2],
    lane_identity: [AtomicU64; 2],
    lane_segment: [AtomicU64; 2],
    lane_origin: [AtomicU64; 2],
    lane_prepared: [AtomicBool; 2],
    job: Mutex<Option<Job>>,
    transition: Mutex<Option<(u64, Controls, DeliveryIdentity)>>,
    transition_pending: AtomicBool,
    epoch: AtomicU64,
    next_segment: AtomicU64,
    prepared_epoch: AtomicU64,
    closed: AtomicBool,
    failed: AtomicU64,
    read_ahead: AtomicU64,
    achieved_speed: AtomicU64,
    adapter_bytes: AtomicU64,
    kernel_buffer_bytes: AtomicU64,
    max_step_ns: AtomicU64,
}
impl Shared {
    fn lane_matches(&self, lane: usize, identity: DeliveryIdentity) -> bool {
        self.lane_identity[lane].load(Ordering::Acquire) == identity.track_identity
            && self.lane_segment[lane].load(Ordering::Acquire) == identity.segment_serial
    }
    fn publish_lane(&self, lane: usize, job: &Job) {
        self.lane_prepared[lane].store(false, Ordering::Release);
        self.lane_origin[lane].store(job.origin, Ordering::Release);
        self.lane_identity[lane].store(job.identity.track_identity, Ordering::Release);
        self.lane_segment[lane].store(job.identity.segment_serial, Ordering::Release);
    }
    fn recycle(&self, block: Box<Block>) {
        if let Err(_block) = self.free.push(block) {
            // The free queue can hold every block ever allocated. Exclusive
            // Box ownership makes overflow an internal ownership violation,
            // not backpressure or a recoverable DSP failure.
            std::process::abort();
        }
    }
}

pub struct Worker {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
    next_epoch: u64,
    _reservation: crate::player::streaming::memory::DecodedMemoryReservation,
}
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub achieved_speed: f64,
    pub adapter_bytes: u64,
    pub kernel_buffer_bytes: u64,
    pub max_step_ns: u64,
    pub read_ahead_frames: u64,
}
pub struct Consumer {
    shared: Arc<Shared>,
    channels: usize,
    block: Option<Box<Block>>,
    offset: usize,
    ended: Option<(u64, DeliveryIdentity, f64)>,
}

#[derive(Clone, Copy, Debug)]
pub struct Delivery {
    pub span: Rendered,
    pub identity: DeliveryIdentity,
    pub controls: Controls,
    pub speed: f64,
    pub transitioning: bool,
}
impl Worker {
    pub(super) fn wake(&self) {
        if let Some(handle) = &self.handle {
            handle.thread().unpark();
        }
    }
    pub fn new(rate: u32, channels: usize) -> Result<(Self, Consumer), String> {
        Self::with_thread_init(rate, channels, crate::runtime::audio_thread_init)
    }
    pub fn with_thread_init(
        rate: u32,
        channels: usize,
        init: fn(),
    ) -> Result<(Self, Consumer), String> {
        Self::build(rate, channels, init, None)
    }
    pub(super) fn with_requests(
        rate: u32,
        channels: usize,
        resolver: Box<dyn RequestSource>,
    ) -> Result<(Self, Consumer, Port), String> {
        let (worker, consumer) = Self::build(
            rate,
            channels,
            crate::runtime::audio_thread_init,
            Some(resolver),
        )?;
        let port = Port(Arc::clone(&worker.shared));
        Ok((worker, consumer, port))
    }
    fn build(
        rate: u32,
        channels: usize,
        init: fn(),
        resolver: Option<Box<dyn RequestSource>>,
    ) -> Result<(Self, Consumer), String> {
        if ![44_100, 48_000, 96_000].contains(&rate) || !(1..=2).contains(&channels) {
            return Err("stretch worker supports 44.1/48/96 kHz mono/stereo".into());
        }
        let blocks = (rate as usize * BUFFER_MS).div_ceil(1000 * BLOCK_FRAMES);
        let pool_blocks = if resolver.is_some() {
            blocks * 2
        } else {
            blocks
        };
        let reservation = crate::player::streaming::memory::process_decoded_memory_ledger()
            .try_reserve(
                crate::player::streaming::memory::DecodedMemoryOwner::TimeStretch,
                pool_blocks * (std::mem::size_of::<Block>() + 4 * std::mem::size_of::<usize>())
                    + std::mem::size_of::<Shared>(),
            )
            .map_err(|error| error.to_string())?;
        let shared = Arc::new(Shared {
            free: ArrayQueue::new(pool_blocks),
            ready: [ArrayQueue::new(blocks), ArrayQueue::new(blocks)],
            lane_identity: [AtomicU64::new(0), AtomicU64::new(0)],
            lane_segment: [AtomicU64::new(0), AtomicU64::new(0)],
            lane_origin: [AtomicU64::new(0), AtomicU64::new(0)],
            lane_prepared: [AtomicBool::new(false), AtomicBool::new(false)],
            job: Mutex::new(None),
            transition: Mutex::new(None),
            transition_pending: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            next_segment: AtomicU64::new(0),
            prepared_epoch: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            failed: AtomicU64::new(0),
            read_ahead: AtomicU64::new(0),
            achieved_speed: AtomicU64::new(1.0f64.to_bits()),
            adapter_bytes: AtomicU64::new(0),
            kernel_buffer_bytes: AtomicU64::new(0),
            max_step_ns: AtomicU64::new(0),
        });
        for _ in 0..pool_blocks {
            shared.recycle(Box::new(Block {
                samples: [0.0; BLOCK_FRAMES * 2],
                epoch: 0,
                identity: DeliveryIdentity::default(),
                span: Rendered::default(),
                controls: Controls::default(),
                speed: 1.0,
                transitioning: false,
            }));
        }
        let owner = shared.clone();
        let handle = thread::Builder::new()
            .name("sumi-time-stretch".into())
            .spawn(move || {
                init();
                run(owner, rate, channels, resolver)
            })
            .map_err(|e| e.to_string())?;
        Ok((
            Self {
                shared: shared.clone(),
                handle: Some(handle),
                next_epoch: 0,
                _reservation: reservation,
            },
            Consumer {
                shared,
                channels,
                block: None,
                offset: 0,
                ended: None,
            },
        ))
    }
    /// Control thread only. One latest job, no unbounded command queue.
    pub fn replace(
        &mut self,
        source: Arc<dyn Source>,
        origin: u64,
        controls: Controls,
        identity: DeliveryIdentity,
    ) -> Result<u64, String> {
        let handle = self.handle.as_ref().ok_or("worker closed")?;
        controls.validate().map_err(|e| e.to_string())?;
        self.next_epoch = self.next_epoch.checked_add(1).ok_or("epoch exhausted")?;
        let epoch = self.next_epoch;
        let mut job = self.shared.job.lock();
        *job = Some(Job {
            epoch,
            identity,
            source,
            origin,
            controls,
            fade_in: false,
        });
        self.shared.epoch.store(epoch, Ordering::Release);
        handle.thread().unpark();
        Ok(epoch)
    }
    pub fn ready_blocks(&self, epoch: u64) -> usize {
        if self.shared.prepared_epoch.load(Ordering::Acquire) == epoch
            && self.shared.epoch.load(Ordering::Acquire) == epoch
        {
            self.shared.ready[0].len()
        } else {
            0
        }
    }
    /// Keep queued output and schedule a source-aligned 10 ms overlap after it.
    /// Unlike replace, this never invalidates already committed audio.
    pub fn transition(
        &mut self,
        epoch: u64,
        controls: Controls,
        identity: DeliveryIdentity,
    ) -> Result<(), String> {
        controls.validate().map_err(|error| error.to_string())?;
        let handle = self.handle.as_ref().ok_or("worker closed")?;
        if self.shared.epoch.load(Ordering::Acquire) != epoch {
            return Err("obsolete stretch epoch".into());
        }
        *self.shared.transition.lock() = Some((epoch, controls, identity));
        self.shared
            .transition_pending
            .store(true, Ordering::Release);
        handle.thread().unpark();
        Ok(())
    }
    pub fn capacity_frames(&self) -> usize {
        self.shared.ready[0].capacity() * BLOCK_FRAMES
    }
    pub fn read_ahead(&self) -> u64 {
        self.shared.read_ahead.load(Ordering::Relaxed)
    }
    pub fn metrics(&self) -> Metrics {
        Metrics {
            achieved_speed: f64::from_bits(self.shared.achieved_speed.load(Ordering::Relaxed)),
            adapter_bytes: self.shared.adapter_bytes.load(Ordering::Relaxed),
            kernel_buffer_bytes: self.shared.kernel_buffer_bytes.load(Ordering::Relaxed),
            max_step_ns: self.shared.max_step_ns.load(Ordering::Relaxed),
            read_ahead_frames: self.shared.read_ahead.load(Ordering::Relaxed),
        }
    }
    pub fn failed(&self, epoch: u64) -> bool {
        self.shared.failed.load(Ordering::Acquire) == epoch
    }
    pub fn shutdown(&mut self) -> Result<(), String> {
        self.shared.closed.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let result = handle.join();
            self.shared.job.lock().take();
            result.map_err(|_| "stretch worker panicked")?;
        }
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        // This owner must be dropped off realtime (as existing player workers are).
        let _ = self.shutdown();
    }
}
impl Consumer {
    /// Catch up a late entry without replacing the worker's preparation. Drain
    /// at most one queue capacity; the callback never waits for new output.
    pub(super) fn align_to(
        &mut self,
        epoch: u64,
        identity: DeliveryIdentity,
        source_frame: u64,
    ) -> bool {
        if self.shared.epoch.load(Ordering::Acquire) != epoch {
            return false;
        }
        let lane = usize::from(self.shared.lane_matches(1, identity));
        for _ in 0..=self.shared.ready[lane].capacity() {
            if self.block.is_none() {
                self.block = self.shared.ready[lane].pop();
                self.offset = 0;
            }
            let Some(block) = &self.block else {
                return false;
            };
            if block.epoch > epoch {
                return false;
            }
            if block.epoch == epoch && block.identity.same_segment(identity) {
                let target = source_frame as f64;
                if target < block.span.source_start {
                    return false;
                }
                if target < block.span.source_end && block.span.frames > 0 {
                    self.offset = (((target - block.span.source_start)
                        / (block.span.source_end - block.span.source_start)
                        * block.span.frames as f64)
                        .ceil() as usize)
                        .max(self.offset);
                    if self.offset < block.span.frames {
                        self.ended = None;
                        return self.shared.epoch.load(Ordering::Acquire) == epoch;
                    }
                }
            }
            if let Some(block) = self.block.take() {
                self.shared.recycle(block);
            }
            self.offset = 0;
        }
        false
    }

    /// Callback-sized bounded reads; never executes kernel work or wakes a thread.
    pub fn read(&mut self, epoch: u64, identity: DeliveryIdentity, output: &mut [f64]) -> Rendered {
        self.read_impl(epoch, identity, output, true).span
    }

    /// Return one parameter interval so clocks never extrapolate a mixed rate.
    pub fn read_next(
        &mut self,
        epoch: u64,
        identity: DeliveryIdentity,
        output: &mut [f64],
    ) -> Delivery {
        self.read_impl(epoch, identity, output, false)
    }

    fn read_impl(
        &mut self,
        epoch: u64,
        identity: DeliveryIdentity,
        output: &mut [f64],
        strict: bool,
    ) -> Delivery {
        let mut result = Rendered::default();
        let mut delivery = Delivery {
            span: result,
            identity,
            controls: Controls::default(),
            speed: 1.0,
            transitioning: false,
        };
        let matches = |candidate: DeliveryIdentity| {
            candidate.track_identity == identity.track_identity
                && candidate.segment_serial == identity.segment_serial
                && (!strict || candidate.parameter_revision == identity.parameter_revision)
        };
        if epoch != self.shared.epoch.load(Ordering::Acquire)
            || !output.len().is_multiple_of(self.channels)
        {
            return delivery;
        }
        if let Some((ended_epoch, ended_identity, position)) = self.ended {
            if ended_epoch == epoch && matches(ended_identity) {
                delivery.span = Rendered {
                    eof: true,
                    source_start: position,
                    source_end: position,
                    ..result
                };
                return delivery;
            }
            self.ended = None;
        }
        // Bound stale draining by the pool capacity even if a replacement races.
        let lane = usize::from(!strict && self.shared.lane_matches(1, identity));
        for _ in 0..=self.shared.ready[lane].capacity() {
            if self.block.as_ref().is_some_and(|block| {
                block.epoch < epoch || (block.epoch == epoch && !matches(block.identity))
            }) {
                if let Some(block) = self.block.take() {
                    self.shared.recycle(block);
                }
                self.offset = 0;
            }
            if self.block.is_none() {
                self.block = self.shared.ready[lane].pop();
                self.offset = 0;
            }
            let Some(block) = &self.block else { break };
            if block.epoch < epoch {
                continue;
            }
            if block.epoch > epoch || !matches(block.identity) {
                break;
            }
            if !strict
                && result.frames > 0
                && (block.identity != delivery.identity
                    || block.transitioning != delivery.transitioning)
            {
                break;
            }
            delivery.identity = block.identity;
            delivery.controls = block.controls;
            delivery.speed = block.speed;
            delivery.transitioning = block.transitioning;
            let take =
                (block.span.frames - self.offset).min(output.len() / self.channels - result.frames);
            let position = |offset: usize| {
                if block.span.frames == 0 {
                    block.span.source_end
                } else {
                    block.span.source_start
                        + (block.span.source_end - block.span.source_start) * offset as f64
                            / block.span.frames as f64
                }
            };
            if result.frames == 0 {
                result.source_start = position(self.offset);
            }
            output[result.frames * self.channels..(result.frames + take) * self.channels]
                .copy_from_slice(
                    &block.samples
                        [self.offset * self.channels..(self.offset + take) * self.channels],
                );
            self.offset += take;
            result.frames += take;
            result.source_end = position(self.offset);
            if self.offset == block.span.frames {
                result.eof = block.span.eof;
                if let Some(block) = self.block.take() {
                    self.shared.recycle(block);
                }
                self.offset = 0;
            }
            if result.eof || result.frames == output.len() / self.channels {
                break;
            }
        }
        if self.shared.epoch.load(Ordering::Acquire) != epoch {
            output[..result.frames * self.channels].fill(0.0);
            delivery.span = Rendered::default();
            return delivery;
        }
        if result.eof {
            self.ended = Some((epoch, delivery.identity, result.source_end));
        }
        delivery.span = result;
        delivery
    }
}

struct Engine {
    job: Job,
    stream: TransitionStream,
    pending: Option<Box<Block>>,
    ended: bool,
    lane: usize,
}
impl Engine {
    fn new(job: Job, rate: u32, channels: usize, lane: usize) -> Result<Self, String> {
        let mut stream = TransitionStream::new(
            rate,
            channels,
            if job.fade_in {
                Controls::default()
            } else {
                job.controls
            },
            job.origin,
        )
        .map_err(|error| error.to_string())?;
        if job.fade_in {
            stream
                .transition(job.controls)
                .map_err(|error| error.to_string())?;
        }
        Ok(Self {
            job,
            stream,
            pending: None,
            ended: false,
            lane,
        })
    }
    fn clear(&mut self, shared: &Shared) {
        shared.lane_prepared[self.lane].store(false, Ordering::Release);
        if let Some(block) = self.pending.take() {
            shared.recycle(block);
        }
        while let Some(block) = shared.ready[self.lane].pop() {
            shared.recycle(block);
        }
        shared.lane_identity[self.lane].store(0, Ordering::Release);
    }
    fn metrics(&self, shared: &Shared) {
        shared
            .achieved_speed
            .store(self.stream.speed().to_bits(), Ordering::Relaxed);
        shared
            .max_step_ns
            .fetch_max(self.stream.max_step_ns(), Ordering::Relaxed);
        shared
            .read_ahead
            .store(self.stream.source_cursor(), Ordering::Relaxed);
    }
    fn step(&mut self, shared: &Shared, channels: usize) -> Result<bool, String> {
        if self.ended || shared.ready[self.lane].is_full() {
            return Ok(false);
        }
        if self.pending.is_none() {
            self.pending = shared.free.pop();
            if let Some(block) = &mut self.pending {
                block.epoch = self.job.epoch;
                block.identity = self.job.identity;
                block.span = Rendered::default();
                block.controls = self.job.controls;
                block.speed = self.stream.speed();
                block.transitioning = self.stream.transitioning();
            }
        }
        let Some(block) = &mut self.pending else {
            return Ok(false);
        };
        let start = block.span.frames;
        let span = self
            .stream
            .render(
                self.job.source.as_ref(),
                &mut block.samples[start * channels..BLOCK_FRAMES * channels],
            )
            .map_err(|error| error.to_string())?;
        if start == 0 {
            block.span.source_start = span.source_start;
            if span.frames > 0 {
                block.identity = self.job.identity;
                block.controls = self.job.controls;
                block.speed = self.stream.speed();
                block.transitioning = self.stream.transitioning();
            }
        }
        block.span.frames += span.frames;
        block.span.source_end = span.source_end;
        block.span.eof = span.eof;
        if span.eof || block.span.frames == BLOCK_FRAMES {
            if let Some(block) = self.pending.take()
                && let Err(block) = shared.ready[self.lane].push(block)
            {
                self.pending = Some(block);
            }
            self.ended = span.eof;
            if self.ended || shared.ready[self.lane].len() >= shared.ready[self.lane].capacity() / 2
            {
                shared.lane_prepared[self.lane].store(true, Ordering::Release);
            }
        }
        self.metrics(shared);
        Ok(!span.stalled)
    }
}

fn run(
    shared: Arc<Shared>,
    rate: u32,
    channels: usize,
    mut resolver: Option<Box<dyn RequestSource>>,
) {
    let mut active: Option<Engine> = None;
    let mut staged: Option<Engine> = None;
    while !shared.closed.load(Ordering::Acquire) {
        if let Some(request) = resolver.as_mut().and_then(|resolver| resolver.poll()) {
            match request {
                Request::Adopt {
                    epoch,
                    identity,
                    controls,
                    source,
                } => {
                    if epoch == shared.epoch.load(Ordering::Acquire)
                        && staged.as_ref().is_some_and(|engine| {
                            engine.job.epoch == epoch && engine.job.identity.same_segment(identity)
                        })
                    {
                        if let Some(mut previous) = active.take() {
                            previous.clear(&shared);
                        }
                        active = staged.take();
                        let engine = active.as_mut().expect("adopted prepared segment");
                        engine.job.source = source;
                        *shared.transition.lock() = Some((epoch, controls, identity));
                        shared.transition_pending.store(true, Ordering::Release);
                    } else {
                        shared.failed.store(epoch, Ordering::Release);
                    }
                }
                Request::Replace {
                    epoch,
                    identity,
                    controls,
                    origin,
                    source,
                    fade_in,
                } => {
                    if shared.epoch.load(Ordering::Acquire) == epoch {
                        *shared.job.lock() = Some(Job {
                            epoch,
                            identity,
                            controls,
                            origin,
                            source,
                            fade_in,
                        });
                    }
                }
                Request::Transition {
                    epoch,
                    identity,
                    controls,
                } => {
                    *shared.transition.lock() = Some((epoch, controls, identity));
                    shared.transition_pending.store(true, Ordering::Release);
                }
                Request::Idle { epoch } => {
                    if shared.epoch.load(Ordering::Acquire) == epoch {
                        shared.job.lock().take();
                    }
                }
                Request::Failed { epoch } => {
                    shared.failed.store(epoch, Ordering::Release);
                }
            }
        }
        let requested = shared.epoch.load(Ordering::Acquire);
        if active
            .as_ref()
            .is_none_or(|engine| engine.job.epoch != requested)
        {
            if let Some(mut engine) = active.take() {
                engine.clear(&shared);
            }
            if let Some(mut engine) = staged.take() {
                engine.clear(&shared);
            }
            let job = shared.job.lock().take();
            if let Some(job) = job {
                let epoch = job.epoch;
                match Engine::new(job, rate, channels, 0) {
                    Ok(engine) => {
                        shared.publish_lane(0, &engine.job);
                        shared.prepared_epoch.store(epoch, Ordering::Release);
                        engine.metrics(&shared);
                        active = Some(engine);
                    }
                    Err(_) => {
                        shared.failed.store(epoch, Ordering::Release);
                    }
                }
            }
        }
        if let Some(resolver) = resolver.as_ref()
            && staged
                .as_ref()
                .is_some_and(|engine| !resolver.successor_current(engine.job.identity))
            && let Some(mut previous) = staged.take()
        {
            previous.clear(&shared);
        }
        let Some(engine) = active.as_mut() else {
            if resolver
                .as_ref()
                .is_some_and(|resolver| resolver.needs_poll())
            {
                thread::park_timeout(Duration::from_millis(10));
            } else {
                thread::park();
            }
            continue;
        };
        if engine.pending.is_none()
            && !engine.stream.transitioning()
            && shared.transition_pending.load(Ordering::Acquire)
        {
            let request = {
                let mut slot = shared.transition.lock();
                shared.transition_pending.store(false, Ordering::Release);
                slot.take()
            };
            if let Some((epoch, controls, identity)) = request
                && epoch == engine.job.epoch
                && identity.same_segment(engine.job.identity)
            {
                if engine.job.controls == controls {
                    engine.job.identity = identity;
                } else if engine.stream.transition(controls).is_err() {
                    shared.failed.store(epoch, Ordering::Release);
                    engine.ended = true;
                } else {
                    engine.job.identity = identity;
                    engine.job.controls = controls;
                }
            }
        }
        if staged.is_none()
            && (engine.ended
                || shared.ready[engine.lane].len() >= shared.ready[engine.lane].capacity() / 2)
            && let Some(Request::Replace {
                epoch,
                identity,
                controls,
                origin,
                source,
                fade_in,
            }) = resolver.as_mut().and_then(|resolver| {
                resolver.successor(
                    shared
                        .next_segment
                        .fetch_add(1, Ordering::Relaxed)
                        .wrapping_add(1),
                )
            })
            && epoch == requested
        {
            let job = Job {
                epoch,
                identity,
                controls,
                origin,
                source,
                fade_in,
            };
            if let Ok(next) = Engine::new(job, rate, channels, 1 - engine.lane) {
                shared.publish_lane(next.lane, &next.job);
                staged = Some(next);
            }
        }
        // Include current fade and staged successor in the simultaneous peak.
        shared.adapter_bytes.fetch_max(
            (engine.stream.adapter_bytes()
                + staged
                    .as_ref()
                    .map_or(0, |next| next.stream.adapter_bytes())) as u64,
            Ordering::Relaxed,
        );
        shared.kernel_buffer_bytes.fetch_max(
            (engine.stream.kernel_buffer_bytes()
                + staged
                    .as_ref()
                    .map_or(0, |next| next.stream.kernel_buffer_bytes())) as u64,
            Ordering::Relaxed,
        );
        let next = if staged
            .as_ref()
            .is_some_and(|next| !next.ended && !shared.ready[next.lane].is_full())
            && (engine.ended
                || shared.ready[engine.lane].len() >= shared.ready[engine.lane].capacity() / 2)
        {
            staged.as_mut().expect("staged lane")
        } else {
            engine
        };
        match next.step(&shared, channels) {
            Ok(true) => {}
            Ok(false) => {
                if resolver.is_none() && next.ended {
                    thread::park();
                } else {
                    thread::park_timeout(Duration::from_millis(1));
                }
            }
            Err(_) => {
                shared.failed.store(next.job.epoch, Ordering::Release);
                next.ended = true;
            }
        }
    }
}

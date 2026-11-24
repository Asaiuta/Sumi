//! Bounded worker experiment. No production playback clocks or window ownership.
use super::{
    allocations,
    stream::{Controls, Rendered, Source, Stream},
};
use crossbeam::queue::ArrayQueue;
use parking_lot::Mutex;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const BLOCK_FRAMES: usize = 256;
pub const BUFFER_MS: usize = 200;

struct Block {
    samples: [f64; BLOCK_FRAMES * 2],
    epoch: u64,
    span: Rendered,
}
struct Job {
    epoch: u64,
    controls: Controls,
    origin: u64,
    source: Arc<dyn Source>,
}
struct Shared {
    free: ArrayQueue<Box<Block>>,
    ready: ArrayQueue<Box<Block>>,
    job: Mutex<Option<Job>>,
    epoch: AtomicU64,
    prepared_epoch: AtomicU64,
    closed: AtomicBool,
    failed: AtomicU64,
    read_ahead: AtomicU64,
    constructor_heap: AtomicU64,
    processing_allocations: AtomicU64,
    processing_frees: AtomicU64,
    achieved_speed: AtomicU64,
    adapter_bytes: AtomicU64,
    max_step_ns: AtomicU64,
}
impl Shared {
    fn recycle(&self, block: Box<Block>) {
        // Every block is in exactly one of free, ready, consumer or worker.
        // Returning one therefore always has room; no drop/free on the callback.
        assert!(
            self.free.push(block).is_ok(),
            "audio pool ownership violated"
        );
    }
}

pub struct Worker {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
    next_epoch: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub retained_heap_bytes: u64,
    pub allocations: u64,
    pub frees: u64,
    pub achieved_speed: f64,
    pub adapter_bytes: u64,
    pub max_step_ns: u64,
}
pub struct Consumer {
    shared: Arc<Shared>,
    channels: usize,
    block: Option<Box<Block>>,
    offset: usize,
    ended: Option<(u64, f64)>,
}
impl Worker {
    pub fn new(rate: u32, channels: usize) -> Result<(Self, Consumer), String> {
        Self::with_thread_init(rate, channels, || {})
    }
    pub fn with_thread_init(
        rate: u32,
        channels: usize,
        init: fn(),
    ) -> Result<(Self, Consumer), String> {
        if ![44_100, 48_000, 96_000].contains(&rate) || !(1..=2).contains(&channels) {
            return Err("stretch worker supports 44.1/48/96 kHz mono/stereo".into());
        }
        let blocks = (rate as usize * BUFFER_MS).div_ceil(1000 * BLOCK_FRAMES);
        let shared = Arc::new(Shared {
            free: ArrayQueue::new(blocks),
            ready: ArrayQueue::new(blocks),
            job: Mutex::new(None),
            epoch: AtomicU64::new(0),
            prepared_epoch: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            failed: AtomicU64::new(0),
            read_ahead: AtomicU64::new(0),
            constructor_heap: AtomicU64::new(0),
            processing_allocations: AtomicU64::new(0),
            processing_frees: AtomicU64::new(0),
            achieved_speed: AtomicU64::new(1.0f64.to_bits()),
            adapter_bytes: AtomicU64::new(0),
            max_step_ns: AtomicU64::new(0),
        });
        for _ in 0..blocks {
            shared.recycle(Box::new(Block {
                samples: [0.0; BLOCK_FRAMES * 2],
                epoch: 0,
                span: Rendered::default(),
            }));
        }
        let owner = shared.clone();
        let handle = thread::Builder::new()
            .name("sumi-stretch-screen".into())
            .spawn(move || {
                init();
                run(owner, rate, channels)
            })
            .map_err(|e| e.to_string())?;
        Ok((
            Self {
                shared: shared.clone(),
                handle: Some(handle),
                next_epoch: 0,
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
    ) -> Result<u64, String> {
        let handle = self.handle.as_ref().ok_or("worker closed")?;
        controls.validate().map_err(|e| e.to_string())?;
        self.next_epoch = self.next_epoch.checked_add(1).ok_or("epoch exhausted")?;
        let epoch = self.next_epoch;
        let mut job = self.shared.job.lock();
        *job = Some(Job {
            epoch,
            source,
            origin,
            controls,
        });
        self.shared.epoch.store(epoch, Ordering::Release);
        handle.thread().unpark();
        Ok(epoch)
    }
    pub fn ready_blocks(&self, epoch: u64) -> usize {
        if self.shared.prepared_epoch.load(Ordering::Acquire) == epoch
            && self.shared.epoch.load(Ordering::Acquire) == epoch
        {
            self.shared.ready.len()
        } else {
            0
        }
    }
    pub fn capacity_frames(&self) -> usize {
        self.shared.ready.capacity() * BLOCK_FRAMES
    }
    pub fn read_ahead(&self) -> u64 {
        self.shared.read_ahead.load(Ordering::Relaxed)
    }
    pub fn metrics(&self) -> Metrics {
        Metrics {
            retained_heap_bytes: self.shared.constructor_heap.load(Ordering::Relaxed),
            allocations: self.shared.processing_allocations.load(Ordering::Relaxed),
            frees: self.shared.processing_frees.load(Ordering::Relaxed),
            achieved_speed: f64::from_bits(self.shared.achieved_speed.load(Ordering::Relaxed)),
            adapter_bytes: self.shared.adapter_bytes.load(Ordering::Relaxed),
            max_step_ns: self.shared.max_step_ns.load(Ordering::Relaxed),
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
    /// Callback-sized bounded reads; never executes kernel work or wakes a thread.
    pub fn read(&mut self, epoch: u64, output: &mut [f64]) -> Rendered {
        let mut result = Rendered::default();
        if epoch != self.shared.epoch.load(Ordering::Acquire)
            || !output.len().is_multiple_of(self.channels)
        {
            return result;
        }
        if let Some((ended_epoch, position)) = self.ended {
            if ended_epoch == epoch {
                return Rendered {
                    eof: true,
                    source_start: position,
                    source_end: position,
                    ..result
                };
            }
            self.ended = None;
        }
        // Bound stale draining by the pool capacity even if a replacement races.
        for _ in 0..=self.shared.ready.capacity() {
            if self.block.as_ref().is_some_and(|b| b.epoch < epoch) {
                self.shared
                    .recycle(self.block.take().expect("present block"));
                self.offset = 0;
            }
            if self.block.is_none() {
                self.block = self.shared.ready.pop();
                self.offset = 0;
            }
            let Some(block) = &self.block else { break };
            if block.epoch < epoch {
                continue;
            }
            if block.epoch > epoch {
                break;
            }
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
                self.shared
                    .recycle(self.block.take().expect("consumed block"));
                self.offset = 0;
            }
            if result.eof || result.frames == output.len() / self.channels {
                break;
            }
        }
        if self.shared.epoch.load(Ordering::Acquire) != epoch {
            output[..result.frames * self.channels].fill(0.0);
            return Rendered::default();
        }
        if result.eof {
            self.ended = Some((epoch, result.source_end));
        }
        result
    }
}

fn run(shared: Arc<Shared>, rate: u32, channels: usize) {
    let mut active: Option<(Job, Stream)> = None;
    let mut pending: Option<Box<Block>> = None;
    while !shared.closed.load(Ordering::Acquire) {
        let requested = shared.epoch.load(Ordering::Acquire);
        if active
            .as_ref()
            .is_none_or(|(job, _)| job.epoch != requested)
        {
            if let Some(block) = pending.take() {
                shared.recycle(block);
            }
            active = None;
            // Only the non-realtime worker and control thread touch this mutex.
            let job = shared.job.lock().take();
            if let Some(job) = job {
                // Drain obsolete blocks off realtime so a paused callback cannot
                // prevent a new epoch from prebuffering.
                while let Some(block) = shared.ready.pop() {
                    shared.recycle(block);
                }
                let before = allocations::snapshot();
                let created = Stream::new(rate, channels, job.controls, job.origin);
                let after = allocations::snapshot();
                shared.constructor_heap.store(
                    ((after.allocated_bytes - before.allocated_bytes)
                        - (after.freed_bytes - before.freed_bytes)) as u64,
                    Ordering::Relaxed,
                );
                match created {
                    Ok(stream) => {
                        shared.prepared_epoch.store(job.epoch, Ordering::Release);
                        shared
                            .achieved_speed
                            .store(stream.speed().to_bits(), Ordering::Relaxed);
                        shared
                            .adapter_bytes
                            .store(stream.adapter_bytes() as u64, Ordering::Relaxed);
                        active = Some((job, stream));
                    }
                    Err(_) => {
                        shared.failed.store(job.epoch, Ordering::Release);
                    }
                }
            }
        }
        let Some((job, stream)) = &mut active else {
            // Only a new control job or shutdown can make an idle worker useful.
            // Both unpark it; the stored wake token avoids a lost notification.
            thread::park();
            continue;
        };
        if pending.is_none() {
            pending = shared.free.pop();
            if let Some(block) = &mut pending {
                block.epoch = job.epoch;
                block.span = Rendered::default();
            }
        }
        let Some(block) = &mut pending else {
            thread::park_timeout(Duration::from_millis(1));
            continue;
        };
        let start = block.span.frames;
        let before = allocations::snapshot();
        let rendered = stream.render(
            job.source.as_ref(),
            &mut block.samples[start * channels..BLOCK_FRAMES * channels],
        );
        let after = allocations::snapshot();
        shared
            .max_step_ns
            .store(stream.max_step_ns, Ordering::Relaxed);
        shared.processing_allocations.fetch_add(
            (after.allocations - before.allocations) as u64,
            Ordering::Relaxed,
        );
        shared.processing_frees.fetch_add(
            (after.deallocations - before.deallocations) as u64,
            Ordering::Relaxed,
        );
        match rendered {
            Ok(span) => {
                if start == 0 {
                    block.span.source_start = span.source_start;
                }
                block.span.frames += span.frames;
                block.span.source_end = span.source_end;
                block.span.eof = span.eof;
                shared
                    .read_ahead
                    .store(stream.source_cursor(), Ordering::Relaxed);
                if span.eof || block.span.frames == BLOCK_FRAMES {
                    let block = pending.take().expect("filled block");
                    assert!(
                        shared.ready.push(block).is_ok(),
                        "ready pool ownership violated"
                    );
                    if span.eof {
                        // Finished jobs park until replacement, without repeated EOF blocks.
                        while !shared.closed.load(Ordering::Acquire)
                            && shared.epoch.load(Ordering::Acquire) == job.epoch
                        {
                            thread::park();
                        }
                    }
                } else if span.stalled {
                    thread::park_timeout(Duration::from_millis(1));
                }
            }
            Err(_) => {
                shared.failed.store(job.epoch, Ordering::Release);
                active = None;
            }
        }
    }
}

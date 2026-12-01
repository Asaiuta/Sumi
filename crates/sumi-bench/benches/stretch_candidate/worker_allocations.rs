//! Worker-thread allocation counts from the init callback through TLS teardown.
use super::allocations;
use std::sync::atomic::{AtomicU64, Ordering};

static ALLOCATIONS_AT_START: AtomicU64 = AtomicU64::new(0);
static FREES_AT_START: AtomicU64 = AtomicU64::new(0);
static BYTES_AT_START: AtomicU64 = AtomicU64::new(0);
static FREED_BYTES_AT_START: AtomicU64 = AtomicU64::new(0);
static ALLOCATIONS_AT_END: AtomicU64 = AtomicU64::new(0);
static FREES_AT_END: AtomicU64 = AtomicU64::new(0);
static BYTES_AT_END: AtomicU64 = AtomicU64::new(0);
static FREED_BYTES_AT_END: AtomicU64 = AtomicU64::new(0);

struct Finalizer;

impl Drop for Finalizer {
    fn drop(&mut self) {
        let snapshot = allocations::snapshot();
        ALLOCATIONS_AT_END.store(snapshot.allocations as u64, Ordering::Relaxed);
        FREES_AT_END.store(snapshot.deallocations as u64, Ordering::Relaxed);
        BYTES_AT_END.store(snapshot.allocated_bytes as u64, Ordering::Relaxed);
        FREED_BYTES_AT_END.store(snapshot.freed_bytes as u64, Ordering::Relaxed);
    }
}

thread_local! {
    static FINALIZER: Finalizer = const { Finalizer };
}

pub struct Metrics {
    pub allocations: u64,
    pub frees: u64,
    pub allocated_bytes: u64,
    pub freed_bytes: u64,
}

pub fn reset() {
    ALLOCATIONS_AT_START.store(0, Ordering::Relaxed);
    FREES_AT_START.store(0, Ordering::Relaxed);
    BYTES_AT_START.store(0, Ordering::Relaxed);
    FREED_BYTES_AT_START.store(0, Ordering::Relaxed);
    ALLOCATIONS_AT_END.store(0, Ordering::Relaxed);
    FREES_AT_END.store(0, Ordering::Relaxed);
    BYTES_AT_END.store(0, Ordering::Relaxed);
    FREED_BYTES_AT_END.store(0, Ordering::Relaxed);
}

pub fn init() {
    let snapshot = allocations::snapshot();
    ALLOCATIONS_AT_START.store(snapshot.allocations as u64, Ordering::Relaxed);
    FREES_AT_START.store(snapshot.deallocations as u64, Ordering::Relaxed);
    BYTES_AT_START.store(snapshot.allocated_bytes as u64, Ordering::Relaxed);
    FREED_BYTES_AT_START.store(snapshot.freed_bytes as u64, Ordering::Relaxed);
    FINALIZER.with(|_| {});
}

pub fn init_audio_thread() {
    sumi_application::runtime::audio_thread_init();
    init();
}

pub fn snapshot() -> Metrics {
    Metrics {
        allocations: ALLOCATIONS_AT_END
            .load(Ordering::Relaxed)
            .saturating_sub(ALLOCATIONS_AT_START.load(Ordering::Relaxed)),
        frees: FREES_AT_END
            .load(Ordering::Relaxed)
            .saturating_sub(FREES_AT_START.load(Ordering::Relaxed)),
        allocated_bytes: BYTES_AT_END
            .load(Ordering::Relaxed)
            .saturating_sub(BYTES_AT_START.load(Ordering::Relaxed)),
        freed_bytes: FREED_BYTES_AT_END
            .load(Ordering::Relaxed)
            .saturating_sub(FREED_BYTES_AT_START.load(Ordering::Relaxed)),
    }
}

//! Benchmark/test observer, active in release too. Counters are thread-local;
//! production never installs this allocator.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

#[derive(Clone, Copy, Default, Debug)]
pub struct Snapshot {
    pub allocations: usize,
    pub deallocations: usize,
    pub allocated_bytes: usize,
    pub freed_bytes: usize,
}

thread_local! {
    static COUNTS: Cell<Snapshot> = const { Cell::new(Snapshot {
        allocations: 0, deallocations: 0, allocated_bytes: 0, freed_bytes: 0,
    }) };
}

pub fn snapshot() -> Snapshot {
    COUNTS.with(Cell::get)
}

fn event(allocated: Option<usize>, freed: Option<usize>) {
    let _ = COUNTS.try_with(|counts| {
        let mut value = counts.get();
        if let Some(bytes) = allocated {
            value.allocations += 1;
            value.allocated_bytes += bytes;
        }
        if let Some(bytes) = freed {
            value.deallocations += 1;
            value.freed_bytes += bytes;
        }
        counts.set(value);
    });
}

pub struct Observer;

// SAFETY: forwards the original pointer/layout contract to System. Observation
// only updates non-allocating thread-local Cells, including during teardown.
unsafe impl GlobalAlloc for Observer {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: original valid layout from the caller.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            event(Some(layout.size()), None);
        }
        ptr
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: original valid layout from the caller.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            event(Some(layout.size()), None);
        }
        ptr
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: original live allocation and requested size from the caller.
        let result = unsafe { System.realloc(ptr, layout, size) };
        if !result.is_null() {
            event(Some(size), Some(layout.size()));
        }
        result
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        event(None, Some(layout.size()));
        // SAFETY: original live allocation and matching layout from the caller.
        unsafe { System.dealloc(ptr, layout) };
    }
}

pub fn assert_unchanged(before: Snapshot) {
    let after = snapshot();
    assert_eq!(
        after.allocations, before.allocations,
        "processing allocated"
    );
    assert_eq!(
        after.deallocations, before.deallocations,
        "processing freed memory"
    );
}

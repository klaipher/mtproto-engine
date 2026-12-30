#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};

static LIVE: AtomicIsize = AtomicIsize::new(0);
/// The highest `LIVE` since the last `HeapProbe::start` (only while counting).
static PEAK: AtomicIsize = AtomicIsize::new(0);
/// Allocations (`alloc`, `alloc_zeroed`, a `realloc` that grows) and their bytes, while counting.
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED: AtomicU64 = AtomicU64::new(0);
/// Off in the processes whose cost the bench measures: every allocation on every engine thread would
/// otherwise update one shared counter, which the app does not.
static COUNTING: AtomicBool = AtomicBool::new(true);

pub fn stop_counting() {
    COUNTING.store(false, Ordering::Relaxed);
}

pub fn start_counting() {
    COUNTING.store(true, Ordering::Relaxed);
}

fn count(delta: isize) {
    if COUNTING.load(Ordering::Relaxed) {
        let live = LIVE.fetch_add(delta, Ordering::Relaxed) + delta;
        if delta > 0 {
            PEAK.fetch_max(live, Ordering::Relaxed);
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED.fetch_add(delta as u64, Ordering::Relaxed);
        }
    }
}

pub struct CountingAlloc;

// SAFETY: every call goes to the system allocator as it came; only counters are touched besides.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's layout, passed on to the system allocator as it came
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            count(layout.size() as isize);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's layout, passed on to the system allocator as it came
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            count(layout.size() as isize);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` was allocated here, by the system allocator, with this layout
        unsafe { System.dealloc(pointer, layout) };
        count(-(layout.size() as isize));
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `pointer`, `layout` and `new_size` are the caller's, under GlobalAlloc's own contract
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            count(new_size as isize - layout.size() as isize);
        }
        moved
    }
}

pub fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed).max(0) as usize
}

/// What one stretch of single-threaded code allocated: how many allocations, their bytes, and the
/// most it held at once above what was live when the probe started. Counting must be on.
pub struct HeapProbe {
    live: isize,
    allocations: u64,
    allocated: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapUse {
    pub allocations: u64,
    pub allocated: u64,
    pub peak: u64,
}

impl HeapProbe {
    pub fn start() -> Self {
        let live = LIVE.load(Ordering::Relaxed);
        PEAK.store(live, Ordering::Relaxed);
        Self { live, allocations: ALLOCATIONS.load(Ordering::Relaxed), allocated: ALLOCATED.load(Ordering::Relaxed) }
    }

    pub fn finish(self) -> HeapUse {
        HeapUse {
            allocations: ALLOCATIONS.load(Ordering::Relaxed) - self.allocations,
            allocated: ALLOCATED.load(Ordering::Relaxed) - self.allocated,
            peak: (PEAK.load(Ordering::Relaxed) - self.live).max(0) as u64,
        }
    }
}

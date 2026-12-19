#![allow(unsafe_code)]

//! Zero-overhead opt-in counting allocator for local benchmarks (`crates/gary/benches/`).
//!
//! Only active in binaries that explicitly install [`CountingAlloc`] as `#[global_allocator]`.
//! Not installed by the shipped `gary` binary.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static DEALLOC_COUNT: AtomicU64 = AtomicU64::new(0);

/// Snapshot of cumulative heap allocation counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocSnapshot {
    pub alloc_count: u64,
    pub alloc_bytes: u64,
    pub dealloc_count: u64,
}

impl AllocSnapshot {
    /// Returns the delta `(self - earlier)` with saturating subtraction.
    #[must_use]
    pub const fn delta_since(self, earlier: Self) -> Self {
        Self {
            alloc_count: self.alloc_count.saturating_sub(earlier.alloc_count),
            alloc_bytes: self.alloc_bytes.saturating_sub(earlier.alloc_bytes),
            dealloc_count: self.dealloc_count.saturating_sub(earlier.dealloc_count),
        }
    }
}

/// Reads the current cumulative allocation counters.
#[must_use]
pub fn snapshot() -> AllocSnapshot {
    AllocSnapshot {
        alloc_count: ALLOC_COUNT.load(Ordering::Relaxed),
        alloc_bytes: ALLOC_BYTES.load(Ordering::Relaxed),
        dealloc_count: DEALLOC_COUNT.load(Ordering::Relaxed),
    }
}

/// Current process resident set size (RSS) in bytes via `mach_task_basic_info` / `getrusage`.
#[must_use]
pub fn peak_rss_bytes() -> u64 {
    // SAFETY: `rusage` is a plain C struct of integers; zeroed initialization and `getrusage`
    // with `RUSAGE_SELF` writing into a valid `&mut rusage` is always memory-safe.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) == 0 {
            // On macOS `ru_maxrss` is reported in bytes.
            usage.ru_maxrss.max(0) as u64
        } else {
            0
        }
    }
}

/// Counting wrapper around [`std::alloc::System`].
pub struct CountingAlloc;

// SAFETY: Every method delegates directly to `std::alloc::System` with identical invariants and
// layout arguments while updating lock-free relaxed atomic counters.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: Caller upholds `GlobalAlloc::alloc` preconditions; forwarded to `System`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: Caller upholds `GlobalAlloc::alloc_zeroed` preconditions; forwarded to `System`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        // SAFETY: Caller upholds `GlobalAlloc::realloc` preconditions; forwarded to `System`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        // SAFETY: Caller upholds `GlobalAlloc::dealloc` preconditions; forwarded to `System`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

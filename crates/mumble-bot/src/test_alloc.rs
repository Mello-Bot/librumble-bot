//! A counting global allocator for the unit tests: the proof that the voice hot path allocates nothing.
//!
//! Every unit test of the crate runs with it. [`allocations_in`] counts the allocations and reallocations the current
//! thread makes while a closure runs; the flag and the counter are thread-local and `const`-initialised, so counting
//! never allocates, and the other test threads are not counted. For a test that does not count, the cost is one
//! thread-local read per allocation. The closures measured never print, since printing allocates.
//!
//! What the count cannot see: libopus allocates (if at all) through C `malloc`, which a Rust global allocator never
//! sees. The proof covers the Rust heap.
//!
//! The pattern is that of librumble's `tests/alloc_free_voice.rs`.

#![expect(
    unsafe_code,
    reason = "GlobalAlloc is an unsafe trait; each method forwards its caller's arguments to System unchanged"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

fn note_allocation() {
    // `try_with`: during thread teardown the slots may be gone; nothing is measured then.
    let armed = ARMED.try_with(Cell::get).unwrap_or(false);
    if armed {
        let _ = COUNT.try_with(|count| count.set(count.get().wrapping_add(1)));
    }
}

// SAFETY: every method delegates to `System` unchanged; the bookkeeping touches only `const` thread-locals of
// `Cell`s, which neither allocate nor have destructors.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_allocation();
        // SAFETY: forwarded with the caller's guarantees.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_allocation();
        // SAFETY: forwarded with the caller's guarantees.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_allocation();
        // SAFETY: forwarded with the caller's guarantees.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded with the caller's guarantees.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// The number of allocations and reallocations the current thread makes while `f` runs.
pub(crate) fn allocations_in<R>(f: impl FnOnce() -> R) -> (u64, R) {
    COUNT.with(|count| count.set(0));
    ARMED.with(|armed| armed.set(true));
    let result = f();
    ARMED.with(|armed| armed.set(false));
    (COUNT.with(Cell::get), result)
}

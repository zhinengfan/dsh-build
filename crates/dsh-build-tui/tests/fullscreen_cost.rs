//! Phase 2 allocation-bound regression: the idle frame scan must stay
//! O(viewport neighbourhood), never O(history). A counting global allocator
//! proves the number of allocations per idle frame does not scale with the
//! number of retained history nodes — this is the "long-term residency" cost
//! contract from the note, pinned deterministically instead of via a
//! fragile wall-clock assertion.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

struct CountingAlloc;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);

/// `ALLOCS` is a process-global counter; the two tests in this binary measure
/// deltas around it. Hold this lock for the whole test body so the test
/// harness's default parallel execution cannot interleave two measurement
/// windows and cross-contaminate a delta.
static TEST_LOCK: Mutex<()> = Mutex::new(());

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn idle_frame_allocs(nodes: usize) -> usize {
    let mut model = TimelineModel::new();
    for turn in 0..nodes {
        model.apply(&ev(
            turn as u32 * 2 + 1,
            "user_message",
            json!({ "content": format!("q {turn}") }),
        ));
        model.apply(&ev(
            turn as u32 * 2 + 2,
            "assistant_message",
            json!({ "content": format!("a {turn}") }),
        ));
    }
    // Warm the viewport cache so the measured frame is a pure idle re-render.
    model.fullscreen_mut().viewport(80, 20);
    let before = ALLOCS.load(Ordering::Relaxed);
    model.fullscreen_mut().viewport(80, 20);
    let after = ALLOCS.load(Ordering::Relaxed);
    after.saturating_sub(before)
}

#[test]
fn idle_frame_allocations_do_not_scale_with_history_size() {
    let _guard = TEST_LOCK.lock().unwrap();
    let small = idle_frame_allocs(400);
    let large = idle_frame_allocs(6400);
    // A 16x larger history must not produce anything close to 16x the
    // allocations: the idle frame may only allocate for the viewport
    // neighbourhood plus the (logarithmic) growth of the projected/estimate
    // vectors. Per-node title/vec/format allocations would trip this bound.
    assert!(
        large <= small.saturating_mul(3).saturating_add(128),
        "idle frame allocation count scaled with history size: {small} -> {large}"
    );
}

#[test]
fn apply_does_not_project_full_history_for_the_trailing_selection() {
    let _guard = TEST_LOCK.lock().unwrap();
    // `keep_following_after_growth` must find the trailing visible node
    // without a per-node allocation for every retained node. This bound
    // catches the per-node allocation regression (a title/vec/String per
    // retained node); it does NOT claim to detect a degenerate single full
    // `projected()` call (that only allocates the one projected Vec — a
    // handful of allocations — which this threshold would not flag). Actual
    // work — projection scans, estimate recomputes, measurements — is pinned
    // deterministically in `fullscreen_work_budget.rs`.
    let mut model = TimelineModel::new();
    for turn in 0..800u32 {
        model.apply(&ev(
            turn * 2 + 1,
            "user_message",
            json!({ "content": format!("q {turn}") }),
        ));
        model.apply(&ev(
            turn * 2 + 2,
            "assistant_message",
            json!({ "content": format!("a {turn}") }),
        ));
    }
    model.fullscreen_mut().viewport(80, 20);
    // Follow fresh streaming deltas; each must not re-scan all 1600 nodes.
    let before = ALLOCS.load(Ordering::Relaxed);
    for i in 0..50 {
        model.apply(&ev(
            2000 + i,
            "assistant_chunk",
            json!({ "text": format!("delta {i}") }),
        ));
    }
    let after = ALLOCS.load(Ordering::Relaxed);
    let per_apply = after.saturating_sub(before) / 50;
    assert!(
        per_apply < 400,
        "apply allocated per-node per delta ({per_apply} allocs/delta)"
    );
}

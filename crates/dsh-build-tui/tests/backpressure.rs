//! Backpressure acceptance tests (binding note: `[test: crates/dsh-build-tui/tests/backpressure.rs]`).
//!
//! Covers, for BOTH directions:
//! - durable no-loss discipline: seq-gap detection sets the resync-requested flag (JS → Rust);
//! - delta coalescing: latest-wins single pending frame (JS → Rust chunks, Rust → JS resize);
//! - control-message priority: delivered before queued durable/delta traffic (JS → Rust);
//! - submit/cancel/quit never starved by resize deltas, and TSFN queue-full
//!   retention preserves ordering (Rust → JS).

use dsh_build_tui::bridge::{ActionSink, Ingress, PushOutcome};
use dsh_build_tui::dto::{PresentationEvent, TuiAction};
use serde_json::json;

fn ev(seq: u32, kind: &str, control: bool) -> PresentationEvent {
    PresentationEvent::new(seq, kind, json!({ "probe": seq })).with_control(control)
}

// JS → Rust ingress

#[test]
fn transient_live_delta_never_advances_the_durable_chain() {
    // DSH 0.1.5 publishes live assistant text on the process-local
    // `agent/assistant-stream` bus event instead of appending `assistant/chunk`
    // log events, so those projections carry no log seq. They must coalesce
    // latest-wins without touching the durable watermark — otherwise the next
    // real log event would be misread as a duplicate or a gap.
    let mut q = Ingress::new();
    assert_eq!(q.push(ev(1, "user_message", false)), PushOutcome::Accepted);
    let live = |seq: u32, text: &str| {
        PresentationEvent::new(seq, "assistant_chunk", json!({ "text": text })).with_transient(true)
    };
    assert_eq!(q.push(live(1, "你")), PushOutcome::CoalescedDelta);
    assert_eq!(q.push(live(1, "你好")), PushOutcome::CoalescedDelta);
    assert_eq!(q.push(live(1, "你好，世界")), PushOutcome::CoalescedDelta);
    assert_eq!(
        q.stats().seq_gaps,
        0,
        "transient frames cannot create a durable gap"
    );
    // The settlement that follows is an ordinary durable event at seq 2.
    assert_eq!(
        q.push(ev(2, "assistant_message", false)),
        PushOutcome::Accepted
    );
    assert_eq!(q.stats().seq_gaps, 0);
    // Drained in order across two frames: the live projection renders first and
    // the durable settlement is deferred to the next drain (the documented
    // "one frame to render the latest assistant projection before its settle
    // event commits it" rule).
    let first = q.drain();
    let kinds: Vec<&str> = first.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, vec!["user_message", "assistant_chunk"]);
    assert_eq!(
        first[1].payload["text"],
        json!("你好，世界"),
        "latest-wins projection"
    );
    let second = q.drain();
    let kinds: Vec<&str> = second.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, vec!["assistant_message"]);
    assert_eq!(second[0].seq, 2, "the durable seq chain is unbroken");
}

#[test]
fn durable_chunk_delta_still_advances_the_chain() {
    // The durable `assistant/attempt` fold stays in the delta tier but IS a log
    // event: it owns its seq and must keep the chain contiguous (a pre-0.1.5 log
    // replayed through the fold arrives exactly this way).
    let mut q = Ingress::new();
    assert_eq!(q.push(ev(1, "user_message", false)), PushOutcome::Accepted);
    assert_eq!(
        q.push(ev(2, "assistant_chunk", false)),
        PushOutcome::CoalescedDelta
    );
    assert_eq!(
        q.push(ev(3, "assistant_message", false)),
        PushOutcome::Accepted
    );
    assert_eq!(q.stats().seq_gaps, 0);
}

#[test]
fn transient_hint_above_the_watermark_still_never_advances_it() {
    // The production caller (`projectAssistantStreamFrame(frame, state.lastSeq)`)
    // passes the CURRENT watermark as the frame's render-ordering hint, so the
    // ordering test above cannot observe an accidental watermark advance: the
    // hint equals the watermark. Push a transient frame ABOVE it instead — the
    // durable chain must stay at seq 1, so the real successor (seq 2) is still
    // accepted rather than misread as a duplicate or a gap.
    let mut q = Ingress::new();
    assert_eq!(q.push(ev(1, "user_message", false)), PushOutcome::Accepted);
    let hint = PresentationEvent::new(9_999, "assistant_chunk", json!({ "text": "x" }))
        .with_transient(true);
    assert_eq!(q.push(hint), PushOutcome::CoalescedDelta);
    assert_eq!(
        q.stats().last_seq,
        Some(1),
        "a transient hint never advances the durable watermark"
    );
    assert_eq!(q.stats().seq_gaps, 0);
    assert!(!q.stats().resync_requested, "and never asks for a resync");
    assert_eq!(
        q.push(ev(2, "assistant_message", false)),
        PushOutcome::Accepted
    );
    assert_eq!(q.stats().last_seq, Some(2));
    assert_eq!(q.stats().seq_gaps, 0, "the durable chain stayed contiguous");
}

#[test]
fn js_to_rust_durable_seq_gap_sets_resync_flag() {
    let mut q = Ingress::new();
    assert_eq!(q.push(ev(1, "user_message", false)), PushOutcome::Accepted);
    assert_eq!(q.push(ev(2, "user_message", false)), PushOutcome::Accepted);
    // seq 4 while 3 is missing → gap, flag set, event still queued.
    assert_eq!(
        q.push(ev(4, "user_message", false)),
        PushOutcome::SeqGap {
            expected: 3,
            received: 4
        }
    );
    assert!(q.resync_requested());
    assert!(q.take_resync());
    let drained = q.drain();
    let seqs: Vec<u32> = drained.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![1, 2, 4]);
    // Seq tracking continues after the gap.
    assert_eq!(q.push(ev(5, "user_message", false)), PushOutcome::Accepted);
}

#[test]
fn js_to_rust_delta_coalesces_latest_wins() {
    let mut q = Ingress::new();
    q.push(ev(1, "user_message", false));
    q.push(ev(2, "assistant_chunk", false));
    q.push(ev(3, "assistant_chunk", false));
    q.push(ev(4, "assistant_chunk", false));
    let drained = q.drain();
    // Exactly one delta survives, carrying the newest chunk projection.
    assert_eq!(drained.len(), 2);
    assert_eq!(drained[0].kind, "user_message");
    assert_eq!(drained[1].kind, "assistant_chunk");
    assert_eq!(drained[1].seq, 4);
}

#[test]
fn js_to_rust_chunk_and_settle_are_delivered_in_seq_order() {
    let mut q = Ingress::new();
    q.push(ev(1, "turn", false));
    q.push(ev(2, "assistant_chunk", false));
    q.push(ev(3, "assistant_message", false));

    let drained = q.drain();
    assert_eq!(
        drained
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec!["turn", "assistant_chunk"]
    );
    assert_eq!(
        drained.iter().map(|event| event.seq).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        q.drain()
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec!["assistant_message"]
    );
}

#[test]
fn js_to_rust_delta_forward_gap_requests_resync() {
    let mut q = Ingress::new();
    q.push(ev(1, "turn", false));
    q.push(ev(2, "assistant_chunk", false));
    assert_eq!(
        q.push(ev(4, "assistant_chunk", false)),
        PushOutcome::DeltaSeqGap {
            expected: 3,
            received: 4,
        }
    );
    assert!(q.resync_requested());
    assert_eq!(q.stats().seq_gaps, 1);
}

#[test]
fn js_to_rust_control_priority_while_deltas_queued() {
    let mut q = Ingress::new();
    q.push(ev(1, "user_message", false));
    q.push(ev(2, "assistant_chunk", false)); // delta queued
    q.push(ev(3, "user_message", false));
    q.push(ev(9, "approval_request", true)); // control, submitted while deltas queued
    let drained = q.drain();
    assert_eq!(drained[0].kind, "approval_request");
    assert!(drained[0].is_control());
    let kinds: Vec<&str> = drained.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec!["approval_request", "user_message", "assistant_chunk"]
    );
    assert_eq!(
        q.drain()
            .iter()
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>(),
        vec!["user_message"]
    );
}

#[test]
fn js_to_rust_control_never_starved_by_durable_burst() {
    let mut q = Ingress::new();
    for i in 1..=500 {
        q.push(ev(i, "tool_result", false));
    }
    q.push(ev(0, "approval_request", true));
    let drained = q.drain();
    assert_eq!(drained.len(), 501);
    assert!(drained[0].is_control());
}

// Rust → JS action ordering

#[test]
fn rust_to_js_submit_cancel_not_starved_by_resize_deltas() {
    let mut s = ActionSink::new();
    s.push(TuiAction::resize(120, 40));
    s.push(TuiAction::submit("hello"));
    s.push(TuiAction::resize(80, 24));
    s.push(TuiAction::cancel());
    s.push(TuiAction::resize(100, 30));
    let drained = s.drain();
    // Durable actions first, in order; exactly ONE resize (latest) last.
    assert_eq!(drained.len(), 3);
    assert_eq!(drained[0].r#type, "submit");
    assert_eq!(drained[0].text.as_deref(), Some("hello"));
    assert_eq!(drained[1].r#type, "cancel");
    assert_eq!(drained[2].r#type, "resize");
    assert_eq!((drained[2].cols, drained[2].rows), (Some(100), Some(30)));
}

#[test]
fn rust_to_js_tsfn_queue_full_retention_preserves_order() {
    let mut s = ActionSink::new();
    s.push(TuiAction::submit("a"));
    s.push(TuiAction::submit("b"));
    let mut drained = s.drain();
    // Simulate the non-blocking TSFN returning QueueFull for "b": requeue it.
    let failed = drained.pop().unwrap();
    assert_eq!(failed.text.as_deref(), Some("b"));
    s.requeue(failed);
    s.push(TuiAction::quit());
    let drained2 = s.drain();
    let types: Vec<&str> = drained2.iter().map(|a| a.r#type.as_str()).collect();
    assert_eq!(types, vec!["submit", "quit"]);
    assert_eq!(drained2[0].text.as_deref(), Some("b"));
}

// Backpressure guarantees across both directions

#[test]
fn durable_overflow_is_a_visible_gap_never_silent() {
    let mut q = Ingress::with_durable_capacity(2);
    q.push(ev(1, "user_message", false));
    q.push(ev(2, "user_message", false));
    assert_eq!(
        q.push(ev(3, "user_message", false)),
        PushOutcome::OverflowDropped { seq: 3 }
    );
    assert!(q.resync_requested());
}

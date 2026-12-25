//! Unit 2: the dedicated `(sessionId, generation)` history-batch transport.
//!
//! A history replay is not live traffic. Going through the bounded live
//! durable ring (4,096) made an 8k/16k-event replay overflow, which requested a
//! resync snapshot and re-replayed the whole log — the measured double replay.
//! These tests pin the transport contract:
//!
//! * chunked history frames never touch the live ring and never overflow it;
//! * `session_reset` and a generation bump cancel the open batch immediately;
//! * stale frames (wrong window) are dropped, never delivered;
//! * the seal is the ONLY point that advances the watermark, and the sealed
//!   batch folds to exactly the projection an event-by-event fold reaches;
//! * live events after the seal keep their normal ring/gap/resync contract;
//! * live frames pushed while a batch is open are BUFFERED on the batch
//!   — the seal dedupes them against the batch's ACTUAL coverage and delivers
//!   the rest strictly after the sealed history; a cancel returns every
//!   buffered frame to the normal path (zero loss, never early).

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use dsh_build_tui::{HistoryBatchOutcome, Ingress, SealedHistoryBatch};
use serde_json::json;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn user(seq: u32, session: &str) -> PresentationEvent {
    ev(
        seq,
        kind::USER_MESSAGE,
        json!({ "content": format!("history {seq}") }),
    )
    .with_session_address(session)
}

fn reset_for(session: &str, generation: i64) -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    )
    .with_control(true)
    .with_session_address(session)
}

fn fold_sealed(batch: &SealedHistoryBatch) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.begin_history_batch_fold();
    for event in &batch.events {
        model.apply(event);
    }
    model.end_history_batch_fold();
    model
}

#[test]
fn a_long_history_batch_never_overflows_the_live_ring() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    assert_eq!(
        ingress.begin_history_batch("s1", 1, 15_700, None),
        HistoryBatchOutcome::Begun
    );
    // replay frames travel ONLY through the dedicated chunk transport.
    // `pushEvents` is the live path; it must never be absorbed by the batch.
    for chunk in (1..=15_700u32)
        .map(|seq| user(seq, "s1"))
        .collect::<Vec<_>>()
        .chunks(512)
    {
        assert_eq!(
            ingress.push_history_chunk("s1", 1, chunk.to_vec()),
            HistoryBatchOutcome::ChunkAccepted
        );
    }
    let stats = ingress.stats();
    assert_eq!(stats.dropped_durable, 0, "no durable ring drop");
    assert_eq!(stats.seq_gaps, 0, "the batch is contiguous history");
    assert!(!stats.resync_requested, "no overflow resync");
    let (outcome, sealed) = ingress.seal_history_batch("s1", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    let sealed = sealed.expect("a sealed batch");
    assert_eq!(sealed.events.len(), 15_700);
    assert_eq!(sealed.events.first().map(|event| event.seq), Some(1));
    assert_eq!(sealed.events.last().map(|event| event.seq), Some(15_700));
    // The seal is the only watermark advance, and it lands on the declared end.
    assert_eq!(ingress.stats().last_seq, Some(15_700));
}

#[test]
fn live_events_pushed_while_a_batch_is_open_are_buffered_not_sucked_in() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    ingress.begin_history_batch("s1", 1, 10, None);
    ingress.push_history_chunk("s1", 1, vec![user(1, "s1")]);
    // a live durable frame for the open window is BUFFERED on the batch
    // — never on the live path ahead of the unsealed replay, never
    // suppressed by the batch's DECLARED end, never lost on cancel.
    assert_eq!(
        ingress.push(user(11, "s1")),
        dsh_build_tui::PushOutcome::BufferedForBatch { seq: 11 }
    );
    // A frame inside the declared range is buffered too: the seal deduplicates
    // it against the seqs the batch ACTUALLY covers (only seq 1 here).
    assert_eq!(
        ingress.push(user(2, "s1")),
        dsh_build_tui::PushOutcome::BufferedForBatch { seq: 2 }
    );
    // Nothing reached the live ring while the batch was open (the queued
    // reset control is the only thing drain returns).
    assert!(
        ingress.drain().iter().all(|event| event.is_control()),
        "no live frame reaches the ring while the batch is open"
    );
    // zero loss: the cancel returns every buffered frame to the normal
    // path with its original chain semantics.
    ingress.cancel_history_batch();
    let drained = ingress.drain();
    assert!(
        drained
            .iter()
            .any(|event| event.seq == 11 && event.session_id.as_deref() == Some("s1")),
        "the live frame survives the batch cancel"
    );
}

#[test]
fn a_live_frame_beyond_the_declared_end_is_delivered_only_after_the_seal() {
    // ordering repro: 0,1,2 stay in the unsealed batch while the live
    // path sends 3 first. The consumer must never see 3 before the batch —
    // the timeline order is 0,1,2,3, never 3,0,1,2.
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    ingress.begin_history_batch("s1", 1, 2, None);
    assert_eq!(
        ingress.push_history_chunk("s1", 1, vec![user(0, "s1"), user(1, "s1"), user(2, "s1")]),
        HistoryBatchOutcome::ChunkAccepted
    );
    assert_eq!(
        ingress.push(user(3, "s1")),
        dsh_build_tui::PushOutcome::BufferedForBatch { seq: 3 }
    );
    // Before the seal, the live ring holds NOTHING for this window (only the
    // queued reset control).
    assert!(
        ingress.drain().iter().all(|event| event.is_control()),
        "no live frame is delivered before the seal"
    );
    let (outcome, sealed) = ingress.seal_history_batch("s1", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    let sealed = sealed.expect("sealed");
    assert_eq!(
        sealed
            .events
            .iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>(),
        vec![0, 1, 2],
        "the batch carries exactly its own frames"
    );
    // The survivor lands strictly AFTER the sealed batch: the runtime folds
    // sealed batches before ordinary events, so the fold order is 0,1,2,3.
    let drained = ingress.drain();
    assert_eq!(
        drained.iter().map(|event| event.seq).collect::<Vec<_>>(),
        vec![3],
        "the buffered live frame is delivered after the seal"
    );
    // The survivor booked the chain; a re-delivery of a passed seq is a
    // duplicate, not new data.
    assert_eq!(ingress.stats().last_seq, Some(3));
    assert_eq!(
        ingress.push(user(2, "s1")),
        dsh_build_tui::PushOutcome::DuplicateSuppressed { seq: 2 }
    );
}

#[test]
fn an_incomplete_batch_never_confirms_live_frames_it_did_not_receive() {
    // declared-vs-actual: a live frame queued BEFORE the open batch and
    // a seq inside the declared end that the batch never actually received
    // must survive the seal — the incomplete batch cannot confirm them.
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    assert_eq!(
        ingress.push(user(5, "s1")),
        dsh_build_tui::PushOutcome::Accepted
    );
    ingress.begin_history_batch("s1", 1, 10, None);
    // The replay only ever receives seq 1.
    assert_eq!(
        ingress.push_history_chunk("s1", 1, vec![user(1, "s1")]),
        HistoryBatchOutcome::ChunkAccepted
    );
    let (outcome, sealed) = ingress.seal_history_batch("s1", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    let sealed = sealed.expect("sealed");
    assert_eq!(
        sealed.events.len(),
        1,
        "the batch delivered only what it got"
    );
    let drained = ingress.drain();
    assert!(
        drained.iter().any(|event| event.seq == 5),
        "the pre-queued live frame outside the ACTUAL coverage survives"
    );
}

#[test]
fn a_cancelled_batch_returns_its_buffered_frames_with_zero_loss() {
    // loss repro: begin(end=2), a live frame inside the declared range,
    // then cancel. The old path suppressed the frame as a declared-end
    // duplicate and lost it (0 nodes, no watermark); the buffered frame must
    // return to the normal path.
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    ingress.begin_history_batch("s1", 1, 2, None);
    assert_eq!(
        ingress.push(user(1, "s1")),
        dsh_build_tui::PushOutcome::BufferedForBatch { seq: 1 }
    );
    ingress.cancel_history_batch();
    let drained: Vec<PresentationEvent> = ingress
        .drain()
        .into_iter()
        .filter(|event| !event.is_control())
        .collect();
    assert_eq!(
        drained.iter().map(|event| event.seq).collect::<Vec<_>>(),
        vec![1],
        "the buffered frame survives the cancel on the normal path"
    );
    let mut model = TimelineModel::new();
    let reset = PresentationEvent::new(
        u32::MAX,
        kind::SESSION_RESET,
        json!({ "sessionId": "s1", "generation": 1 }),
    )
    .with_control(true);
    model.apply(&reset);
    for event in &drained {
        model.apply(event);
    }
    assert_eq!(
        model.fullscreen().nodes().len(),
        1,
        "the returned frame folds into a real node"
    );
    assert_eq!(
        model.history_watermark(),
        Some(1),
        "the returned frame moves the applied watermark"
    );
}

#[test]
fn a_session_reset_cancels_the_open_batch_and_stale_frames_never_land() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    ingress.begin_history_batch("s1", 1, 100, None);
    ingress.push_history_chunk("s1", 1, vec![user(1, "s1")]);
    // A new binding resets the transport barrier.
    ingress.push(reset_for("s2", 1));
    assert!(!ingress.history_batch_open());
    assert_eq!(
        ingress.push_history_chunk("s1", 1, vec![user(2, "s1")]),
        HistoryBatchOutcome::NoBatch,
        "a frame after the reset finds no open batch and lands nowhere"
    );
    let (outcome, sealed) = ingress.seal_history_batch("s1", 1);
    assert_eq!(outcome, HistoryBatchOutcome::NoBatch);
    assert!(sealed.is_none());
    // A generation bump on the SAME session also cancels.
    ingress.begin_history_batch("s2", 1, 10, None);
    ingress.push(reset_for("s2", 2));
    assert!(!ingress.history_batch_open());
}

#[test]
fn chunks_from_another_window_are_dropped_without_touching_the_open_batch() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    ingress.begin_history_batch("s1", 1, 10, None);
    ingress.push_history_chunk("s1", 1, vec![user(1, "s1")]);
    assert_eq!(
        ingress.push_history_chunk("s1", 2, vec![user(2, "s1")]),
        HistoryBatchOutcome::Stale
    );
    assert_eq!(
        ingress.push_history_chunk("s2", 1, vec![user(3, "s2")]),
        HistoryBatchOutcome::Stale
    );
    let (outcome, sealed) = ingress.seal_history_batch("s1", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    let events = sealed.expect("sealed").events;
    assert_eq!(
        events.iter().map(|event| event.seq).collect::<Vec<_>>(),
        vec![1],
        "only the matching window's frames are delivered"
    );
}

#[test]
fn a_sealed_batch_folds_to_the_event_by_event_projection() {
    let session = "s1";
    let mut events = Vec::new();
    let mut seq = 1u32;
    for turn in 1..=40u64 {
        events.push(user(seq, session));
        seq += 1;
        events.push(ev(seq, kind::TURN, json!({ "turn": turn })).with_session_address(session));
        seq += 1;
        events.push(
            ev(
                seq,
                kind::TOOL_CALL,
                json!({
                    "name": "read",
                    "callId": format!("call-{turn}"),
                    "turn": turn,
                    "step": 1,
                    "view": { "card": "read", "title": "read src/lib.rs" },
                }),
            )
            .with_session_address(session),
        );
        seq += 1;
        events.push(
            ev(
                seq,
                kind::TOOL_RESULT,
                json!({
                    "name": "read",
                    "callId": format!("call-{turn}"),
                    "turn": turn,
                    "step": 1,
                    "view": { "card": "read", "title": "read src/lib.rs" },
                }),
            )
            .with_session_address(session),
        );
        seq += 1;
        events.push(
            ev(
                seq,
                kind::ASSISTANT_MESSAGE,
                json!({ "content": format!("answer {turn}") }),
            )
            .with_session_address(session),
        );
        seq += 1;
        events.push(
            ev(
                seq,
                kind::TURN,
                json!({ "turn": turn, "reason": { "kind": "completed" } }),
            )
            .with_session_address(session),
        );
        seq += 1;
    }
    let mut reference = TimelineModel::new();
    for event in &events {
        reference.apply(event);
    }
    reference.fullscreen_mut().viewport(80, 24);
    let expected = reference.fullscreen().projection_fingerprint_for_test();

    let mut ingress = Ingress::new();
    ingress.push(reset_for(session, 1));
    let end = events.last().unwrap().seq;
    ingress.begin_history_batch(session, 1, end, None);
    for chunk in events.chunks(64) {
        ingress.push_history_chunk(session, 1, chunk.to_vec());
    }
    let (outcome, sealed) = ingress.seal_history_batch(session, 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    let mut model = fold_sealed(&sealed.expect("sealed"));
    model.fullscreen_mut().viewport(80, 24);
    let actual = model.fullscreen().projection_fingerprint_for_test();
    assert_eq!(
        expected, actual,
        "the transport must not change the projected history"
    );
}

#[test]
fn live_events_after_the_seal_keep_the_normal_gap_contract() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s1", 1));
    ingress.begin_history_batch("s1", 1, 100, None);
    let history: Vec<_> = (1..=100u32).map(|seq| user(seq, "s1")).collect();
    assert_eq!(
        ingress.push_history_chunk("s1", 1, history),
        HistoryBatchOutcome::ChunkAccepted
    );
    let (outcome, sealed) = ingress.seal_history_batch("s1", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    assert_eq!(sealed.expect("sealed").events.len(), 100);
    // Live traffic resumes on the same chain.
    assert_eq!(
        ingress.push(user(101, "s1")),
        dsh_build_tui::PushOutcome::Accepted
    );
    // A genuine live loss still requests a resync exactly once.
    let outcome = ingress.push(user(105, "s1"));
    assert!(matches!(
        outcome,
        dsh_build_tui::PushOutcome::SeqGap {
            expected: 102,
            received: 105
        }
    ));
    assert!(ingress.take_resync());
}

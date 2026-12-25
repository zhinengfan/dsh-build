//! the history transport's atomic ordering and strict
//! cross-language contract.
//!
//! * a `session_reset` control and the sealed history batch that follows
//!   it are published into ONE ingress queue and drained as one indivisible
//!   work batch. A heavy prior frame plus a concurrent reset/chat_start/seal
//!   can never drop the sealed frames (all 2,049 land in the target window).
//! * a delta batch CLAIMS its cached prefix at begin and carries it to
//!   the seal, so eviction/invalidation between begin and seal cannot lose it.
//! * foreign-session frames are rejected, a stale seal never cancels a
//!   newer batch, a chat_start generation change cancels a mismatched batch and
//!   a begin cannot overwrite the announced address.

use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use dsh_build_tui::tui::history_cache::{CachedHistory, HistoryCache, PrefixAnchor};
use dsh_build_tui::{HistoryBatchOutcome, Ingress, PushOutcome, SealedHistoryBatch};

fn ev(seq: u32, k: &str, payload: serde_json::Value, session: &str) -> PresentationEvent {
    PresentationEvent::new(seq, k, payload).with_session_address(session)
}

fn user(seq: u32, session: &str) -> PresentationEvent {
    ev(
        seq,
        kind::USER_MESSAGE,
        json!({ "content": format!("{session} message {seq}") }),
        session,
    )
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

fn chat_start_for(session: &str, generation: i64) -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": generation, "cwd": "/tmp/atomicity" }),
    )
    .with_control(true)
    .with_session_address(session)
}

fn log(session: &str, count: u32) -> Vec<PresentationEvent> {
    (1..=count).map(|seq| user(seq, session)).collect()
}

/// A real claimed prefix, exactly as the napi begin claims it from the LRU.
fn claimed_prefix(session: &str, seq: u32) -> CachedHistory {
    let mut model = TimelineModel::new();
    model.apply(&reset_for(session, 1));
    model.apply(&user(seq, session));
    let mut cache = HistoryCache::new(8, usize::MAX);
    cache.insert(
        session,
        seq,
        PrefixAnchor {
            seq,
            kind: kind::USER_MESSAGE.to_string(),
            time: None,
        },
        model.take_pure_history(),
    );
    cache.take(session, seq).expect("claimed prefix")
}

fn apply_round(
    model: &mut TimelineModel,
    events: &[PresentationEvent],
    mut batches: Vec<SealedHistoryBatch>,
) {
    for event in events.iter().filter(|event| event.is_control()) {
        model.apply(event);
    }
    for batch in &mut batches {
        if model.session_id() == Some(batch.session_id.as_str())
            && u64::try_from(batch.generation).ok() == model.generation()
        {
            if let (Some(applied_seq), Some(cached)) = (batch.delta_from, batch.reserved.take()) {
                model.restore_pure_history(cached.history);
                model.apply_history_delta(&batch.events, applied_seq);
            } else {
                model.begin_history_batch_fold();
                for event in &batch.events {
                    model.apply(event);
                }
                model.end_history_batch_fold();
            }
        }
    }
}

fn push_full_batch(
    ingress: &mut Ingress,
    session: &str,
    generation: i64,
    frames: &[PresentationEvent],
) {
    ingress.push(reset_for(session, generation));
    ingress.push(chat_start_for(session, generation));
    let end = frames.last().map_or(0, |event| event.seq);
    assert_eq!(
        ingress.begin_history_batch(session, generation, end, None),
        HistoryBatchOutcome::Begun
    );
    for chunk in frames.chunks(256) {
        assert_eq!(
            ingress.push_history_chunk(session, generation, chunk.to_vec()),
            HistoryBatchOutcome::ChunkAccepted
        );
    }
    let (outcome, sealed) = ingress.seal_history_batch(session, generation);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    ingress.enqueue_sealed(sealed.expect("sealed batch"));
}

#[test]
fn heavy_prior_frame_then_reset_and_seal_land_together_via_one_drain() {
    let mut ingress = Ingress::new();
    // A heavy prior window is already folded in the model.
    let heavy = log("session-a", 2_048);
    push_full_batch(&mut ingress, "session-a", 1, &heavy);
    let (events, batches, _, _) = ingress.drain_work();
    let mut model = TimelineModel::new();
    apply_round(&mut model, &events, batches);
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.history_watermark(), Some(2_048));

    // While the prior frame is being consumed, B/gen3 is submitted in full.
    let target = log("session-b", 2_049);
    push_full_batch(&mut ingress, "session-b", 3, &target);

    // ONE drain must carry both the reset controls and the sealed batch.
    let (events, batches, _window, missing) = ingress.drain_work();
    assert!(missing.is_none(), "a complete batch is not a gap");
    assert!(
        events.iter().any(|event| event.kind == kind::SESSION_RESET),
        "the reset is in the same indivisible drain as its batch"
    );
    assert_eq!(
        batches.len(),
        1,
        "the sealed batch is delivered with the reset"
    );
    assert_eq!(batches[0].events.len(), 2_049, "all frames arrive together");

    apply_round(&mut model, &events, batches);
    assert_eq!(model.session_id(), Some("session-b"));
    assert_eq!(model.generation(), Some(3));
    assert_eq!(model.history_watermark(), Some(2_049));
    assert!(
        model.fullscreen().nodes().len() > 0,
        "the target window renders its history"
    );
}

#[test]
fn barrier_interleaved_reset_and_seal_never_lose_frames() {
    const FRAMES: u32 = 2_049;
    const STEPS: usize = 64;
    let ingress = Arc::new(Mutex::new(Ingress::new()));
    let heavy = log("session-a", 2_048);
    push_full_batch(&mut ingress.lock().unwrap(), "session-a", 1, &heavy);

    let barrier = Arc::new(Barrier::new(2));
    let target = log("session-b", FRAMES);
    let producer = {
        let ingress = Arc::clone(&ingress);
        let barrier = Arc::clone(&barrier);
        let target = target.clone();
        thread::spawn(move || {
            let mut actions: Vec<Box<dyn FnOnce(&mut Ingress) + Send>> = vec![
                Box::new(|ingress: &mut Ingress| {
                    ingress.push(reset_for("session-b", 3));
                }),
                Box::new(|ingress: &mut Ingress| {
                    ingress.push(chat_start_for("session-b", 3));
                }),
                Box::new(|ingress: &mut Ingress| {
                    assert_eq!(
                        ingress.begin_history_batch("session-b", 3, FRAMES, None),
                        HistoryBatchOutcome::Begun
                    );
                }),
            ];
            for chunk in target.chunks(256) {
                let chunk = chunk.to_vec();
                actions.push(Box::new(move |ingress: &mut Ingress| {
                    assert_eq!(
                        ingress.push_history_chunk("session-b", 3, chunk.clone()),
                        HistoryBatchOutcome::ChunkAccepted
                    );
                }));
            }
            actions.push(Box::new(|ingress: &mut Ingress| {
                let (outcome, sealed) = ingress.seal_history_batch("session-b", 3);
                assert_eq!(outcome, HistoryBatchOutcome::Sealed);
                ingress.enqueue_sealed(sealed.expect("sealed"));
            }));
            let mut actions = actions.into_iter();
            for _ in 0..STEPS {
                barrier.wait();
                if let Some(action) = actions.next() {
                    action(&mut ingress.lock().unwrap());
                }
            }
        })
    };

    let mut model = TimelineModel::new();
    {
        let (events, batches, _, _) = ingress.lock().unwrap().drain_work();
        apply_round(&mut model, &events, batches);
    }
    let mut applied = 0u32;
    let mut reset_seen = false;
    for _ in 0..STEPS {
        barrier.wait();
        let (events, batches, _, _) = ingress.lock().unwrap().drain_work();
        if events.iter().any(|event| event.kind == kind::SESSION_RESET) {
            reset_seen = true;
        }
        if !batches.is_empty() {
            assert!(
                reset_seen,
                "a batch is only ever seen with (or after) its reset"
            );
            applied += batches
                .iter()
                .map(|batch| batch.events.len() as u32)
                .sum::<u32>();
        }
        apply_round(&mut model, &events, batches);
    }
    producer.join().unwrap();
    // A final drain after the producer is done (it may have sealed last).
    let (events, batches, _, _) = ingress.lock().unwrap().drain_work();
    if !batches.is_empty() {
        assert!(reset_seen || events.iter().any(|event| event.kind == kind::SESSION_RESET));
        applied += batches
            .iter()
            .map(|batch| batch.events.len() as u32)
            .sum::<u32>();
    }
    apply_round(&mut model, &events, batches);
    assert_eq!(
        applied, FRAMES,
        "every sealed frame reached the consumer exactly once"
    );
    assert_eq!(model.history_watermark(), Some(FRAMES));
}

#[test]
fn a_delta_batch_claims_its_prefix_so_eviction_cannot_lose_it() {
    let mut model = TimelineModel::new();
    // Cold replay of a 2048-frame prefix.
    let prefix = log("session-a", 2_048);
    let mut cold = TimelineModel::new();
    cold.apply(&reset_for("session-a", 1));
    cold.begin_history_batch_fold();
    for event in &prefix {
        cold.apply(event);
    }
    cold.end_history_batch_fold();
    let inherited = cold.take_pure_history();
    let mut cache = dsh_build_tui::tui::history_cache::HistoryCache::with_defaults();
    let end = prefix.last().unwrap().seq;
    cache.insert(
        "session-a",
        end,
        dsh_build_tui::tui::history_cache::PrefixAnchor::of(prefix.last().unwrap()),
        inherited,
    );
    let claimed = cache.take("session-a", end).expect("claimed prefix");

    let mut ingress = Ingress::new();
    ingress.push(reset_for("session-a", 3));
    let sealed = {
        let end = prefix.last().unwrap().seq;
        // Claim the prefix at begin (production `beginHistoryBatch` does this).
        let (outcome, returned) = ingress.begin_history_batch_with_proof(
            "session-a",
            3,
            end + 2,
            Some(end),
            Some(claimed),
            "digest".to_string(),
            2,
        );
        assert_eq!(outcome, HistoryBatchOutcome::Begun);
        assert!(
            returned.is_none(),
            "a begun batch keeps its claimed reservation"
        );
        // The cache is wiped between begin and seal — the claimed prefix must
        // still travel with the batch.
        assert_eq!(
            ingress.push_history_chunk(
                "session-a",
                3,
                vec![user(end + 1, "session-a"), user(end + 2, "session-a")]
            ),
            HistoryBatchOutcome::ChunkAccepted
        );
        let (outcome, sealed) = ingress.seal_history_batch("session-a", 3);
        assert_eq!(outcome, HistoryBatchOutcome::Sealed);
        sealed.expect("sealed")
    };
    assert!(
        sealed.reserved.is_some(),
        "the claimed prefix travels with the seal"
    );
    ingress.enqueue_sealed(sealed);

    let (events, batches, _, _) = ingress.drain_work();
    apply_round(&mut model, &events, batches);
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(
        model.history_watermark(),
        Some(2_050),
        "no empty-model stuck state"
    );
    assert!(model.fullscreen().nodes().len() >= 2_048);
}

#[test]
fn foreign_session_chunks_are_rejected_atomically() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("session-a", 1));
    assert_eq!(
        ingress.begin_history_batch("session-a", 1, 10, None),
        HistoryBatchOutcome::Begun
    );
    assert_eq!(
        ingress.push_history_chunk("session-a", 1, vec![user(1, "session-a")]),
        HistoryBatchOutcome::ChunkAccepted
    );
    // A chunk carrying a frame for another session is rejected whole.
    assert_eq!(
        ingress.push_history_chunk(
            "session-a",
            1,
            vec![user(2, "session-a"), user(3, "session-b")]
        ),
        HistoryBatchOutcome::ForeignFrame
    );
    let (outcome, sealed) = ingress.seal_history_batch("session-a", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    let events = sealed.expect("sealed").events;
    assert_eq!(events.len(), 1, "the foreign frame never enters the window");
    assert_eq!(events[0].seq, 1);
}

#[test]
fn a_stale_seal_never_cancels_a_newer_open_batch() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("session-a", 1));
    ingress.begin_history_batch("session-a", 1, 10, None);
    // A newer window opens (announced by its reset).
    ingress.push(reset_for("session-b", 2));
    ingress.begin_history_batch("session-b", 2, 20, None);
    ingress.push_history_chunk("session-b", 2, vec![user(1, "session-b")]);
    // A late seal from the superseded sender must not destroy B's batch.
    let (outcome, sealed) = ingress.seal_history_batch("session-a", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Superseded);
    assert!(sealed.is_none());
    assert!(ingress.history_batch_open(), "the newer batch is untouched");
    let (outcome, sealed) = ingress.seal_history_batch("session-b", 2);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    assert_eq!(sealed.expect("sealed").events.len(), 1);
}

#[test]
fn chat_start_generation_change_cancels_the_mismatched_batch() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("session-a", 1));
    ingress.begin_history_batch("session-a", 1, 10, None);
    ingress.push_history_chunk("session-a", 1, vec![user(1, "session-a")]);
    // Same address, new generation: the open batch belongs to the old window.
    ingress.push(chat_start_for("session-a", 2));
    assert!(
        !ingress.history_batch_open(),
        "the mismatched batch is cancelled"
    );
}

#[test]
fn begin_cannot_overwrite_the_announced_address() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("session-a", 1));
    assert_eq!(
        ingress.begin_history_batch("session-b", 2, 10, None),
        HistoryBatchOutcome::Superseded,
        "a begin cannot steal the surface from the announced window"
    );
    assert!(!ingress.history_batch_open());
    assert_eq!(
        ingress.begin_history_batch("session-a", 1, 10, None),
        HistoryBatchOutcome::Begun
    );
}

#[test]
fn a_refused_begin_hands_its_claimed_prefix_straight_back() {
    // native repro shape: A's prefix is proven, the current window is B;
    // the stale A begin is refused and returns its claim BY VALUE — the cache
    // probe for A still hits afterwards, and nothing was routed through the
    // ingress queue (which could hold another batch's release).
    let mut ingress = Ingress::new();
    ingress.push(reset_for("session-b", 2));
    let claimed = claimed_prefix("session-a", 3);
    let (outcome, returned) = ingress.begin_history_batch_with_proof(
        "session-a",
        1,
        10,
        Some(3),
        Some(claimed),
        "digest".to_string(),
        1,
    );
    assert_eq!(outcome, HistoryBatchOutcome::Superseded);
    assert!(
        returned.is_some(),
        "the refused begin returns its claimed prefix by value"
    );
    assert_eq!(returned.expect("returned").applied_seq, 3);
    assert!(
        ingress.drain_cancelled_reserved().is_empty(),
        "a refusal never routes through the cancelled queue"
    );
    assert!(!ingress.history_batch_open());
}

#[test]
fn a_replaced_batch_releases_its_reservation_without_touching_the_new_one() {
    let mut ingress = Ingress::new();
    ingress.push(reset_for("s", 1));
    let first = claimed_prefix("s", 2);
    let (outcome, returned) =
        ingress.begin_history_batch_with_proof("s", 1, 10, Some(2), Some(first), String::new(), 0);
    assert_eq!(outcome, HistoryBatchOutcome::Begun);
    assert!(returned.is_none());
    // A live frame buffered on the open batch.
    assert_eq!(
        ingress.push(user(11, "s")),
        PushOutcome::BufferedForBatch { seq: 11 }
    );
    // A second begin for the SAME window replaces the open batch: the first
    // reservation is released into the cancelled queue and its buffered live
    // frame returns to the normal path (+ zero loss).
    let second = claimed_prefix("s", 2);
    let (outcome, returned) =
        ingress.begin_history_batch_with_proof("s", 1, 10, Some(2), Some(second), String::new(), 0);
    assert_eq!(outcome, HistoryBatchOutcome::Begun);
    assert!(returned.is_none());
    let released = ingress.drain_cancelled_reserved();
    assert_eq!(
        released.len(),
        1,
        "only the REPLACED batch's reservation is released"
    );
    assert_eq!(released[0].0, "s");
    // The drain never grabbed the in-flight batch's reservation: the seal
    // still carries it, and the released live frame is on the normal path.
    let drained = ingress.drain();
    assert!(
        drained.iter().any(|event| event.seq == 11),
        "the replaced batch's buffered frame returned to the live path"
    );
    let (outcome, sealed) = ingress.seal_history_batch("s", 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    assert!(
        sealed.expect("sealed").reserved.is_some(),
        "the in-flight batch kept its own reservation"
    );
}

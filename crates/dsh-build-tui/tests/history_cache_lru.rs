//! Unit 4: byte-capped LRU of pure folded history + delta equivalence.
//!
//! Warm switch-back used to re-fold the whole session log. The history of a
//! session is immutable (the Session Log only appends), so a folded prefix is
//! reusable — but ONLY the log-derived part. These tests pin the unit contract:
//!
//! * an LRU hit replays only `seq > applied_seq` and ends byte-identical to a
//!   full replay of the same log;
//! * the cache is bounded by BOTH entry count and accounted bytes, evicting
//!   least-recently-used first;
//! * a truncated log or a missing entry is a clean miss (full replay);
//! * no draft/approval/question/shell/overlay state crosses a session boundary;
//! * a warm restore of a large log reproduces the cold projection without
//!   refolding the events.

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use dsh_build_tui::tui::history_cache::{HistoryCache, HistoryMiss, PrefixAnchor};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn anchor(seq: u32) -> PrefixAnchor {
    PrefixAnchor {
        seq,
        kind: kind::TURN.to_string(),
        time: None,
    }
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn reset(session: &str, generation: u64) -> PresentationEvent {
    control(
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    )
}

fn chat_start(session: &str) -> PresentationEvent {
    control(
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": 1, "cwd": "/tmp/project" }),
    )
}

/// A realistic log: turns of user → tool call/result → assistant → turn/end,
/// with the per-result surface replacement the official projection emits.
fn log(_session: &str, turns: u64) -> Vec<PresentationEvent> {
    let mut out = Vec::new();
    let mut seq = 0u32;
    for turn in 1..=turns {
        seq += 1;
        out.push(ev(seq, kind::TURN, json!({ "turn": turn })));
        seq += 1;
        out.push(ev(
            seq,
            kind::USER_MESSAGE,
            json!({ "content": format!("question {turn}") }),
        ));
        seq += 1;
        out.push(ev(
            seq,
            kind::STEP,
            json!({ "turn": turn, "step": 1, "boundary": "start" }),
        ));
        for index in 0..2u32 {
            let call_id = format!("call-{turn}-{index}");
            seq += 1;
            out.push(ev(
                seq,
                kind::TOOL_CALL,
                json!({
                    "name": "read",
                    "callId": call_id,
                    "turn": turn,
                    "step": 1,
                    "view": { "card": "read", "title": "read src/lib.rs" },
                }),
            ));
            seq += 1;
            let mut result = ev(
                seq,
                kind::TOOL_RESULT,
                json!({
                    "name": "read",
                    "callId": call_id,
                    "turn": turn,
                    "step": 1,
                    "view": { "card": "read", "title": "read src/lib.rs", "lines": "fn main() {}" },
                }),
            );
            result.surface_op = Some(json!({ "op": "replace", "startSeq": seq, "endSeq": seq }));
            result.source_event_seqs = Some(vec![seq]);
            out.push(result);
        }
        seq += 1;
        out.push(ev(
            seq,
            kind::ASSISTANT_MESSAGE,
            json!({
                "content": format!("answer {turn}\n\n- one\n- two"),
                "usage": { "inputTokens": 10, "outputTokens": 5 },
            }),
        ));
        seq += 1;
        out.push(ev(
            seq,
            kind::TURN,
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
        ));
    }
    out
}

fn fold_all(events: &[PresentationEvent]) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.begin_history_batch_fold();
    for event in events {
        model.apply(event);
    }
    model.end_history_batch_fold();
    model
}

fn fingerprint(model: &mut TimelineModel) -> Vec<(u64, Vec<u64>, u64, bool, bool, usize)> {
    model.fullscreen_mut().viewport(80, 24);
    model.fullscreen().projection_fingerprint_for_test()
}

/// Fold a log twice to get two independent `PureHistory` values (the type is
/// moved, never cloned, on the hot path).
fn fresh_history(session: &str, turns: u64) -> dsh_build_tui::fullscreen::PureHistory {
    let events = log(session, turns);
    let mut model = fold_all(
        &[reset(session, 1), chat_start(session)]
            .into_iter()
            .chain(events)
            .collect::<Vec<_>>(),
    );
    model.take_pure_history()
}

#[test]
fn a_warm_hit_replaying_only_the_delta_equals_a_full_replay() {
    let session = "warm";
    let full = log(session, 30);
    let cutoff = full[full.len() - 10].seq;
    let prefix: Vec<PresentationEvent> = full
        .iter()
        .take_while(|event| event.seq <= cutoff)
        .cloned()
        .collect();

    let mut cache = HistoryCache::with_defaults();
    let mut warm = fold_all(
        &[reset(session, 1), chat_start(session)]
            .into_iter()
            .chain(prefix)
            .collect::<Vec<_>>(),
    );
    cache.insert(session, cutoff, anchor(cutoff), warm.take_pure_history());

    let mut switchback = TimelineModel::new();
    switchback.apply(&reset(session, 1));
    switchback.apply(&chat_start(session));
    let probe = cache
        .probe(session, full.last().unwrap().seq)
        .expect("warm hit");
    assert_eq!(probe.applied_seq, cutoff);
    assert_eq!(
        probe.anchor,
        anchor(cutoff),
        "the boundary event names the fold"
    );
    let hit = cache
        .take(session, full.last().unwrap().seq)
        .expect("warm hit");
    assert_eq!(hit.applied_seq, cutoff);
    switchback.restore_pure_history(hit.history);
    switchback.apply_history_delta(&full, cutoff);

    let mut reference = TimelineModel::new();
    reference.apply(&reset(session, 1));
    reference.apply(&chat_start(session));
    reference.begin_history_batch_fold();
    for event in &full {
        reference.apply(event);
    }
    reference.end_history_batch_fold();

    assert_eq!(
        fingerprint(&mut reference),
        fingerprint(&mut switchback),
        "a warm hit + delta suffix must equal a full replay"
    );
    assert_eq!(cache.hits, 1);
}

#[test]
fn the_cache_evicts_by_count_and_by_bytes_least_recently_used_first() {
    let history = fresh_history("bounded", 20);
    let bytes = history.byte_size();
    assert!(bytes > 0, "the fold retains bytes");

    // Count bound: 2 entries, generous bytes.
    let mut cache = HistoryCache::new(2, usize::MAX);
    cache.insert("a", 1, anchor(1), fresh_history("bounded", 20));
    cache.insert("b", 1, anchor(1), fresh_history("bounded", 20));
    cache.insert("c", 1, anchor(1), fresh_history("bounded", 20));
    assert_eq!(cache.len(), 2, "the count bound evicts");
    assert!(!cache.contains("a"), "the oldest entry went first");
    assert!(cache.contains("c"));

    // Byte bound: a single entry already exceeds it ⇒ nothing is cached.
    let mut cache = HistoryCache::new(8, bytes.saturating_sub(1));
    cache.insert("a", 1, anchor(1), fresh_history("bounded", 20));
    assert_eq!(cache.len(), 0, "an oversized entry is never cached");
    assert!(cache.bytes() <= cache.byte_cap());

    // Byte bound across entries: one full entry + most of a second.
    let mut cache = HistoryCache::new(8, bytes + bytes / 2);
    cache.insert("a", 1, anchor(1), fresh_history("bounded", 20));
    cache.insert("b", 1, anchor(1), fresh_history("bounded", 20));
    assert_eq!(cache.len(), 1, "the byte budget evicts the older entry");
    assert!(cache.contains("b"));
    assert!(cache.bytes() <= cache.byte_cap());
}

#[test]
fn a_truncated_log_or_a_missing_entry_is_a_clean_miss() {
    let events = log("switch", 4);
    let mut folded = fold_all(
        &[reset("switch", 1), chat_start("switch")]
            .into_iter()
            .chain(events.clone())
            .collect::<Vec<_>>(),
    );
    let mut cache = HistoryCache::with_defaults();
    let applied = events.last().unwrap().seq;
    cache.insert(
        "switch",
        applied,
        anchor(applied),
        folded.take_pure_history(),
    );

    assert!(
        cache.probe("switch", applied - 1).is_none(),
        "a truncated log must never serve the old prefix"
    );
    assert_eq!(
        cache.take("switch", 1).map(|_| ()),
        Err(HistoryMiss::Truncated),
        "a truncated log must fall back to a full replay"
    );
    assert!(
        cache.contains("switch"),
        "a truncation miss leaves the entry for a later probe"
    );
    assert_eq!(
        cache.take("never", 1,).map(|_| ()),
        Err(HistoryMiss::Absent)
    );
    // The valid read then takes the entry out (one owner per restore).
    assert!(cache.take("switch", applied).is_ok());
    assert!(!cache.contains("switch"));
}

#[test]
fn live_only_state_stays_on_the_model_and_never_enters_the_cached_history() {
    let session = "live";
    let events = log(session, 3);
    let mut model = fold_all(
        &[reset(session, 1), chat_start(session)]
            .into_iter()
            .chain(events)
            .collect::<Vec<_>>(),
    );
    // A live approval control stays outside the pure history.
    model.apply(&ev(
        9_001,
        kind::APPROVAL_REQUEST,
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "approve-1", "reason": "run tests" }),
    ).with_control(true).with_session_address(session));
    assert!(
        model.blocking_card_visible(),
        "the live model holds the card"
    );
    let pure = model.take_pure_history();
    assert!(
        model.fullscreen().nodes().is_empty(),
        "taking the pure history empties the node list"
    );
    assert!(
        model.blocking_card_visible(),
        "the pending card stays on the LIVE model"
    );

    // A different session bound to the same process starts clean.
    let mut other = TimelineModel::new();
    other.apply(&reset("other", 1));
    other.restore_pure_history(pure);
    assert!(
        !other.blocking_card_visible(),
        "a cached history never resurrects a pending approval/question"
    );
    assert!(
        !other.fullscreen().nodes().is_empty(),
        "the pure history itself is restored"
    );
}

#[test]
fn a_warm_restore_reuses_the_folded_prefix_without_refolding() {
    let session = "large";
    let events = log(session, 700);
    assert!(
        events.len() > 5_000,
        "the fixture must be a large log: {} events",
        events.len()
    );
    let mut model = fold_all(
        &[reset(session, 1), chat_start(session)]
            .into_iter()
            .chain(events.iter().cloned())
            .collect::<Vec<_>>(),
    );
    let applied = events.last().unwrap().seq;
    let cold_fingerprint = model.fullscreen().projection_fingerprint_for_test();
    let cold_nodes = model.fullscreen().nodes().len();
    let history = model.take_pure_history();
    let history_bytes = history.byte_size();
    let mut cache = HistoryCache::with_defaults();
    cache.insert(session, applied, anchor(applied), history);

    // The warm restore starts from the SAME reset, restores the whole prefix,
    // and folds only the (empty) `seq > applied` suffix. Its projection must be
    // byte-identical to the cold fold without re-applying the log.
    let mut warm_model = TimelineModel::new();
    warm_model.apply(&reset(session, 1));
    let hit = cache.take(session, applied).expect("warm hit");
    assert_eq!(hit.applied_seq, applied);
    assert_eq!(hit.history.byte_size(), history_bytes);
    warm_model.restore_pure_history(hit.history);
    warm_model.apply_history_delta(&events, applied);
    assert_eq!(warm_model.fullscreen().nodes().len(), cold_nodes);
    assert_eq!(
        warm_model.fullscreen().projection_fingerprint_for_test(),
        cold_fingerprint,
        "a warm restore must reproduce the cold projection without refolding"
    );
    assert_eq!(cache.hits, 1);
    assert_eq!(cache.misses, 0);
    assert!(
        !cache.contains(session),
        "a take hands the entry to one owner"
    );
}

#[test]
fn replacement_marker_has_the_restored_estimate_before_first_paint() {
    let events = log("read", 1);
    let mut live = TimelineModel::new();
    for event in &events[..5] {
        live.apply(event);
    }
    let incremental = live.fullscreen().projection_fingerprint_for_test();
    let mut restored = TimelineModel::new();
    restored.restore_pure_history(live.take_pure_history());
    let batch = fold_all(&events[..5]);
    assert_eq!(
        restored.fullscreen().projection_fingerprint_for_test(),
        batch.fullscreen().projection_fingerprint_for_test()
    );
    assert_eq!(
        incremental,
        batch.fullscreen().projection_fingerprint_for_test()
    );
}

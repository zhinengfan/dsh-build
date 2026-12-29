//! Unit 4 end-to-end: a warm switch-back through the REAL `run_tui` loop with
//! PRODUCTION-LIKE monotonic generations (`A gen 1 -> B gen 2 -> A gen 3`).
//!
//! The production transition coordinator increments one global counter on every
//! switch, so a stash gated on generation equality never fires. These tests pin
//! the corrected contract:
//!
//! * a different-session switch-AWAY stashes the outgoing pure history under
//!   its session id and boundary anchor, regardless of the incoming generation;
//! * the read-only probe returns a HIT, and the switch-back sends ONLY
//!   `seq > applied_seq`; the resulting projection is byte-identical to a cold
//!   fold of the same log;
//! * a SAME-session reset with a new generation drops the cached prefix;
//! * a full replay after a truncated/rewritten prefix drops the stale entry and
//!   never restores it on top of the rebuilt history.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::json;

use dsh_build_tui::HistoryBatchOutcome;
use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::tui::{ActionForwarder, SharedState, TimelineModel, TuiMode};

#[derive(Default)]
struct Collector {
    actions: Mutex<Vec<TuiAction>>,
}

impl ActionForwarder for Collector {
    fn forward(&self, action: TuiAction) -> bool {
        self.actions.lock().unwrap().push(action);
        true
    }
}

fn ev(seq: u32, kind: &str, payload: serde_json::Value, session: &str) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload).with_session_address(session)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

/// One session's durable log (session-addressed, seq from 1).
fn session_log(session: &str, turns: u64) -> Vec<PresentationEvent> {
    let mut out = Vec::new();
    let mut seq = 0u32;
    for turn in 1..=turns {
        seq += 1;
        out.push(ev(seq, kind::TURN, json!({ "turn": turn }), session));
        seq += 1;
        out.push(ev(
            seq,
            kind::USER_MESSAGE,
            json!({ "content": format!("{session} question {turn}") }),
            session,
        ));
        seq += 1;
        out.push(ev(
            seq,
            kind::STEP,
            json!({ "turn": turn, "step": 1, "boundary": "start" }),
            session,
        ));
        let call_id = format!("{session}-call-{turn}");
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
            session,
        ));
        seq += 1;
        out.push(ev(
            seq,
            kind::TOOL_RESULT,
            json!({
                "name": "read",
                "callId": call_id,
                "turn": turn,
                "step": 1,
                "view": { "card": "read", "title": "read src/lib.rs", "lines": "fn main() {}" },
            }),
            session,
        ));
        seq += 1;
        out.push(ev(
            seq,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": format!("answer {turn}\n\n- one\n- two") }),
            session,
        ));
        seq += 1;
        out.push(ev(
            seq,
            kind::TURN,
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
            session,
        ));
    }
    out
}

/// Deliver one bind through the production control tier (reset → chat_start)
/// and a SEALED history batch — exactly what `deliverReplayBatch` does in the
/// plugin. `delta_from` names the warm prefix for a delta batch.
fn deliver(
    shared: &SharedState,
    session: &str,
    generation: u64,
    events: &[PresentationEvent],
    delta_from: Option<u32>,
) {
    let mut ingress = shared.ingress.lock().unwrap();
    ingress.push(control(
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    ));
    ingress.push(control(
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": generation, "cwd": "/tmp/project" }),
    ));
    let end = events.iter().map(|event| event.seq).max().unwrap_or(0);
    // claim the delta base atomically at begin (production does this in
    // `beginHistoryBatch`); the claimed prefix travels with the batch.
    let reserved =
        delta_from.and_then(|_| shared.history_cache.lock().unwrap().take(session, end).ok());
    let (outcome, returned) = ingress.begin_history_batch_with_proof(
        session,
        generation as i64,
        end,
        delta_from,
        reserved,
        String::new(),
        0,
    );
    assert_eq!(outcome, HistoryBatchOutcome::Begun);
    assert!(
        returned.is_none(),
        "a begun batch keeps its claimed reservation"
    );
    for chunk in events.chunks(256) {
        assert_eq!(
            ingress.push_history_chunk(session, generation as i64, chunk.to_vec()),
            HistoryBatchOutcome::ChunkAccepted
        );
    }
    let (outcome, sealed) = ingress.seal_history_batch(session, generation as i64);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    if let Some(sealed) = sealed {
        ingress.enqueue_sealed(sealed);
    }
}

/// Deliver a SMALL bind through the ordinary tier (the `deliverReplayBatch`
/// direct path). Used to prove that a direct switch-back does not consume the
/// warm prefix.
fn deliver_direct(
    shared: &SharedState,
    session: &str,
    generation: u64,
    events: &[PresentationEvent],
) {
    let mut ingress = shared.ingress.lock().unwrap();
    ingress.push(control(
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    ));
    ingress.push(control(
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": generation, "cwd": "/tmp/project" }),
    ));
    for event in events {
        ingress.push(event.clone());
    }
}

/// Run one `quit_requested`-bounded round of the real loop.
fn round(shared: &SharedState, collector: &Arc<Collector>, model: TimelineModel) -> TimelineModel {
    shared.quit_requested.store(true, Ordering::SeqCst);
    match dsh_build_tui::tui::run_tui_with_mode(shared, collector.as_ref(), TuiMode::Chat(model))
        .expect("headless round")
    {
        TuiMode::Chat(model) => model,
        TuiMode::Picker(_) => panic!("chat expected"),
    }
}

fn fingerprint(model: &mut TimelineModel) -> Vec<(u64, Vec<u64>, u64, bool, bool, usize)> {
    model.fullscreen_mut().viewport(80, 24);
    model.fullscreen().projection_fingerprint_for_test()
}

fn reference_fold(session: &str, generation: u64, events: &[PresentationEvent]) -> TimelineModel {
    let mut reference = TimelineModel::new();
    reference.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    ));
    reference.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": generation, "cwd": "/tmp/project" }),
    ));
    reference.begin_history_batch_fold();
    for event in events {
        reference.apply(event);
    }
    reference.end_history_batch_fold();
    reference
}

#[test]
fn a_warm_switch_back_hits_with_monotonic_generations_and_equals_a_cold_fold() {
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let base = session_log("session-a", 60);
    let base_end = base.last().unwrap().seq;
    // The session log grows while we are on B: the warm batch must carry only
    // these two delta frames.
    let mut extended = base.clone();
    let mut seq = base_end;
    seq += 1;
    extended.push(ev(
        seq,
        kind::USER_MESSAGE,
        json!({ "content": "follow-up while away" }),
        "session-a",
    ));
    seq += 1;
    extended.push(ev(
        seq,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "delta answer" }),
        "session-a",
    ));
    let extended_end = seq;
    let b = session_log("session-b", 20);

    // Cold A under production generation 1.
    deliver(&shared, "session-a", 1, &base, None);
    let mut model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.history_watermark(), Some(base_end));

    // A live-only card on A (same seq: a durable live event that does not move
    // the log watermark) must not travel with the cached history.
    model.apply(&ev(
        base_end,
        kind::APPROVAL_REQUEST,
        json!({ "toolName": "bash", "callId": "live-a", "reason": "run tests" }),
        "session-a",
    ));
    assert!(model.blocking_card_visible(), "A has a live approval card");

    // Switch to B under generation 2. This MUST stash A even though the global
    // counter changed 1 -> 2.
    deliver(&shared, "session-b", 2, &b, None);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-b"));
    assert!(
        !model.blocking_card_visible(),
        "the card did not cross into B"
    );
    let probe = shared
        .history_cache
        .lock()
        .unwrap()
        .probe("session-a", extended_end)
        .expect("A is stashed on a different-session switch-away");
    assert_eq!(probe.applied_seq, base_end);
    assert_eq!(probe.anchor.seq, base_end);
    assert_eq!(probe.anchor.kind, kind::TURN);

    // Warm switch-back to A under generation 3, carrying ONLY the delta.
    let delta: Vec<_> = extended
        .iter()
        .filter(|event| event.seq > probe.applied_seq)
        .cloned()
        .collect();
    assert_eq!(delta.len(), 2);
    let hits_before = shared.history_cache.lock().unwrap().hits;
    let started = Instant::now();
    deliver(&shared, "session-a", 3, &delta, Some(probe.applied_seq));
    let mut model = round(&shared, &collector, model);
    let warm = started.elapsed();
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.generation(), Some(3));
    assert_eq!(model.history_watermark(), Some(extended_end));
    assert_eq!(
        shared.history_cache.lock().unwrap().hits,
        hits_before + 1,
        "the restore path actually ran"
    );
    assert!(
        !shared.history_cache.lock().unwrap().contains("session-a"),
        "a hit takes the entry (single owner)"
    );
    assert!(
        !model.blocking_card_visible(),
        "a cached history never resurrects the old approval card"
    );

    let mut reference = reference_fold("session-a", 3, &extended);
    assert_eq!(
        fingerprint(&mut reference),
        fingerprint(&mut model),
        "a warm restore + two-frame delta must equal a cold fold"
    );
    assert!(
        !model.prompt_history().is_empty(),
        "the warm switch-back restores ↑ prompt history"
    );
    assert_eq!(
        model.prompt_history(),
        reference.prompt_history(),
        "restored ↑ history equals a cold fold's"
    );
    println!("switch-back: warm {:?}", warm);
}

#[test]
fn a_same_session_new_generation_drops_the_cached_prefix() {
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let small = session_log("session-s", 10);
    let small_end = small.last().unwrap().seq;
    let b = session_log("session-b", 8);

    // S is bound directly (small log), then stashed on switch-away.
    deliver_direct(&shared, "session-s", 1, &small);
    let model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-s"));
    deliver(&shared, "session-b", 2, &b, None);
    let model = round(&shared, &collector, model);
    assert!(shared.history_cache.lock().unwrap().contains("session-s"));

    // Direct switch-back (the production `deliverReplayBatch` bypasses the
    // probe for small logs): the cached entry is intentionally left in place.
    deliver_direct(&shared, "session-s", 3, &small);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-s"));
    assert!(
        shared
            .history_cache
            .lock()
            .unwrap()
            .probe("session-s", small_end)
            .is_some(),
        "the stale entry is still visible before the reset"
    );

    // Same session + NEW generation (fork/rewind): drop it, never stash it.
    deliver_direct(&shared, "session-s", 4, &small);
    let model = round(&shared, &collector, model);
    assert_eq!(model.generation(), Some(4));
    assert!(
        !shared.history_cache.lock().unwrap().contains("session-s"),
        "a same-session generation bump invalidates the old prefix"
    );
}

#[test]
fn a_full_replay_after_truncation_or_rewrite_drops_the_stale_entry() {
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let full = session_log("session-a", 60);
    let full_end = full.last().unwrap().seq;
    let truncated: Vec<_> = full
        .iter()
        .filter(|event| event.seq <= full_end.saturating_sub(20))
        .cloned()
        .collect();
    let truncated_end = truncated.last().unwrap().seq;
    let b = session_log("session-b", 8);

    // Cold A, switch away (stash), switch to B.
    deliver(&shared, "session-a", 1, &full, None);
    let model = round(&shared, &collector, TimelineModel::new());
    deliver(&shared, "session-b", 2, &b, None);
    let model = round(&shared, &collector, model);
    assert!(
        shared
            .history_cache
            .lock()
            .unwrap()
            .probe("session-a", full_end)
            .is_some()
    );

    // Truncation while away: latest < applied_seq is a clean miss and the full
    // batch rebuilds A without restoring the stale prefix.
    deliver(&shared, "session-a", 3, &truncated, None);
    let mut model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.history_watermark(), Some(truncated_end));
    assert!(
        !shared.history_cache.lock().unwrap().contains("session-a"),
        "a full batch drops the stale entry"
    );
    assert!(
        shared
            .history_cache
            .lock()
            .unwrap()
            .probe("session-a", truncated_end)
            .is_none(),
        "no stale prefix survives the full replay"
    );

    let mut reference = reference_fold("session-a", 3, &truncated);
    assert_eq!(
        fingerprint(&mut reference),
        fingerprint(&mut model),
        "the full replay is the cold fold of the truncated log"
    );
}

#[test]
fn a_session_preview_stashes_the_outgoing_prefix_before_replacing_it() {
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let a = session_log("session-a", 6);
    deliver_direct(&shared, "session-a", 1, &a);
    let mut model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-a"));

    // the optimistic preview for a cold target must not wipe A's model
    // without first stashing it into the LRU.
    let preview = PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW,
        json!({
            "sessionId": "session-b",
            "generation": 2,
            "fromSeq": 1,
            "throughSeq": 1,
            "events": [user_event(1, "session-b")],
        }),
    )
    .with_control(true)
    .with_session_address("session-b");
    shared.ingress.lock().unwrap().push(preview);
    model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-b"), "the preview binds B");
    assert!(
        shared.history_cache.lock().unwrap().contains("session-a"),
        "the previewed switch-away stashes A's prefix"
    );

    // A -> previewed cold B -> A: the cached prefix is restorable.
    deliver_direct(&shared, "session-a", 3, &a);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.history_watermark(), Some(a.last().unwrap().seq));
}

fn user_event(seq: u32, session: &str) -> PresentationEvent {
    PresentationEvent::new(
        seq,
        kind::USER_MESSAGE,
        json!({ "content": format!("{session} {seq}") }),
    )
    .with_session_address(session)
}

#[test]
fn a_rejected_preview_never_moves_the_mounted_session_off_the_screen() {
    // repro: A is mounted under production generation 4; a well-formed but
    // LATE preview for B/gen3 arrives. The reducer refuses it (3 <= 4), so the
    // stash gate must refuse it too — A's nodes, watermark, ↑ history and
    // tracking proof stay exactly as they were, and nothing is stashed or
    // evicted for a preview that will never mount.
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let a = session_log("session-a", 4);
    let a_end = a.last().unwrap().seq;
    deliver_direct(&shared, "session-a", 4, &a);
    let mut model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.generation(), Some(4));
    let nodes_before = model.fullscreen().nodes().len();
    assert!(nodes_before >= 2, "A has real painted rows");

    let late = PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW,
        json!({
            "sessionId": "session-b",
            "generation": 3,
            "fromSeq": 1,
            "throughSeq": 1,
            "events": [user_event(1, "session-b")],
        }),
    )
    .with_control(true)
    .with_session_address("session-b");
    shared.ingress.lock().unwrap().push(late);
    model = round(&shared, &collector, model);

    assert_eq!(
        model.session_id(),
        Some("session-a"),
        "the late preview is refused; A stays mounted"
    );
    assert_eq!(model.generation(), Some(4));
    assert_eq!(
        model.history_watermark(),
        Some(a_end),
        "the watermark did not move"
    );
    assert_eq!(
        model.fullscreen().nodes().len(),
        nodes_before,
        "the mounted session keeps its nodes"
    );
    assert!(
        !model.prompt_history().is_empty(),
        "the ↑ history was not moved out of the model"
    );
    assert!(
        !shared.history_cache.lock().unwrap().contains("session-a"),
        "a rejected preview does not stash the outgoing fold"
    );
    assert!(
        shared.history_tracking.lock().unwrap().is_some(),
        "the tracking proof survives the rejected preview"
    );
}

#[test]
fn a_live_job_output_never_enters_the_cached_prefix() {
    // repro: A has durable nodes; a legitimate live job notification folds
    // a THIRD (process-live) node without advancing the watermark. The fold is
    // marked non-stashable, so the switch-away evicts the cache entry instead
    // of caching rows the Session Log does not contain — a cold replay of the
    // same durable log never brings the job row back.
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let a = session_log("session-a", 4);
    deliver_direct(&shared, "session-a", 1, &a);
    let mut model = round(&shared, &collector, TimelineModel::new());
    let nodes_before = model.fullscreen().nodes().len();
    assert!(nodes_before >= 2);

    let job = control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "session-a",
            "generation": 1,
            "jobId": "bash-live",
            "jobOwner": "session-a",
            "jobKind": "bash",
            "jobLabel": "live job",
            "chunks": [{ "at": 0, "text": "live only\n", "channel": "stdout" }],
            "fromTotal": 0,
            "toTotal": 10,
            "lossy": false,
            "channels": ["stdout"],
            "coalesced": 1,
        }),
    );
    shared.ingress.lock().unwrap().push(job);
    model = round(&shared, &collector, model);
    assert!(
        model.fullscreen().nodes().len() > nodes_before,
        "the live job row is folded on A"
    );
    assert!(
        !model.is_stashable(),
        "the process-live row marks the fold non-stashable"
    );

    // Switch away to B: the tainted fold must be EVICTED, never stashed.
    let b = session_log("session-b", 4);
    deliver(&shared, "session-b", 2, &b, None);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-b"));
    assert!(
        !shared.history_cache.lock().unwrap().contains("session-a"),
        "the switch-away evicts instead of stashing the live-tainted fold"
    );

    // Cold replay of the SAME durable log: only the durable rows come back.
    deliver(&shared, "session-a", 3, &a, None);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(
        model.fullscreen().nodes().len(),
        nodes_before,
        "the job row never survives into a durable replay"
    );
}

fn node_titles(model: &TimelineModel) -> Vec<String> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .map(|node| node.title.to_string())
        .collect()
}

fn node_bodies(model: &TimelineModel) -> Vec<String> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .map(|node| node.body.clone())
        .collect()
}

#[test]
fn a_running_job_snapshot_never_sticks_the_node_after_an_empty_snapshot() {
    // A durable job registration folds the execution node. A running
    // work-surface snapshot stamps the live running title into it — live job
    // state is never persisted, so the tainted fold must be EVICTED on the
    // switch-away. The switch-back replays in full, and a later empty
    // snapshot must leave the node exactly as a cold replay paints it — never
    // stuck on the running title.
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let mut log = session_log("session-a", 4);
    let job_seq = log.last().unwrap().seq + 1;
    log.push(ev(
        job_seq,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "bg-task",
            "owner": "session-a",
            "kind": "bash",
            "label": "bg-task",
        }),
        "session-a",
    ));
    let b = session_log("session-b", 4);

    deliver(&shared, "session-a", 1, &log, None);
    let mut model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-a"));

    let running = control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "session-a",
            "generation": 1,
            "revision": 1,
            "jobs": [
                { "id": "bg-task", "kind": "bash", "label": "bg-task", "status": "running", "owner": "session-a", "scope": "current" },
            ],
        }),
    );
    shared.ingress.lock().unwrap().push(running);
    model = round(&shared, &collector, model);
    assert!(
        !model.is_stashable(),
        "a running live job state taints the fold"
    );

    // Switch away: the tainted fold is evicted, never stashed.
    deliver(&shared, "session-b", 2, &b, None);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-b"));
    assert!(
        shared
            .history_cache
            .lock()
            .unwrap()
            .probe("session-a", job_seq)
            .is_none(),
        "the snapshot-tainted fold is evicted, never stashed"
    );

    // Switch back (the cache missed, so production replays in full).
    deliver(&shared, "session-a", 3, &log, None);
    let mut model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-a"));

    // The host reports no running jobs. The node must not stay stuck.
    let empty = control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "session-a",
            "generation": 3,
            "revision": 1,
            "jobs": [],
        }),
    );
    shared.ingress.lock().unwrap().push(empty);
    model = round(&shared, &collector, model);

    let mut reference = reference_fold("session-a", 3, &log);
    assert_eq!(
        node_titles(&model),
        node_titles(&mut reference),
        "the job node is not stuck on the running title after the empty snapshot"
    );
    assert_eq!(
        fingerprint(&mut reference),
        fingerprint(&mut model),
        "the projection equals a cold replay of the same log"
    );
}

#[test]
fn a_running_inline_shell_control_frame_never_survives_a_switch_back() {
    // The inline-shell runner pushes a running-state `dsh-build/shell` control
    // frame (control tier, no Session Log row). The folded Shell node is
    // process-live: the tainted fold must be evicted, and a switch-back must
    // never bring the phantom row back.
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let a = session_log("session-a", 4);
    let b = session_log("session-b", 4);

    deliver(&shared, "session-a", 1, &a, None);
    let mut model = round(&shared, &collector, TimelineModel::new());
    let nodes_before = model.fullscreen().nodes().len();

    let running_shell = PresentationEvent::new(
        u32::MAX,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-live",
            "submissionId": "sub-live",
            "command": "sleep 300 && echo phantom-row",
            "cwd": "/tmp/project",
            "state": "running",
            "seq": 1,
        }),
    )
    .with_control(true)
    .with_session_address("session-a");
    shared.ingress.lock().unwrap().push(running_shell);
    model = round(&shared, &collector, model);
    assert_eq!(
        model.fullscreen().nodes().len(),
        nodes_before + 1,
        "the running shell node is folded on A"
    );
    assert!(!model.is_stashable(), "the control frame taints the fold");

    // Switch away (evict, never stash), then switch back.
    deliver(&shared, "session-b", 2, &b, None);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-b"));
    assert!(
        !shared.history_cache.lock().unwrap().contains("session-a"),
        "the shell-tainted fold is evicted, never stashed"
    );

    deliver(&shared, "session-a", 3, &a, None);
    let mut model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-a"));
    assert!(
        !node_titles(&model)
            .iter()
            .any(|t| t.contains("phantom-row"))
            && !node_bodies(&model)
                .iter()
                .any(|body| body.contains("phantom-row")),
        "the phantom shell row does not survive the switch-back"
    );
    let mut reference = reference_fold("session-a", 3, &a);
    assert_eq!(
        fingerprint(&mut reference),
        fingerprint(&mut model),
        "the switch-back equals a cold replay of the same log"
    );
}

#[test]
fn a_one_shot_branch_notice_never_reappears_on_a_resume() {
    // A fork bind carries `branchSource`; the one-shot fork notice is a
    // presentation-only Meta row the Session Log never carries. The tainted
    // fold must be evicted, so a later plain resume replays in full and the
    // notice must NOT reappear.
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let a = session_log("session-a", 6);
    let a_end = a.last().unwrap().seq;
    let b = session_log("session-b", 4);

    let mut ingress = shared.ingress.lock().unwrap();
    ingress.push(control(
        kind::SESSION_RESET,
        json!({ "sessionId": "session-a", "generation": 1 }),
    ));
    ingress.push(control(
        kind::CHAT_START,
        json!({
            "sessionId": "session-a",
            "generation": 1,
            "cwd": "/tmp/project",
            "branchSource": { "id": "parent-1", "title": "Parent" },
            "replayThroughSeq": a_end,
        }),
    ));
    for event in &a {
        ingress.push(event.clone());
    }
    drop(ingress);
    let model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-a"));
    assert!(
        node_titles(&model).iter().any(|t| t.contains("parent-1")),
        "the fork bind shows the one-shot branch notice"
    );
    assert!(!model.is_stashable(), "the branch notice taints the fold");

    // Switch away: the notice-tainted fold is evicted, never stashed.
    deliver(&shared, "session-b", 2, &b, None);
    let model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-b"));
    assert!(
        shared
            .history_cache
            .lock()
            .unwrap()
            .probe("session-a", a_end)
            .is_none(),
        "the notice-tainted fold is evicted, never stashed"
    );

    // Plain resume back (no branchSource): the notice must not reappear.
    deliver(&shared, "session-a", 3, &a, None);
    let mut model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-a"));
    assert!(
        !node_titles(&model).iter().any(|t| t.contains("parent-1")),
        "the one-shot fork notice does not reappear on resume"
    );
    let mut reference = reference_fold("session-a", 3, &a);
    assert_eq!(
        fingerprint(&mut reference),
        fingerprint(&mut model),
        "the resume equals a cold replay of the same log"
    );
}

#[test]
fn a_live_frame_at_or_below_the_delta_prefix_never_duplicates_on_seal() {
    // A warm delta batch restores the cached prefix `0..=delta_from` and
    // carries only the suffix. A live frame at or below the restored prefix
    // that arrives while the batch is open is already represented by that
    // prefix: the seal must recognize the prefix coverage and drop it instead
    // of queueing a duplicate after the sealed batch.
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let a = session_log("session-a", 8);
    let a_end = a.last().unwrap().seq;
    let b = session_log("session-b", 4);

    // Cold A under generation 1; the full log is folded.
    deliver(&shared, "session-a", 1, &a, None);
    let model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.history_watermark(), Some(a_end));

    // Switch to B: A's prefix is stashed under its true watermark.
    deliver(&shared, "session-b", 2, &b, None);
    let mut model = round(&shared, &collector, model);
    let probe = shared
        .history_cache
        .lock()
        .unwrap()
        .probe("session-a", a_end)
        .expect("A is stashed on the switch-away");
    assert_eq!(probe.applied_seq, a_end);

    // Open the warm delta batch for A with an EMPTY suffix (the log is
    // unchanged), claiming the cached prefix at begin exactly like production.
    let mut ingress = shared.ingress.lock().unwrap();
    ingress.push(control(
        kind::SESSION_RESET,
        json!({ "sessionId": "session-a", "generation": 3 }),
    ));
    ingress.push(control(
        kind::CHAT_START,
        json!({ "sessionId": "session-a", "generation": 3, "cwd": "/tmp/project" }),
    ));
    let reserved = shared
        .history_cache
        .lock()
        .unwrap()
        .take("session-a", a_end)
        .ok();
    assert!(reserved.is_some(), "the delta batch claims A's prefix");
    let (outcome, returned) = ingress.begin_history_batch_with_proof(
        "session-a",
        3,
        a_end,
        Some(a_end),
        reserved,
        String::new(),
        0,
    );
    assert_eq!(outcome, HistoryBatchOutcome::Begun);
    assert!(
        returned.is_none(),
        "a begun batch keeps its claimed reservation"
    );

    // A live frame at the restored prefix arrives WHILE the batch is open.
    let duplicate = ev(
        a_end,
        kind::USER_MESSAGE,
        json!({ "content": "DUPLICATE-PREFIX-FRAME" }),
        "session-a",
    );
    ingress.push(duplicate);

    let (outcome, sealed) = ingress.seal_history_batch("session-a", 3);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    if let Some(sealed) = sealed {
        ingress.enqueue_sealed(sealed);
    }
    drop(ingress);

    model = round(&shared, &collector, model);
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.generation(), Some(3));
    assert_eq!(model.history_watermark(), Some(a_end));
    assert!(
        !node_bodies(&model)
            .iter()
            .any(|body| body.contains("DUPLICATE-PREFIX-FRAME")),
        "the prefix-covered live frame is not re-applied after the seal"
    );
    let mut reference = reference_fold("session-a", 3, &a);
    assert_eq!(
        fingerprint(&mut reference),
        fingerprint(&mut model),
        "the warm delta switch-back equals a cold fold with zero duplicates"
    );
}

#[test]
fn a_stale_preview_before_a_valid_preview_in_one_drain_still_stashes() {
    // A drain carrying a stale (rejected) preview followed by a valid one:
    // the stale preview must not suppress stashing the outgoing session —
    // the last preview that will actually apply decides the stash.
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    let a = session_log("session-a", 4);
    deliver_direct(&shared, "session-a", 4, &a);
    let model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-a"));
    assert_eq!(model.generation(), Some(4));

    let stale = PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW,
        json!({
            "sessionId": "session-b",
            "generation": 3,
            "fromSeq": 1,
            "throughSeq": 1,
            "events": [user_event(1, "session-b")],
        }),
    )
    .with_control(true)
    .with_session_address("session-b");
    let valid = PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW,
        json!({
            "sessionId": "session-b",
            "generation": 5,
            "fromSeq": 1,
            "throughSeq": 1,
            "events": [user_event(1, "session-b")],
        }),
    )
    .with_control(true)
    .with_session_address("session-b");
    let mut ingress = shared.ingress.lock().unwrap();
    ingress.push(stale);
    ingress.push(valid);
    drop(ingress);
    let model = round(&shared, &collector, model);

    assert_eq!(
        model.session_id(),
        Some("session-b"),
        "the valid preview mounts B"
    );
    assert_eq!(model.generation(), Some(5));
    assert!(
        shared.history_cache.lock().unwrap().contains("session-a"),
        "the outgoing session is stashed despite the stale preview earlier in the drain"
    );
}

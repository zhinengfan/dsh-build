//! Differential equivalence for the incremental projection maintenance.
//!
//! `rebuild_run_region` keeps tool-run grouping, entry estimates and the
//! id → entry index up to date incrementally (O(span)) instead of rebuilding
//! the whole projection (O(history)). Both paths must produce EXACTLY the same
//! projected entry list, row estimates and ordering — otherwise a long replay
//! would render differently from a short one.
//!
//! Each case folds a realistic event stream, snapshots the incrementally
//! maintained projection, forces the full O(history) rebuild, and asserts the
//! two are identical. It also cross-checks the per-event fold against the
//! dedicated batch fold on every observable, with input coverage asserted on
//! the probe bodies.

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn tool_call(seq: u32, call_id: &str, turn: u64, step: u64, name: &str) -> PresentationEvent {
    ev(
        seq,
        "tool_call",
        json!({
            "name": name,
            "callId": call_id,
            "turn": turn,
            "step": step,
            "view": { "card": "read", "title": format!("{name} src/lib.rs") },
        }),
    )
}

fn tool_result(
    seq: u32,
    call_id: &str,
    turn: u64,
    step: u64,
    name: &str,
    ok: bool,
) -> PresentationEvent {
    ev(
        seq,
        "tool_result",
        json!({
            "name": name,
            "callId": call_id,
            "turn": turn,
            "step": step,
            "ok": ok,
            "view": { "card": "read", "title": format!("{name} src/lib.rs"), "lines": "fn main() {}" },
        }),
    )
}

/// A turn with `tools` tool calls whose results all settle inside the turn —
/// the shape that exercises `rebuild_run_region` on every settled result.
fn turn_events(seq: &mut u32, turn: u64, tools: usize) -> Vec<PresentationEvent> {
    let mut out = vec![
        ev(*seq, "turn", json!({ "turn": turn })),
        ev(
            *seq + 1,
            "user_message",
            json!({ "content": format!("question {turn}") }),
        ),
    ];
    *seq += 2;
    for index in 0..tools {
        let call_id = format!("call-{turn}-{index}");
        out.push(tool_call(
            *seq,
            &call_id,
            turn,
            1,
            if index % 2 == 0 { "read" } else { "grep" },
        ));
        *seq += 1;
        out.push(tool_result(
            *seq,
            &call_id,
            turn,
            1,
            if index % 2 == 0 { "read" } else { "grep" },
            true,
        ));
        *seq += 1;
    }
    out.push(ev(
        *seq,
        "assistant_message",
        json!({ "content": format!("answer {turn}\n\n- one\n- two") }),
    ));
    *seq += 1;
    out.push(ev(
        *seq,
        "turn",
        json!({ "turn": turn, "reason": { "kind": "completed" } }),
    ));
    *seq += 1;
    out
}

fn folded(events: &[PresentationEvent]) -> TimelineModel {
    let mut model = TimelineModel::new();
    for event in events {
        model.apply(event);
    }
    model.fullscreen_mut().viewport(80, 24);
    model
}

/// Every observable the incremental and reference paths must agree on:
/// rendered text, node bodies/titles/shadow/tool links, prompt history and the
/// applied watermark.
#[allow(clippy::type_complexity)]
fn observable(
    model: &mut TimelineModel,
) -> (
    Vec<(u32, String, String, String, bool, Option<String>)>,
    String,
    Vec<String>,
    Option<u32>,
) {
    let nodes: Vec<_> = model
        .fullscreen()
        .nodes()
        .iter()
        .map(|node| {
            (
                node.seq,
                format!("{:?}", node.kind),
                node.title.to_string(),
                node.body.clone(),
                node.shadowed,
                node.execution_call_id().map(str::to_owned),
            )
        })
        .collect();
    let text = model
        .fullscreen_mut()
        .viewport(80, 24)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    (
        nodes,
        text,
        model.prompt_history().to_vec(),
        model.applied_seq(),
    )
}

#[test]
fn incremental_run_region_matches_a_full_projection_rebuild() {
    for (turns, tools) in [(12usize, 4usize), (60, 3), (120, 2)] {
        let mut seq = 1u32;
        let mut events = Vec::new();
        for turn in 1..=turns as u64 {
            events.extend(turn_events(&mut seq, turn, tools));
        }
        let mut model = folded(&events);
        let incremental_fingerprint = model.fullscreen().projection_fingerprint_for_test();
        let incremental = observable(&mut model);
        // An INDEPENDENT cold replay, forced through the full projection
        // rebuild: this cannot inherit an incremental-only mistake.
        let mut reference = folded(&events);
        reference.fullscreen_mut().rebuild_projection_for_test();
        let rebuilt = observable(&mut reference);
        assert_eq!(
            incremental.0, rebuilt.0,
            "turns={turns} tools={tools}: node bodies/titles/shadow/tool links diverged"
        );
        assert_eq!(
            incremental.1, rebuilt.1,
            "turns={turns} tools={tools}: the rendered viewport text diverged"
        );
        assert_eq!(
            incremental.2, rebuilt.2,
            "turns={turns} tools={tools}: prompt history diverged"
        );
        assert_eq!(
            incremental.3, rebuilt.3,
            "turns={turns} tools={tools}: the applied watermark diverged"
        );
        assert_eq!(
            incremental_fingerprint,
            reference.fullscreen().projection_fingerprint_for_test(),
            "turns={turns} tools={tools}: the incremental projection diverged from a full rebuild"
        );
        assert!(
            !incremental_fingerprint.is_empty(),
            "the projection must hold rows"
        );
    }
}

#[test]
fn a_fresh_model_folding_the_same_stream_renders_the_same_projection() {
    // an INDEPENDENT reference comparison, not the same fold against
    // itself — the per-event fold is compared with the dedicated batch fold
    // (a different projection-maintenance path) on every observable, and the
    // probe bodies are asserted to actually cover the input.
    let mut seq = 1u32;
    let mut events = Vec::new();
    for turn in 1..=40u64 {
        events.extend(turn_events(&mut seq, turn, 3));
    }
    let mut per_event = TimelineModel::new();
    for event in &events {
        per_event.apply(event);
    }
    per_event.fullscreen_mut().viewport(80, 24);
    let mut batched = TimelineModel::new();
    batched.begin_history_batch_fold();
    for event in &events {
        batched.apply(event);
    }
    batched.end_history_batch_fold();
    batched.fullscreen_mut().viewport(80, 24);
    let per_event_obs = observable(&mut per_event);
    let batched_obs = observable(&mut batched);
    assert_eq!(
        per_event_obs.0, batched_obs.0,
        "node bodies/titles/shadow/tool links diverged between the fold paths"
    );
    assert_eq!(
        per_event_obs.1, batched_obs.1,
        "the rendered viewport text diverged between the fold paths"
    );
    assert_eq!(
        per_event_obs.2, batched_obs.2,
        "prompt history diverged between the fold paths"
    );
    assert_eq!(
        per_event_obs.3, batched_obs.3,
        "the applied watermark diverged between the fold paths"
    );
    assert!(!per_event_obs.0.is_empty(), "the fold must hold nodes");
    assert!(
        !per_event_obs.1.is_empty(),
        "the rendered text must not be empty"
    );
    // The probe body must cover the INPUT, not just agree with itself: the
    // first question and the last answer are present in the folded node
    // bodies (the 24-row viewport only shows the conversation end).
    let bodies = per_event_obs
        .0
        .iter()
        .map(|(_, _, _, body, _, _)| body.as_str())
        .collect::<Vec<_>>();
    assert!(
        bodies.iter().any(|body| body.contains("question 1")),
        "the folded nodes cover the input content"
    );
    assert!(
        bodies.iter().any(|body| body.contains("answer 40")),
        "the folded nodes cover the input content"
    );
}

/// The dedicated history-batch fold (deferred projection, one seal rebuild)
/// must end in EXACTLY the state an event-by-event fold reaches. This is the
/// batch-mode half of the equivalence contract.
#[test]
fn deferred_history_batch_fold_matches_the_event_by_event_fold() {
    for (turns, tools) in [(12usize, 4usize), (60, 3), (120, 2)] {
        let mut seq = 1u32;
        let mut events = Vec::new();
        for turn in 1..=turns as u64 {
            events.extend(turn_events(&mut seq, turn, tools));
        }
        let reference = folded(&events)
            .fullscreen()
            .projection_fingerprint_for_test();
        let mut batched = TimelineModel::new();
        batched.begin_history_batch_fold();
        for event in &events {
            batched.apply(event);
        }
        batched.end_history_batch_fold();
        batched.fullscreen_mut().viewport(80, 24);
        let incremental = batched.fullscreen().projection_fingerprint_for_test();
        assert_eq!(
            reference, incremental,
            "turns={turns} tools={tools}: the deferred batch fold diverged from the event-by-event fold"
        );
    }
}

/// A tool result whose envelope names its OWN event seq in
/// `sourceEventSeqs` (the production per-result surface replacement) must not
/// shadow itself, and an earlier node named by the SAME list must be marked.
/// The seq index replaced a whole-history scan; the semantics are unchanged.
#[test]
fn surface_replace_shadows_exactly_the_named_seqs() {
    let mut seq = 1u32;
    let mut events = turn_events(&mut seq, 1, 1);
    // Name the user message (seq 2) and the call (seq 3) in one replacement.
    let mut replacement = ev(
        seq + 10,
        "tool_result",
        json!({
            "name": "read",
            "callId": "call-1-0",
            "turn": 1,
            "step": 1,
            "view": { "card": "read", "title": "read src/lib.rs" },
        }),
    );
    replacement.surface_op = Some(json!({ "op": "replace", "startSeq": 2, "endSeq": 3 }));
    replacement.source_event_seqs = Some(vec![2, 3, seq + 10]);
    events.push(replacement);
    let model = folded(&events);
    let shadowed: Vec<u32> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.shadowed)
        .map(|node| node.seq)
        .collect();
    assert!(shadowed.contains(&2), "the named user message is shadowed");
    assert!(shadowed.contains(&3), "the named tool call is shadowed");
    assert!(
        !shadowed.contains(&(seq + 10)),
        "the replacement never shadows its own event"
    );
}

#[test]
fn retried_attempts_replace_live_text_but_keep_diagnostics_after_replay() {
    use dsh_build_tui::bridge::{EventClass, classify_event};
    let events = [
        ev(1, "turn", json!({"turn":1})),
        ev(2, "step", json!({"turn":1,"step":1,"boundary":"start"})),
        ev(
            3,
            "assistant_attempt",
            json!({"turn":1,"step":1,"text":"discarded draft","finish":{"kind":"error","message":"Busy","traceId":"t1"}}),
        ),
        ev(
            4,
            "llm_retry",
            json!({"turn":1,"step":1,"attemptSeq":3,"retry":1,"failure":{"message":"Busy","traceId":"t1"}}),
        ),
        ev(
            5,
            "llm_retry_started",
            json!({"turn":1,"step":1,"attemptSeq":3,"retry":1}),
        ),
        ev(
            6,
            "assistant_attempt",
            json!({"turn":1,"step":1,"text":"truncated","finish":{"kind":"max-tokens","maxTokens":1234,"requestId":"r2"}}),
        ),
        ev(
            7,
            "assistant_attempt",
            json!({"turn":1,"step":1,"text":"ordinary cutoff","finish":{"kind":"max-tokens"}}),
        ),
        ev(
            8,
            "assistant_message",
            json!({"turn":1,"step":1,"content":"final-only"}),
        ),
        ev(9, "step", json!({"turn":1,"step":1,"boundary":"end"})),
        ev(10, "turn", json!({"turn":1,"reason":{"kind":"completed"}})),
    ];
    assert_eq!(classify_event(&events[2]), EventClass::Durable);
    let mut live = TimelineModel::new();
    let mut replay = TimelineModel::new();
    replay.begin_history_batch_fold();
    for event in &events {
        if matches!(
            event.kind.as_str(),
            "assistant_attempt" | "assistant_message"
        ) {
            live.apply(
                &ev(
                    event.seq - 1,
                    "assistant_chunk",
                    json!({"text":"live draft","thinking":"stale reasoning"}),
                )
                .with_transient(true),
            );
        }
        live.apply(event);
        replay.apply(event);
    }
    replay.end_history_batch_fold();
    let observed = observable(&mut live);
    assert_eq!(observed, observable(&mut replay));
    let text = observed.1;
    assert_eq!(text.matches("final-only").count(), 1, "{text}");
    assert!(
        !text.contains("discarded draft") && !text.contains("stale reasoning"),
        "{text}"
    );
    let nodes = live.fullscreen().nodes();
    let record = |seq| nodes.iter().find(|n| n.seq == seq).unwrap();
    assert!(record(3).body.contains("t1"));
    assert!(record(6).body.contains("r2") && record(6).body.contains("1234"));
    assert!(!record(7).body.contains("1234") && !record(7).body.contains("r2"));
}

#[test]
fn checkpoint_has_one_foldable_summary_and_one_reader_in_both_modes() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use dsh_build_tui::fullscreen::{FullscreenFocus, FullscreenNodeKind};
    use dsh_build_tui::{SharedState, tui::handle_key};
    use xai_ratatui_textarea::TextArea;

    for turn in [json!(1), json!(null)] {
        let mut replacement = ev(
            4,
            "user_message",
            json!({
                "source":{"kind":"compact-checkpoint","compactionId":"c1"},
                "recent":"  recent bytes\n\nsecond paragraph"
            }),
        );
        replacement.surface_op = Some(json!({"op":"replace","startSeq":1,"endSeq":1}));
        replacement.source_event_seqs = Some(vec![2, 3, 1]);
        replacement.display = Some(serde_json::from_value(json!({"node":false})).unwrap());
        let events = [
            ev(1, "assistant_message", json!({"content":"old reply"})),
            ev(
                2,
                "compaction_start",
                json!({"compactionId":"c1","turn":turn}),
            ),
            ev(
                3,
                "compaction_summary",
                json!({"compactionId":"c1","summary":[{"type":"text","text":"only summary"}]}),
            ),
            replacement,
            ev(5, "compaction_end", json!({"compactionId":"c1"})),
        ];
        let mut model = folded(&events);
        let nodes = model.fullscreen().nodes();
        assert_eq!(
            nodes
                .iter()
                .filter(|n| n.kind == FullscreenNodeKind::Marker)
                .count(),
            1
        );
        assert!(nodes[0].shadowed);
        assert_eq!(nodes.len(), 2);
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        assert!(!observable(&mut model).1.contains("recent bytes"));
        for (code, count) in [(KeyCode::Right, 1), (KeyCode::Left, 0)] {
            assert!(
                model
                    .fullscreen_mut()
                    .handle_key(&KeyEvent::new(code, KeyModifiers::NONE))
            );
            let text = observable(&mut model).1;
            assert_eq!(text.matches("recent bytes").count(), count, "{text}");
            assert_eq!(text.matches("only summary").count(), count, "{text}");
        }
        model.fullscreen_mut().open_viewer();
        let document = model
            .fullscreen()
            .viewer()
            .unwrap()
            .full_document_text()
            .unwrap();
        assert!(
            document.starts_with("only summary")
                && document.ends_with("  recent bytes\n\nsecond paragraph")
        );
        let mut minimal = TimelineModel::new();
        minimal.apply(&ev(u32::MAX, "screen_mode", json!({"mode":"minimal"})).with_control(true));
        for event in &events {
            minimal.apply(event);
        }
        let rows = minimal.take_commits(80);
        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == dsh_build_tui::tui::CommittedKind::Marker)
                .count(),
            1
        );
        handle_key(
            &KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT),
            &SharedState::new(),
            &mut TextArea::new(),
            &mut minimal,
        );
        assert_eq!(
            minimal
                .fullscreen()
                .viewer()
                .unwrap()
                .full_document_text()
                .unwrap(),
            document
        );
    }
}

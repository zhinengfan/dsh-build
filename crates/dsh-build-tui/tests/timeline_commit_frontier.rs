//! Committed-frontier acceptance tests (presentation-model note:
//! `[test: crates/dsh-build-tui/tests/timeline_commit_frontier.rs]`).
//!
//! Covers the `live → stable → committed` rules:
//! - pending approval blocks the frontier until `approval_decided` settles it;
//! - a streaming tool result stays live until `tool/result` settles;
//! - write-failure does NOT advance the committed cursor (`peek`/`ack` split);
//! - unknown events are retained as Generic nodes, hidden by default and
//!   released when Debug visibility is enabled (never silently dropped).

use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{CommittedKind, LiveTailKind, TimelineModel, VisibilityConfig};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
}

#[test]
fn pending_approval_blocks_frontier_until_decided() {
    let mut model = minimal_model();
    model.apply(&ev(1, "user_message", json!({ "content": "run it" })));
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    // Approval question: pending — nothing further may commit.
    model.apply(&ev(
        3,
        "approval_request",
        json!({"revision":1, "requestId": "a1", "toolName": "bash", "reason": "runs a shell command" }),
    ).with_control(true));
    let commits = model.peek_commits(80);
    assert_eq!(
        commits.len(),
        1,
        "user message commits; approval stays live"
    );
    assert_eq!(commits[0].kind, CommittedKind::User);
    assert!(
        model.agent_busy(),
        "waiting for approval keeps the agent busy"
    );
    model.apply(&ev(5, "assistant_message", json!({ "content": "blocked" })));
    assert_eq!(
        model.peek_commits(80).len(),
        1,
        "content after a pending approval stays behind the barrier"
    );
    // Frontier released by approval/decided: everything queued during the
    // wait commits in event order (user message → blocked answer →
    // line); the blocked answer was settle-queued behind the barrier, never
    // held live.
    model.apply(
        &ev(
            4,
            "approval_decided",
            json!({"revision":1, "requestId": "a1", "outcome": "allowed-once" }),
        )
        .with_control(true),
    );
    let commits = model.take_commits(80);
    assert_eq!(
        commits.len(),
        3,
        "user + blocked answer + approval audit line"
    );
    assert_eq!(commits[0].kind, CommittedKind::User);
    assert_eq!(commits[1].kind, CommittedKind::Assistant);
    assert!(
        commits[1]
            .lines
            .iter()
            .any(|line| line.to_string().contains("blocked"))
    );
    assert_eq!(commits[2].kind, CommittedKind::Marker);
    assert!(
        commits[2].lines[0].to_string().contains("approval"),
        "audit line: {}",
        commits[2].lines[0]
    );
    assert!(
        model
            .live_tail()
            .iter()
            .all(|(kind, _)| *kind != LiveTailKind::Assistant),
        "the blocked answer is committed, nothing held live"
    );
    // The next user message commits normally.
    model.apply(&ev(6, "user_message", json!({ "content": "again" })));
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 1, "new user message");
    assert_eq!(commits[0].kind, CommittedKind::User);
    let (status, _) = model.status_line();
    assert!(
        status.contains("running"),
        "the turn resumes running after the decision (not waiting): {status}"
    );
}

#[test]
fn streaming_tool_stays_live_until_result_settles() {
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "tool_call",
        json!({ "name": "bash", "callId": "c1" }),
    ));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "after call" }),
    ));
    // Tool call is live: nothing commits.
    assert!(model.peek_commits(80).is_empty());
    let tail = model.live_tail();
    assert!(
        tail.iter()
            .any(|(k, _)| *k == dsh_build_tui::tui::LiveTailKind::Tool),
        "running tool visible in the live tail"
    );
    // Result settles the tool: the frontier releases and both the settle-
    // queued answer (behind the running-tool barrier) and the tool card
    // commit in event order; the live tail is empty.
    model.apply(&ev(4, "tool_result", json!({ "callId": "c1", "ok": true })));
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 2, "settled answer + tool card");
    assert_eq!(commits[0].kind, CommittedKind::Assistant);
    assert!(
        commits[0]
            .lines
            .iter()
            .any(|line| line.to_string().contains("after call"))
    );
    assert_eq!(commits[1].kind, CommittedKind::Tool);
    assert!(commits[1].lines[0].to_string().contains("bash"));
    assert!(
        model.live_tail().is_empty(),
        "nothing stays live after the frontier releases"
    );
}

#[test]
fn evicted_live_tool_rows_still_hold_the_frontier() {
    let mut model = minimal_model();
    for index in 0..9 {
        model.apply(&ev(
            index + 1,
            "tool_call",
            json!({ "name": "bash", "callId": format!("c{index}") }),
        ));
    }
    // The display tail is bounded to eight rows, but the lifecycle barrier is
    // backed by the complete running-call identity set.
    model.apply(&ev(
        10,
        "tool_result",
        json!({ "callId": "c7", "ok": true }),
    ));
    model.apply(&ev(
        11,
        "tool_result",
        json!({ "callId": "c8", "ok": true }),
    ));
    assert!(
        model.peek_commits(80).is_empty(),
        "older live tool still blocks"
    );
}

#[test]
fn write_failure_does_not_advance_the_committed_cursor() {
    let mut model = minimal_model();
    model.apply(&ev(1, "user_message", json!({ "content": "persist me" })));

    // Frame 1: peek — the write FAILS (simulated by never calling ack).
    let first = model.peek_commits(80);
    assert_eq!(first.len(), 1);
    assert!(model.has_pending_commits(), "cursor retained after failure");

    // Frame 2 (no ack happened): the SAME block is still pending — retry.
    let second = model.peek_commits(80);
    assert_eq!(second.len(), 1);
    assert_eq!(
        second[0].lines[0].to_string(),
        first[0].lines[0].to_string()
    );
    assert!(model.has_pending_commits());

    // The write finally succeeds → ack advances the cursor.
    model.ack_commits();
    assert!(!model.has_pending_commits());
    assert!(model.peek_commits(80).is_empty());
    assert_eq!(model.committed_count(), 1);
}

#[test]
fn unknown_events_are_retained_until_debug_visibility_is_enabled() {
    let mut model = minimal_model();
    model.apply(&ev(1, "agent/plugin-noise", json!({ "x": 1 })));
    // Debug OFF (default) keeps the clean Chat surface.
    let commits = model.take_commits(80);
    assert!(commits.is_empty());
    assert!(!model.status_line().0.contains("unknown event"));

    // Debug ON releases the retained event and shows future generic nodes.
    let mut visible = VisibilityConfig::default();
    visible.debug = true;
    model.set_visibility(visible);
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].kind, CommittedKind::Generic);
    model.apply(&ev(2, "memory/recall", json!({ "k": "v" })));
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].kind, CommittedKind::Generic);
    let text = commits[0].lines[0].to_string();
    assert!(text.contains("memory/recall"), "generic title: {text}");
    assert!(model.status_line().0.contains("2 unknown event(s)"));
}

#[test]
fn thinking_commits_full_text_above_answer_at_settle() {
    let mut model = minimal_model();
    let thinking = "第一行思考\n第二行思考\n第三行思考";
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "text": "", "thinking": thinking }),
    ));
    // Settle-commit: the settled pair enters the pending batch immediately —
    // Thinking FULL text first, then the answer. Nothing stays live.
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "done", "thinking": thinking }),
    ));
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 2, "Thinking + answer commit at settle");
    assert_eq!(commits[0].kind, CommittedKind::Thinking);
    let joined: String = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("第一行思考"),
        "committed thinking is the FULL reasoning text: {joined}"
    );
    assert!(
        !joined.contains("已折叠"),
        "history thinking is never collapsed"
    );
    assert_eq!(commits[1].kind, CommittedKind::Assistant);
    assert!(
        model.live_tail().is_empty(),
        "nothing stays live after settle"
    );

    // The toggle state only affects the streaming view: expanded or collapsed
    // while streaming, the committed form is always the full text.
    let mut model = minimal_model();
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "text": "", "thinking": thinking }),
    ));
    model.toggle_thinking(); // collapse during streaming
    assert!(!model.thinking_expanded());
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "done", "thinking": thinking }),
    ));
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 2, "Thinking + answer commit at settle");
    let joined: String = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("第一行思考"),
        "full reasoning commits regardless of the streaming toggle: {joined}"
    );
}

#[test]
fn whitespace_assistant_text_does_not_suppress_the_real_thinking_commit() {
    // (Minimal side): the blank text block is filtered before the fold,
    // but it must not gate the Thinking commit. Real reasoning in the same
    // settled message belongs in native scrollback even when there is no
    // visible answer.
    let mut model = minimal_model();
    let thinking = "\n  first thought  \nsecond line\n";
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "text": "\n", "thinking": thinking }),
    ));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "\n\n", "thinking": thinking }),
    ));
    let commits = model.take_commits(80);
    assert_eq!(
        commits.len(),
        1,
        "only the real thinking is committed, not a blank answer"
    );
    assert_eq!(commits[0].kind, CommittedKind::Thinking);
    let joined: String = commits[0]
        .lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("first thought") && joined.contains("second line"),
        "the full reasoning commits: {joined}"
    );
    assert!(
        model.live_tail().is_empty(),
        "nothing stays live after the thinking-only settle"
    );
    assert!(
        !model.has_pending_commits(),
        "the settle batch is fully taken"
    );
}

#[test]
fn whitespace_only_thinking_does_not_commit_a_placeholder_row() {
    // (Minimal side): blank reasoning with a real answer commits only the
    // answer; the turn usage aggregation survives the filtered message.
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "text": "final answer", "thinking": " \n\t" }),
    ));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({
            "content": "final answer",
            "thinking": " \n\t",
            "usage": { "inputTokens": 9, "outputTokens": 4 },
        }),
    ));
    let commits = model.take_commits(80);
    assert_eq!(
        commits.len(),
        1,
        "no empty Thinking row is committed next to the answer"
    );
    assert_eq!(commits[0].kind, CommittedKind::Assistant);
    let joined: String = commits[0]
        .lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("final answer"),
        "the answer commits: {joined}"
    );
    assert!(
        model.live_tail().is_empty(),
        "nothing stays live after settle"
    );

    model.apply(&ev(
        4,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": { "uncachedInputTokens": 9, "outputTokens": 4, "totalTokens": 13 },
        }),
    ));
    let markers = model.take_commits(80);
    assert_eq!(markers.len(), 1, "turn completion marker");
    assert_eq!(markers[0].kind, CommittedKind::Marker);
    let marker: String = markers[0]
        .lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        marker.contains("13 tok"),
        "the official turn total reaches the marker: {marker}"
    );
}

#[test]
fn whitespace_only_assistant_and_thinking_commit_nothing_in_minimal() {
    // The real provider shape for a tool-only step: `content: "\n"` plus
    // `thinking: " "`. Neither is a visible block and neither may enter the
    // print-once scrollback; usage still accumulates for the turn marker.
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({
            "content": "\n",
            "thinking": " ",
            "usage": { "inputTokens": 3, "outputTokens": 1 },
        }),
    ));
    assert!(
        !model.has_pending_commits(),
        "no empty assistant or thinking row is committed"
    );
    assert!(
        model.live_tail().is_empty(),
        "nothing stays live after settle"
    );

    model.apply(&ev(
        3,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": { "uncachedInputTokens": 3, "outputTokens": 1, "totalTokens": 4 },
        }),
    ));
    let markers = model.take_commits(80);
    assert_eq!(markers.len(), 1, "turn completion marker");
    assert_eq!(markers[0].kind, CommittedKind::Marker);
    let marker: String = markers[0]
        .lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        marker.contains("4 tok"),
        "the official turn total reaches the marker: {marker}"
    );
}

#[test]
fn settled_turn_leaves_nothing_live_and_tab_is_inert() {
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "text": "answer", "thinking": "reasoning line" }),
    ));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "answer", "thinking": "reasoning line" }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    model.take_commits(80);

    // The committed history holds the pair; the live region is empty and Tab
    // has nothing to toggle (the settled content is static scrollback).
    assert!(
        model.live_tail().is_empty(),
        "settled turn leaves no live tail"
    );
    let (status, _) = model.status_line();
    assert!(
        !status.contains("Tab"),
        "no thinking toggle after settle: {status}"
    );
    model.toggle_thinking();
    assert!(!model.thinking_expanded(), "Tab is inert after settle");
}

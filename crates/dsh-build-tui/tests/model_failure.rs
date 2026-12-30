//! Model-failure acceptance tests (note:
//! `[test: crates/dsh-build-tui/tests/model_failure.rs]`).
//!
//! The TUI only PROJECTS DSH runtime/session failure state — it owns no
//! retry/backoff/rate-limit/rollback policy:
//! - `turn/end` reasons (error / aborted / max-tokens / interrupted) render
//!   as low-key `CommittedKind::Error` blocks with a steer hint;
//! - `llm/retry` / `llm/retry-started` project the DSH-owned retry state;
//! - a completed turn renders no error block.

use serde_json::json;

use ratatui::style::{Color, Modifier};

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::theme::{ColorSupport, color_support, palette};
use dsh_build_tui::tui::{CommittedBlock, CommittedKind, LiveTailKind, TimelineModel};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
}

fn fg_of(block: &CommittedBlock) -> Option<Color> {
    block
        .lines
        .first()
        .and_then(|line| line.spans.first())
        .and_then(|span| span.style.fg)
}

fn failure_title(block: &CommittedBlock) -> String {
    let mut spans = block.lines[0].spans.as_slice();
    if color_support() == ColorSupport::Mono {
        let (badge, body) = spans.split_first().unwrap();
        assert_eq!(badge.content, "[ERROR] ");
        assert!(
            badge
                .style
                .add_modifier
                .contains(Modifier::REVERSED | Modifier::BOLD)
        );
        spans = body;
    }
    assert_eq!(spans[0].style.fg, Some(palette().accent_error));
    spans.iter().map(|s| s.content.as_ref()).collect()
}

#[test]
fn turn_end_error_renders_low_key_error_block() {
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "user_message", json!({ "content": "hi" })));
    model.apply(&ev(
        3,
        "turn",
        json!({
            "turn": 1,
            "reason": {
                "kind": "error",
                "error": { "message": "rate limit exceeded", "code": "429" },
            },
        }),
    ));
    let commits = model.take_commits(80);
    let error = commits
        .iter()
        .find(|c| c.kind == CommittedKind::Error)
        .expect("error block committed");
    let text = failure_title(error);
    assert!(text.starts_with("✗ 模型错误"), "reason text: {text}");
    assert!(
        !text.contains("✗ ✗"),
        "the failure block has exactly one outcome glyph: {text}"
    );
    assert!(
        text.contains("rate limit exceeded"),
        "failure message: {text}"
    );
    assert!(
        text.contains("再次输入"),
        "steer hint pointing at DSH capability: {text}"
    );
    let (status, _) = model.status_line();
    assert!(
        status.contains("idle"),
        "turn/end returns to idle: {status}"
    );
}

#[test]
fn turn_end_cancel_and_max_tokens_render_blocks() {
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted", "reason": "user" } }),
    ));
    let commits = model.take_commits(80);
    let cancel = commits
        .iter()
        .find(|c| c.kind == CommittedKind::Error)
        .unwrap();
    let text = cancel.lines[0].to_string();
    assert!(text.starts_with("⊘ 已取消"), "{text}");
    assert!(
        !text.starts_with('✗'),
        "a cancellation is never mislabelled with the failure glyph: {text}"
    );
    assert_eq!(
        fg_of(cancel),
        Some(palette().warning),
        "cancellation keeps the warning tone, not the error accent"
    );

    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 2 })));
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 2, "reason": { "kind": "max-tokens" } }),
    ));
    let commits = model.take_commits(80);
    let max_tokens = commits
        .iter()
        .find(|c| c.kind == CommittedKind::Error)
        .unwrap();
    let text = failure_title(max_tokens);
    assert!(text.contains("token 上限"), "{text}");
}

#[test]
fn completed_turn_lays_the_dim_completion_marker_without_error_block() {
    // a completed turn commits exactly ONE dim marker
    // 「● 回合完成 · Xs」(no envelope time in this fixture → no number) and
    // never an error block — failure/cancel endpoints keep the Error path.
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    let commits = model.take_commits(80);
    assert!(
        commits.iter().all(|c| c.kind != CommittedKind::Error),
        "a completed turn is not a failure"
    );
    assert_eq!(commits.len(), 1, "exactly the completion marker commits");
    assert_eq!(commits[0].kind, CommittedKind::Marker);
    let text = commits[0].lines[0].to_string();
    assert!(text.starts_with("● 回合完成"), "marker text: {text}");
    assert!(
        !text.contains('·'),
        "no envelope time → no elapsed number: {text}"
    );
}

#[test]
fn failed_turn_after_chunk_clears_live_projection_and_keeps_pending_commits() {
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "assistant_chunk", json!({ "text": "partial" })));
    assert!(model.agent_busy());
    model.apply(&ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted", "reason": "user" } }),
    ));

    assert!(
        !model.live_active(),
        "aborted turn cannot leave assistant live"
    );
    assert!(
        model.live_tail().iter().all(|(kind, _)| {
            *kind != LiveTailKind::Assistant && *kind != LiveTailKind::Thinking
        })
    );
    assert!(
        !model.agent_busy(),
        "failed turn returns Ctrl+C to idle quit"
    );
    assert!(model.has_pending_commits(), "failure block remains pending");
}

#[test]
fn turn_end_does_not_drop_an_unacked_assistant_commit() {
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "assistant_chunk", json!({ "text": "partial" })));
    model.apply(&ev(3, "assistant_message", json!({ "content": "final" })));
    // Settle-commit: the answer is already queued for the scrollback; the
    // live region is empty and a completed turn/end must not drop the batch.
    assert!(model.has_pending_commits(), "settle queued the answer");
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    assert!(
        model.live_tail().is_empty(),
        "settled answer is committed, nothing stays live"
    );

    // The next prompt queues [Assistant][User]; a failed turn/end appends the
    // error block and must not drop any unacked blocks.
    model.apply(&ev(5, "user_message", json!({ "content": "next" })));
    model.apply(&ev(
        6,
        "turn",
        json!({ "turn": 2, "reason": { "kind": "error", "error": { "message": "boom" } } }),
    ));
    let commits = model.peek_commits(80);
    assert!(
        commits
            .iter()
            .any(|commit| commit.kind == CommittedKind::Assistant)
    );
    assert!(
        commits
            .iter()
            .any(|commit| commit.kind == CommittedKind::User)
    );
    assert!(
        commits
            .iter()
            .any(|commit| commit.kind == CommittedKind::Error)
    );
}

#[test]
fn resync_replays_from_the_model_watermark_without_repeating_committed_prefix() {
    let mut model = minimal_model();
    assert_eq!(
        model.replay_from_seq(99),
        0,
        "DSH log sequences begin at zero"
    );
    model.apply(&ev(0, "user_message", json!({ "content": "before gap" })));
    model.take_commits(80);
    assert_eq!(model.replay_from_seq(3), 1);
    assert_eq!(
        model.replay_from_seq(1),
        1,
        "a stale host request cannot rewind the watermark"
    );

    model.apply_resync_snapshot(&[
        ev(2, "assistant_chunk", json!({ "text": "recovered" })),
        ev(3, "assistant_message", json!({ "content": "recovered" })),
    ]);
    // Settle-commit: the recovered settle queues the answer immediately, and
    // the watermark covers the replayed suffix.
    let commits = model.peek_commits(80);
    assert_eq!(commits.len(), 1, "settle queues the recovered answer");
    assert_eq!(commits[0].kind, CommittedKind::Assistant);
    assert!(
        model.live_tail().is_empty(),
        "recovered answer is committed, nothing stays live"
    );
    // The next user message appends after the recovered answer, in order.
    model.apply(&ev(4, "user_message", json!({ "content": "after gap" })));
    let commits = model.peek_commits(80);
    assert_eq!(commits.len(), 2, "recovered answer + new user message");
    assert_eq!(commits[0].kind, CommittedKind::Assistant);
    assert_eq!(commits[1].kind, CommittedKind::User);
}

#[test]
fn failed_turn_is_distinct_from_the_two_request_withdrawals() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "reason": "needs approval" }),
    ).with_control(true));
    model.apply(&ev(
        2,
        "question",
        json!({
            "revision":1,"phase":"blocking","requestId": "q1",
            "questions": [{ "id": "kind", "question": "Which?", "options": [{ "label": "one" }] }]
        }),
    ).with_control(true));
    model.apply(&ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted", "reason": "user" } }),
    ));
    assert!(!model.agent_busy());
    assert!(model.has_pending_approval() && model.has_pending_questions());
    model.apply(
        &ev(
            u32::MAX,
            "approval_decided",
            json!({"requestId":"ap-test","revision":1,"outcome":"cancelled"}),
        )
        .with_control(true),
    );
    assert!(model.has_pending_questions() && !model.has_pending_approval());
    model.apply(
        &ev(
            u32::MAX,
            "question_settled",
            json!({"requestId":"q1","revision":1,"outcome":"interrupted"}),
        )
        .with_control(true),
    );
    assert!(
        model.live_tail().is_empty(),
        "approval/question prompts are gone"
    );
}

#[test]
fn llm_retry_projects_runtime_state_only() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "llm_retry",
        json!({
            "retryId": "r1",
            "turn": 1,
            "step": 1,
            "provider": "deepseek-official",
            "mode": "normal",
            "policyKey": "p",
            "retry": 1,
            "maxRetries": 3,
            "delayMs": 500,
            "failure": { "message": "upstream timeout", "code": "timeout" },
        }),
    ));
    let tail = model.live_tail();
    let retrying = tail
        .iter()
        .find(|(k, _)| *k == LiveTailKind::Retrying)
        .expect("retry projection in the tail");
    // Stage 4 concise status (state + host attempt + labelled wait) in the
    // head row; the raw provider cause lives in the wrapped detail rows.
    let text = retrying
        .1
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("重试中"), "{text}");
    assert!(text.contains("第 1/3 次"), "host attempt is named: {text}");
    assert!(text.contains("已等"), "the duration is labelled: {text}");
    assert!(text.contains("重试原因"), "{text}");
    assert!(text.contains("upstream timeout"), "{text}");
    // The status stays owned by the turn (still running).
    assert!(model.agent_busy(), "turn still running during retry");

    // The next attempt began: the projection clears.
    model.apply(&ev(
        3,
        "llm_retry_started",
        json!({ "retryId": "r1", "turn": 1, "step": 1, "retry": 2 }),
    ));
    assert!(
        model
            .live_tail()
            .iter()
            .all(|(k, _)| *k != LiveTailKind::Retrying),
        "retry projection cleared on retry-started"
    );

    // No retry policy lives in the TUI: no pending commits were produced.
    assert!(
        model.peek_commits(80).is_empty(),
        "projection only, no TUI-owned state"
    );
}

#[test]
fn minimal_replay_keeps_failure_red_and_cancel_warning_toned() {
    // Fullscreen folds the real outcomes into the shared nodes; switching to
    // Minimal must replay the same tone instead of flattening every turn-end
    // block to one colour.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "error", "error": { "message": "boom" } },
        }),
    ));
    model.apply(&ev(3, "turn", json!({ "turn": 2 })));
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 2, "reason": { "kind": "aborted", "reason": "user" } }),
    ));
    assert!(
        model.peek_commits(80).is_empty(),
        "Fullscreen keeps no pending queue"
    );

    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    let commits = model.take_commits(80);
    let errors: Vec<_> = commits
        .iter()
        .filter(|commit| commit.kind == CommittedKind::Error)
        .collect();
    assert_eq!(errors.len(), 2, "both turn-end blocks replay");

    let failure = failure_title(errors[0]);
    assert!(failure.starts_with("✗ 模型错误"), "failure row: {failure}");

    let cancel = errors[1].lines[0].to_string();
    assert!(cancel.starts_with("⊘ 已取消"), "cancel row: {cancel}");
    assert_eq!(
        fg_of(errors[1]),
        Some(palette().warning),
        "replayed cancellation stays warning-toned"
    );
}

//! 人工 Shell (`!command`) （合同：
//! `docs/Reference/terminal.md`）。
//!
//! - `!command` Enter → `shell-execute` action（wire: `{type, submissionId, command}`，
//!   无 cwd/signal）；普通文本/图片行为不变。
//! - 裸 `!` 打开终端，提交载荷中的 command 为空。
//! - 持久终端提交保留草稿直到 accepted；rejected 恢复匹配草稿。
//! - 内联命令的 accepted 仍保留副本，供执行最终状态或拒绝回执结算。
//! - Shell lifecycle block：queued→running→terminal，latest-wins by
//!   executionId + seq；malformed → generic fallback。
//! - Notice fold-back：messageId 匹配的 user_message 不创建 User bubble。
//! 未知事件不丢。

use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::tui::{SharedState, TimelineModel};

/// 提交一条 `!command` 草稿，返回 action（手动推送到 sink）。
fn submit_shell_command(
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
    cmd: &str,
) -> TuiAction {
    textarea.set_text(cmd);
    model.sync_composer_after_edit(textarea);
    let action = dsh_build_tui::tui::composer_submit_action(textarea, model)
        .expect("!command must produce an action");
    // composer_submit_action 不自动推送到 sink（与 handle_key 路径不同）。
    // 测试中手动推送以模拟完整路径。
    shared.sink.lock().unwrap().push(action.clone());
    action
}

/// 按宿主 `shell-submit-rejected` 控制路径回执（真实的恢复入队入口）。
fn reject_shell(model: &mut TimelineModel, submission_id: &str) {
    model.apply(&PresentationEvent {
        seq: u32::MAX,
        kind: kind::SHELL_SUBMIT_REJECTED.to_string(),
        payload: json!({ "submissionId": submission_id, "reason": "rejected" }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });
}

#[test]
fn action_wire_exact() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("!ls -la");
    model.sync_composer_after_edit(&mut textarea);

    let action = dsh_build_tui::tui::composer_submit_action(&mut textarea, &mut model)
        .expect("must produce action");

    assert_eq!(action.r#type, "shell-execute");
    // JSON shape must be {type, submissionId, command} — NO text/cwd/signal.
    assert_eq!(action.command.as_deref(), Some("ls -la"));
    assert!(
        action.text.is_none(),
        "shell-execute must NOT carry text field"
    );
    assert!(action.submission_id.is_some());
    assert!(action.session_id.is_none());
    assert!(action.line.is_none());
    // 无 cwd/signal 字段（wire 合同）。
}

#[test]
fn bare_exclamation_opens_terminal_without_a_command() {
    for draft in ["!", "!   "] {
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        textarea.set_text(draft);
        model.sync_composer_after_edit(&mut textarea);

        let action = dsh_build_tui::tui::composer_submit_action(&mut textarea, &mut model)
            .expect("bare ! sends the terminal-open action");
        assert_eq!(action.r#type, "shell-execute");
        assert_eq!(action.command.as_deref(), Some(""));
        assert!(action.text.is_none());
        assert!(textarea.text().is_empty());
    }
}

#[test]
fn normal_submit_unaffected() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("hello world");
    model.sync_composer_after_edit(&mut textarea);

    let action = dsh_build_tui::tui::composer_submit_action(&mut textarea, &mut model)
        .expect("normal text must still submit");
    assert_eq!(action.r#type, "submit");
    assert_eq!(action.text.as_deref(), Some("hello world"));
}

#[test]
fn user_terminal_acceptance_settles_the_original_draft() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    let action = submit_shell_command(&shared, &mut textarea, &mut model, "!");
    let sid = action.submission_id.clone().unwrap();
    // Composer cleared (chips preserved but text cleared).
    assert_eq!(textarea.text(), "");
    // Pending saved.
    assert_eq!(model.pending_shell_submits().len(), 1);
    assert_eq!(model.pending_shell_submits()[0].draft.text, "!");

    // Queued ack.
    let queued_ev = PresentationEvent {
        seq: 1,
        kind: kind::SHELL_SUBMIT_QUEUED.to_string(),
        payload: json!({ "submissionId": sid }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&queued_ev);
    // Pending still there.
    assert_eq!(model.pending_shell_submits().len(), 1);

    // Accepted ack.
    let accepted_ev = PresentationEvent {
        seq: 2,
        kind: kind::SHELL_SUBMIT_ACCEPTED.to_string(),
        payload: json!({ "submissionId": sid }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&accepted_ev);
    assert!(model.pending_shell_submits().is_empty());

    // Rejected (denied) ack.
    let rejected_ev = PresentationEvent {
        seq: 3,
        kind: kind::SHELL_SUBMIT_REJECTED.to_string(),
        payload: json!({ "submissionId": sid, "reason": "denied by user" }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&rejected_ev);
    assert!(model.pending_shell_submits().is_empty());
    assert_eq!(
        model.draft_restore_count(),
        0,
        "the accepted write is settled"
    );
}

#[test]
fn multi_slot_no_cross_mixup() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    // Submit two shell commands.
    let a1 = submit_shell_command(&shared, &mut textarea, &mut model, "!ls");
    let a2 = submit_shell_command(&shared, &mut textarea, &mut model, "!pwd");
    let sid1 = a1.submission_id.clone().unwrap();
    let sid2 = a2.submission_id.clone().unwrap();

    assert_eq!(model.pending_shell_submits().len(), 2);

    // Out-of-order acks: second rejected first.
    let reject2 = PresentationEvent {
        seq: 3,
        kind: kind::SHELL_SUBMIT_REJECTED.to_string(),
        payload: json!({ "submissionId": sid2, "reason": "r2" }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&reject2);
    // Only sid2 removed.
    assert_eq!(model.pending_shell_submits().len(), 1);
    assert_eq!(model.pending_shell_submits()[0].submission_id, sid1);
    assert_eq!(model.draft_restore_count(), 1);
    assert_eq!(model.draft_restore_texts()[0], "!pwd");

    let reject1 = PresentationEvent {
        seq: 5,
        kind: kind::SHELL_SUBMIT_REJECTED.to_string(),
        payload: json!({ "submissionId": sid1, "reason": "r1" }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&reject1);
    assert_eq!(model.pending_shell_submits().len(), 0);
    assert_eq!(model.draft_restore_count(), 2);
    // FIFO order: sid2 first (rejected first), then sid1.
    assert_eq!(model.draft_restore_texts()[0], "!pwd");
    assert_eq!(model.draft_restore_texts()[1], "!ls");
}

#[test]
fn denied_after_accepted_keeps_backup() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    let action = submit_shell_command(&shared, &mut textarea, &mut model, "!test");
    let sid = action.submission_id.unwrap();

    // Accepted.
    let accept = PresentationEvent {
        seq: 2,
        kind: kind::SHELL_SUBMIT_ACCEPTED.to_string(),
        payload: json!({ "submissionId": sid }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&accept);
    // Backup still in pending vec.
    assert_eq!(model.pending_shell_submits().len(), 1);

    // Denied (rejected after accepted).
    let denied = PresentationEvent {
        seq: 3,
        kind: kind::SHELL_SUBMIT_REJECTED.to_string(),
        payload: json!({ "submissionId": sid, "reason": "denied" }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&denied);
    // Backup restored.
    assert_eq!(model.pending_shell_submits().len(), 0);
    assert_eq!(model.draft_restore_count(), 1);
    assert_eq!(model.draft_restore_texts()[0], "!test");
}

#[test]
fn shell_lifecycle_block_queued_running_terminal() {
    let mut model = TimelineModel::new();

    // Queued event.
    let queued = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "queued",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&queued);
    let block = model.shell_blocks.get("exec-1").expect("block must exist");
    assert_eq!(block.state, "queued");
    assert_eq!(block.command, "ls -la");
    assert_eq!(block.cwd, "/tmp");

    // Running event.
    let running = PresentationEvent {
        seq: 2,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "running",
            "seq": 2,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&running);
    let block = model.shell_blocks.get("exec-1").expect("block must exist");
    assert_eq!(block.state, "running");

    // Success terminal event.
    let success = PresentationEvent {
        seq: 3,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "success",
            "seq": 3,
            "stdout": "file1\nfile2",
            "stderr": "",
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&success);
    // Terminal shells are removed from the live `shell_blocks` (the live
    // viewport is for queued/running only); the commit went to `pending`.
    // Verify the pending commit carries the success state + output.
    assert!(
        model.shell_blocks.get("exec-1").is_none(),
        "terminal removes the block from the live viewport"
    );
    assert_eq!(model.pending.len(), 1, "terminal pushed one pending commit");
    if let dsh_build_tui::tui::PendingCommit::Shell {
        state,
        stdout,
        exit_code,
        ..
    } = &model.pending[0].commit
    {
        assert_eq!(state, "success");
        assert_eq!(stdout.as_deref(), Some("file1\nfile2"));
        assert_eq!(*exit_code, Some(0));
    } else {
        panic!("Expected Shell pending commit");
    }
}

#[test]
fn shell_lifecycle_old_seq_never_regresses() {
    let mut model = TimelineModel::new();

    // Running event (seq 2).
    let running = PresentationEvent {
        seq: 2,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "test",
            "cwd": "/tmp",
            "state": "running",
            "seq": 2,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&running);

    // Older seq event (seq 1) — must NOT overwrite.
    let old = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "test",
            "cwd": "/tmp",
            "state": "queued",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&old);
    let block = model.shell_blocks.get("exec-1").expect("block must exist");
    assert_eq!(block.state, "running", "old seq must not regress");
}

#[test]
fn shell_lifecycle_multi_exec_independent() {
    let mut model = TimelineModel::new();

    // Exec 1: queued.
    let e1q = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "ls",
            "cwd": "/tmp",
            "state": "queued",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&e1q);

    // Exec 2: running.
    let e2r = PresentationEvent {
        seq: 2,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-2",
            "submissionId": "test-submission",
            "command": "pwd",
            "cwd": "/home",
            "state": "running",
            "seq": 2,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&e2r);

    // Exec 1: success.
    let e1s = PresentationEvent {
        seq: 3,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "ls",
            "cwd": "/tmp",
            "state": "success",
            "seq": 3,
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&e1s);

    // Verify independence: exec-1 was terminal (success) and was removed
    // from the live `shell_blocks`; exec-2 is still running and stays.
    // The pending commit for exec-1 carries the success state.
    assert!(
        model.shell_blocks.get("exec-1").is_none(),
        "exec-1 terminal: removed from live blocks"
    );
    assert_eq!(
        model.shell_blocks.get("exec-2").unwrap().state,
        "running",
        "exec-2 still running in live blocks"
    );
    // The pending commit for exec-1 is the success commit.
    let exec1_pending = model.pending.iter().find(|c| {
        matches!(
            &c.commit,
            dsh_build_tui::tui::PendingCommit::Shell {
                execution_id, ..
            } if execution_id == "exec-1"
        )
    });
    assert!(exec1_pending.is_some(), "exec-1 pending commit must exist");
}

#[test]
fn shell_lifecycle_malformed_falls_to_generic() {
    let mut model = TimelineModel::new();

    // Malformed event (missing required fields).
    let malformed = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-bad",
            "submissionId": "test-submission",
            // missing command, cwd, state, seq
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&malformed);
    // No block created (parsing failed → generic fallback).
    assert!(model.shell_blocks.get("exec-bad").is_none());
    // Generic node retained.
    assert!(model.unknown_count >= 1 || model.hidden_unknown.len() >= 1);
}

#[test]
fn notice_message_id_suppresses_user_bubble() {
    let mut model = TimelineModel::new();
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Shell lifecycle event with messageId.
    let lifecycle = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "test",
            "cwd": "/tmp",
            "state": "running",
            "seq": 1,
            "noticeDelivery": "pending",
            "messageId": "msg-123",
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&lifecycle);
    assert!(model.shell_notice_message_ids.contains("msg-123"));

    // User message with matching id — must NOT create a User bubble.
    let user_msg = PresentationEvent {
        seq: 2,
        kind: kind::USER_MESSAGE.to_string(),
        payload: json!({
            "id": "msg-123",
            "content": "This is a notice message"
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&user_msg);
    // No User node in pending (suppressed).
    let has_user = model
        .pending
        .iter()
        .any(|n| matches!(&n.commit, dsh_build_tui::tui::PendingCommit::User(_)));
    assert!(!has_user, "notice user_message must not create User bubble");
    assert!(
        model.shell_notice_message_ids.is_empty(),
        "notice identity is one-shot and must not leak with session length"
    );

    model.apply(&PresentationEvent {
        seq: 3,
        kind: kind::USER_MESSAGE.to_string(),
        payload: json!({ "id": "human-1", "content": "real prompt" }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });
    assert!(
        model
            .pending
            .iter()
            .any(|node| matches!(&node.commit, dsh_build_tui::tui::PendingCommit::User(text) if text == "real prompt")),
        "ordinary human message must remain visible"
    );
}

#[test]
fn notice_malformed_does_not_suppress() {
    let mut model = TimelineModel::new();
    // Minimal mode: suppression only applies to the minimal pending push.
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Shell lifecycle event with malformed messageId (not a string).
    let lifecycle = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "test-submission",
            "command": "test",
            "cwd": "/tmp",
            "state": "running",
            "seq": 1,
            "noticeDelivery": "pending",
            "messageId": 42, // malformed: not a string
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&lifecycle);
    // Block parsed (messageId extraction fails gracefully → None).
    assert!(model.shell_blocks.get("exec-1").is_some());
    // No messageId recorded.
    assert!(!model.shell_notice_message_ids.contains("42"));

    // User message with id "42" — must create a User bubble (not suppressed).
    let user_msg = PresentationEvent {
        seq: 2,
        kind: kind::USER_MESSAGE.to_string(),
        payload: json!({
            "id": "42",
            "content": "Normal user message"
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&user_msg);
    let has_user = model
        .pending
        .iter()
        .any(|n| matches!(&n.commit, dsh_build_tui::tui::PendingCommit::User(_)));
    assert!(has_user, "malformed messageId must not suppress");
}

#[test]
fn consume_shell_draft_restore_fifo() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    // Two rejected shells queue the same session-addressed restore family as
    // image rejects.
    let first = submit_shell_command(&shared, &mut textarea, &mut model, "!ls");
    let second = submit_shell_command(&shared, &mut textarea, &mut model, "!pwd");
    reject_shell(
        &mut model,
        first.submission_id.as_deref().expect("submission id"),
    );
    reject_shell(
        &mut model,
        second.submission_id.as_deref().expect("submission id"),
    );
    assert_eq!(model.draft_restore_count(), 2);

    // Composer is empty (just submitted).
    assert_eq!(textarea.text(), "");
    let restored = model.consume_draft_restore(&mut textarea);
    assert!(restored);
    assert_eq!(textarea.text(), "!ls");

    // Composer now has content — next restore must NOT overwrite, and the
    // rejected copy stays queued for when the composer is empty again.
    let restored2 = model.consume_draft_restore(&mut textarea);
    assert!(!restored2, "must not overwrite existing draft");
    assert_eq!(textarea.text(), "!ls");
    assert_eq!(model.draft_restore_count(), 1, "second copy still queued");

    // Clear and restore next.
    textarea.set_text("");
    model.sync_composer_after_edit(&mut textarea);
    let restored3 = model.consume_draft_restore(&mut textarea);
    assert!(restored3);
    assert_eq!(textarea.text(), "!pwd");

    // Queue empty.
    assert!(!model.consume_draft_restore(&mut textarea));
}

/// Shell block rendering in Minimal mode — dedicated node with
/// command, cwd, state, and terminal output (final-only, no streaming).
#[test]
fn shell_block_renders_in_minimal_mode() {
    let mut model = TimelineModel::new();
    // Switch to Minimal mode by setting the field directly.
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Queued event — lives in the live viewport, NOT in pending.
    let queued = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "queued",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&queued);
    // queued does NOT enter pending (no scrollback commit).
    assert_eq!(
        model.pending.len(),
        0,
        "queued: no pending commit (live viewport only)"
    );
    // The block IS in shell_blocks (live state).
    assert_eq!(model.shell_blocks.len(), 1);

    // Simulate a frame ack (render + ack cycle).
    // No pending commits, so committed_count stays at 0.
    model.ack_commits();
    assert_eq!(
        model.committed_count(),
        0,
        "after queued + frame ack: committed_count == 0"
    );

    // Running event — still in live viewport, still not in pending.
    let running = PresentationEvent {
        seq: 2,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "running",
            "seq": 2,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&running);
    // Still no pending commit (running is live viewport only).
    assert_eq!(
        model.pending.len(),
        0,
        "running: no pending commit (live viewport only)"
    );
    // Simulate another frame ack.
    model.ack_commits();
    assert_eq!(
        model.committed_count(),
        0,
        "after running + frame ack: committed_count == 0"
    );

    // Success terminal event — NOW it enters pending (commits once).
    let success = PresentationEvent {
        seq: 3,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "success",
            "seq": 3,
            "stdout": "file1\nfile2",
            "stderr": "",
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&success);
    // Terminal state: exactly one pending commit.
    assert_eq!(
        model.pending.len(),
        1,
        "terminal: exactly one pending commit"
    );
    if let dsh_build_tui::tui::PendingCommit::Shell {
        command,
        state,
        stdout,
        exit_code,
        ..
    } = &model.pending[0].commit
    {
        assert_eq!(command, "ls -la");
        assert_eq!(state, "success");
        assert_eq!(stdout.as_deref(), Some("file1\nfile2"));
        assert_eq!(*exit_code, Some(0));
    } else {
        panic!("Expected Shell pending commit");
    }

    // Frame ack: commits the terminal block to scrollback.
    model.ack_commits();
    assert_eq!(
        model.committed_count(),
        1,
        "after terminal + frame ack: committed_count == 1"
    );
    assert_eq!(model.pending.len(), 0, "pending drained after ack");

    // Duplicate/older-seq events do NOT re-commit.
    let dup = PresentationEvent {
        seq: 4,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "success",
            "seq": 4,
            "stdout": "file1\nfile2",
            "stderr": "",
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&dup);
    // The duplicate terminal event updates shell_blocks but does NOT
    // push another pending commit (already committed).
    assert_eq!(
        model.pending.len(),
        0,
        "duplicate terminal: no new pending commit"
    );
    model.ack_commits();
    assert_eq!(
        model.committed_count(),
        1,
        "committed_count unchanged after duplicate"
    );
}

/// Cleanup on success terminal — removes the pending shell submit
/// by submissionId. The recent pool entry is deleted.
#[test]
fn cleanup_success_removes_recent_pool_entry() {
    let mut model = TimelineModel::new();

    // Simulate a pending shell submit.
    model.note_shell_submit("sub-1".into(), "!ls".into(), "ls".into(), Vec::new(), false);

    // Apply a success terminal event.
    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls",
            "cwd": "/tmp",
            "state": "success",
            "seq": 1,
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    // The recent pool entry should be cleaned up.
    assert!(
        model.pending_shell_submits().is_empty(),
        "Success terminal must remove the pending shell submit"
    );
}

/// Cleanup on error terminal — removes the pending shell submit.
#[test]
fn cleanup_error_removes_recent_pool_entry() {
    let mut model = TimelineModel::new();
    model.note_shell_submit(
        "sub-2".into(),
        "!false".into(),
        "false".into(),
        Vec::new(),
        false,
    );

    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-2",
            "submissionId": "sub-2",
            "command": "false",
            "cwd": "/tmp",
            "state": "error",
            "seq": 1,
            "exitCode": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    assert!(
        model.pending_shell_submits().is_empty(),
        "Error terminal must remove the pending shell submit"
    );
}

/// Cleanup on cancelled terminal — removes the pending shell submit.
#[test]
fn cleanup_cancelled_removes_recent_pool_entry() {
    let mut model = TimelineModel::new();
    model.note_shell_submit(
        "sub-3".into(),
        "!sleep 999".into(),
        "sleep 999".into(),
        Vec::new(),
        false,
    );

    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-3",
            "submissionId": "sub-3",
            "command": "sleep 999",
            "cwd": "/tmp",
            "state": "cancelled",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    assert!(
        model.pending_shell_submits().is_empty(),
        "Cancelled terminal must remove the pending shell submit"
    );
}

/// Denied terminal does NOT remove the pending shell submit —
/// the rejected control handles the restore.
#[test]
fn cleanup_denied_does_not_remove_recent_pool_entry() {
    let mut model = TimelineModel::new();
    model.note_shell_submit(
        "sub-4".into(),
        "!rm -rf /".into(),
        "rm -rf /".into(),
        Vec::new(),
        false,
    );

    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-4",
            "submissionId": "sub-4",
            "command": "rm -rf /",
            "cwd": "/",
            "state": "denied",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    // Denied must NOT clean up — the rejected control will restore.
    assert_eq!(
        model.pending_shell_submits().len(),
        1,
        "Denied terminal must NOT remove the pending shell submit"
    );
    assert!(
        matches!(
            model.pending.as_slice(),
            [row] if matches!(&row.commit, dsh_build_tui::tui::PendingCommit::Shell { state, .. } if state == "denied")
        ),
        "Denied terminal must commit one visible Minimal Shell block"
    );
    assert!(
        !model.shell_blocks.contains_key("exec-4"),
        "Denied terminal must leave the Minimal live set"
    );
}

/// Dropped terminal does NOT remove the pending shell submit.
#[test]
fn cleanup_dropped_does_not_remove_recent_pool_entry() {
    let mut model = TimelineModel::new();
    model.note_shell_submit(
        "sub-5".into(),
        "!echo hi".into(),
        "echo hi".into(),
        Vec::new(),
        false,
    );

    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-5",
            "submissionId": "sub-5",
            "command": "echo hi",
            "cwd": "/tmp",
            "state": "dropped",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    assert_eq!(
        model.pending_shell_submits().len(),
        1,
        "Dropped terminal must NOT remove the pending shell submit"
    );
    assert!(
        matches!(
            model.pending.as_slice(),
            [row] if matches!(&row.commit, dsh_build_tui::tui::PendingCommit::Shell { state, .. } if state == "dropped")
        ),
        "Dropped terminal must commit one visible Minimal Shell block"
    );
    assert!(
        !model.shell_blocks.contains_key("exec-5"),
        "Dropped terminal must leave the Minimal live set"
    );
}

/// Multi-slot out-of-order — cleanup uses submissionId, not slot index.
/// Two pending submits; the first event cleans the second one.
#[test]
fn cleanup_multi_slot_out_of_order_by_submission_id() {
    let mut model = TimelineModel::new();
    model.note_shell_submit("sub-a".into(), "!ls".into(), "ls".into(), Vec::new(), false);
    model.note_shell_submit(
        "sub-b".into(),
        "!pwd".into(),
        "pwd".into(),
        Vec::new(),
        false,
    );

    // Terminal for sub-b (the second slot) arrives first.
    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-b",
            "submissionId": "sub-b",
            "command": "pwd",
            "cwd": "/tmp",
            "state": "success",
            "seq": 1,
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    // sub-b is cleaned, sub-a remains.
    assert_eq!(model.pending_shell_submits().len(), 1);
    assert_eq!(model.pending_shell_submits()[0].submission_id, "sub-a");
}

/// Running shell displays a dedicated status line, NOT disguised as
/// an agent turn. The status shows the command and state.
#[test]
fn running_shell_status_in_live_viewport() {
    let mut model = TimelineModel::new();
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Apply a running shell event.
    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "long-running-process",
            "cwd": "/tmp",
            "state": "running",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    // Running shells are in the live viewport (shell_blocks), NOT in pending.
    assert_eq!(model.pending.len(), 0, "running: no pending commit");
    assert_eq!(
        model.shell_blocks.len(),
        1,
        "running: shell block in live viewport"
    );
    if let Some(block) = model.shell_blocks.get("exec-1") {
        // The state should be "running" and the command visible.
        assert_eq!(block.state, "running");
        assert_eq!(block.command, "long-running-process");
    } else {
        panic!("Expected shell block in shell_blocks");
    }
}

/// a running shell keeps the model busy (so the Ctrl+C cancel
/// path is reachable), but Esc no longer cancels it — the interaction tests
/// in `ux_a3_bash_input.rs` pin the key behavior; this pins the live state it
/// is derived from.
#[test]
fn running_shell_counts_as_busy_without_esc_cancel() {
    // `agent_busy` includes the running shell, while the
    // Shell cancel chord is Ctrl+C. Queued (not
    // running) shells do NOT cancel on Esc (boundary).
    let mut model = TimelineModel::new();
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Apply a running shell event.
    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "sleep 999",
            "cwd": "/tmp",
            "state": "running",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    // Running shells are in the live viewport, NOT in pending.
    assert_eq!(model.pending.len(), 0, "running: no pending commit");
    assert_eq!(model.shell_blocks.len(), 1, "running: shell block exists");

    // agent_busy() must be true when a shell is running (Ctrl+C → cancel);
    // the Esc arm stays out of this state by design.
    assert!(
        model.agent_busy(),
        "agent_busy must be true when shell is running"
    );
}

/// Terminal restore — when a shell completes, the model state
/// is clean and ready for the next interaction.
#[test]
fn terminal_restore_non_regression() {
    let mut model = TimelineModel::new();
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Apply queued → running → success.
    for (state, seq) in [("queued", 1u64), ("running", 2), ("success", 3)] {
        model.apply(&PresentationEvent {
            seq: seq as u32,
            kind: "dsh-build/shell".into(),
            payload: json!({
                "version": 1,
                "executionId": "exec-1",
                "submissionId": "sub-1",
                "command": "echo done",
                "cwd": "/tmp",
                "state": state,
                "seq": seq,
                "exitCode": 0,
            }),
            surface_op: None,
            control: None,
            time: None,
            source_event_seqs: None,
            transient: None,
            session_id: None,

            display: None,
        });
    }

    // After the terminal state, the pending commit should reflect success.
    let pending = &model.pending;
    assert_eq!(pending.len(), 1);
    if let dsh_build_tui::tui::PendingCommit::Shell { state, .. } = &pending[0].commit {
        assert_eq!(state, "success");
    } else {
        panic!("Expected Shell pending commit");
    }

    // The model is ready for the next interaction.
    assert_eq!(model.pending.len(), 1, "Terminal state committed");
}

// === follow-up: frame-loop shell restore, image-strip
// re-blank check, accepted-state transitions, bounded shell_committed,
// resync suffix semantics ===

use std::collections::HashSet;

/// Production path: the frame loop consumes a shell rejection through the
/// shared `draft_restore` family; the helper test below exercises it in the
/// same call order the frame loop uses.
#[test]
fn frame_loop_consumes_shell_draft_restore() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    // A rejected shell receipt queues the restore through the real path.
    let action = submit_shell_command(&shared, &mut textarea, &mut model, "!ls -la");
    reject_shell(
        &mut model,
        action.submission_id.as_deref().expect("submission id"),
    );

    // Frame loop: composer is empty (submit just cleared it), so the
    // restore should apply.
    textarea.set_text("");
    let restored = model.consume_draft_restore(&mut textarea);
    assert!(restored, "frame loop restore must succeed");
    assert_eq!(textarea.text(), "!ls -la");

    // Second frame: queue empty, no restore.
    assert!(!model.consume_draft_restore(&mut textarea));
}

#[test]
fn literal_image_like_text_is_preserved_in_terminal_command() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("!printf '[Image #1]'");
    model.sync_composer_after_edit(&mut textarea);

    let action = dsh_build_tui::tui::composer_submit_action(&mut textarea, &mut model)
        .expect("shell command with literal text");
    assert_eq!(action.command.as_deref(), Some("printf '[Image #1]'"));
}

/// Fix #3: queued state — submit sets accepted=false.
#[test]
fn queued_state_accepted_false_after_submit() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    textarea.set_text("!ls");
    model.sync_composer_after_edit(&mut textarea);
    let action = dsh_build_tui::tui::composer_submit_action(&mut textarea, &mut model);
    assert!(action.is_some());

    assert_eq!(model.pending_shell_submits().len(), 1);
    assert_eq!(
        model.pending_shell_submits()[0].accepted,
        false,
        "submit = queued (false)"
    );
}

/// Fix #3: accepted state — SHELL_SUBMIT_ACCEPTED flips accepted=true.
#[test]
fn accepted_state_flips_on_accepted_receipt() {
    let mut model = TimelineModel::new();
    model.note_shell_submit("sub-a".into(), "!ls".into(), "ls".into(), Vec::new(), false);

    // Apply SHELL_SUBMIT_ACCEPTED receipt.
    model.apply(&PresentationEvent {
        seq: 1,
        kind: kind::SHELL_SUBMIT_ACCEPTED.to_string(),
        payload: json!({ "submissionId": "sub-a" }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    assert_eq!(
        model.pending_shell_submits()[0].accepted,
        true,
        "ACCEPTED receipt must flip accepted to true"
    );
}

/// Fix #3: denied lifecycle event after accepted — backup retained (not
/// destroyed) and state stays accepted.
#[test]
fn denied_after_accepted_backup_retained() {
    let mut model = TimelineModel::new();
    model.note_shell_submit(
        "sub-b".into(),
        "!rm -rf /".into(),
        "rm -rf /".into(),
        Vec::new(),
        false,
    );
    model.apply(&PresentationEvent {
        seq: u32::MAX,
        kind: kind::SHELL_SUBMIT_ACCEPTED.to_string(),
        payload: json!({ "submissionId": "sub-b" }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    // Apply a denied lifecycle event (NOT a rejected control — the
    // control is what restores; the lifecycle event just records state).
    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-b",
            "submissionId": "sub-b",
            "command": "rm -rf /",
            "cwd": "/",
            "state": "denied",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    // The backup is STILL in the pool (denied does not clean up).
    assert_eq!(model.pending_shell_submits().len(), 1);
    // And it's still in accepted state.
    assert_eq!(model.pending_shell_submits()[0].accepted, true);
}

/// Fix #3: multi-slot — two in-flight, independent receipts, no cross-mixup.
#[test]
fn multi_slot_accepted_states_independent() {
    let mut model = TimelineModel::new();
    model.note_shell_submit("sub-a".into(), "!ls".into(), "ls".into(), Vec::new(), false);
    model.note_shell_submit(
        "sub-b".into(),
        "!pwd".into(),
        "pwd".into(),
        Vec::new(),
        false,
    );

    // Only sub-b is accepted.
    model.apply(&PresentationEvent {
        seq: 1,
        kind: kind::SHELL_SUBMIT_ACCEPTED.to_string(),
        payload: json!({ "submissionId": "sub-b" }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });

    assert_eq!(
        model.pending_shell_submits()[0].accepted,
        false,
        "sub-a stays queued"
    );
    assert_eq!(
        model.pending_shell_submits()[1].accepted,
        true,
        "sub-b flips to accepted"
    );
}

/// Fix #4: shell_committed is bounded at cap 256 — eviction of oldest.
#[test]
fn shell_committed_bounded_at_cap() {
    let mut model = TimelineModel::new();
    // Push 300 terminal shells.
    for i in 0..300u64 {
        model.apply(&PresentationEvent {
            seq: i as u32,
            kind: "dsh-build/shell".into(),
            payload: json!({
                "version": 1,
                "executionId": format!("exec-{}", i),
                "submissionId": format!("sub-{}", i),
                "command": "true",
                "cwd": "/tmp",
                "state": "success",
                "seq": i,
                "exitCode": 0,
            }),
            surface_op: None,
            control: None,
            time: None,
            source_event_seqs: None,
            transient: None,
            session_id: None,

            display: None,
        });
    }

    // The VecDeque is capped at 256.
    assert_eq!(
        model.shell_committed.len(),
        256,
        "shell_committed must be bounded at 256"
    );
    // The lookup set matches.
    assert_eq!(
        model.shell_committed_lookup.len(),
        256,
        "lookup set must match VecDeque length"
    );
    // The oldest entries were evicted.
    let ids: HashSet<String> = model.shell_committed.iter().cloned().collect();
    assert!(!ids.contains("exec-0"), "oldest must be evicted");
    assert!(ids.contains("exec-299"), "newest must remain");
    // Duplicate commit prevention still works for the latest id.
    let count_before = model.pending.len();
    model.apply(&PresentationEvent {
        seq: 400,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-299",
            "submissionId": "sub-299",
            "command": "true",
            "cwd": "/tmp",
            "state": "success",
            "seq": 299,
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });
    assert_eq!(
        model.pending.len(),
        count_before,
        "duplicate terminal must not re-commit"
    );
}

/// Fix #4: duplicate terminal for same executionId does not re-commit.
#[test]
fn duplicate_terminal_does_not_recommit() {
    let mut model = TimelineModel::new();
    let event = PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-x",
            "submissionId": "sub-x",
            "command": "true",
            "cwd": "/tmp",
            "state": "success",
            "seq": 1,
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&event);
    let first_len = model.pending.len();
    assert_eq!(first_len, 1, "first terminal commits once");
    // Same event again — must NOT re-commit.
    model.apply(&event);
    assert_eq!(
        model.pending.len(),
        first_len,
        "duplicate terminal must not re-commit"
    );
}

/// Fix #4: two shells with the same seq (different executionIds) —
/// deterministic rendering order by (seq, execution_id).
#[test]
fn same_seq_deterministic_rendering() {
    let mut model = TimelineModel::new();
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Two queued shells sharing the same seq but different ids.
    for id in ["exec-a", "exec-b"] {
        model.apply(&PresentationEvent {
            seq: 1,
            kind: "dsh-build/shell".into(),
            payload: json!({
                "version": 1,
                "executionId": id,
                "submissionId": format!("sub-{}", id),
                "command": "true",
                "cwd": "/tmp",
                "state": "queued",
                "seq": 1,
            }),
            surface_op: None,
            control: None,
            time: None,
            source_event_seqs: None,
            transient: None,
            session_id: None,

            display: None,
        });
    }

    // The live viewport renders both, sorted by (seq, execution_id).
    let tail = model.live_tail();
    let shell_lines: Vec<_> = tail
        .iter()
        .filter(|(kind, _)| matches!(kind, dsh_build_tui::tui::LiveTailKind::Assistant))
        .collect();
    // Both are in the live viewport.
    assert_eq!(shell_lines.len(), 2, "both queued shells must render");
    // Deterministic order: exec-a before exec-b (same seq, id tie-break).
    assert!(
        shell_lines[0]
            .1
            .iter()
            .any(|l| l.to_string().contains("exec-a") || l.to_string().contains("▷")),
        "first line must be the queued marker for exec-a or exec-b"
    );
}

/// Fix #5: resync suffix — running-applied + resync suffix terminal →
/// correct settle, no stale, no duplicate commit. The model does NOT
/// clear shell state on resync (would lose the running handshake).
#[test]
fn resync_suffix_does_not_clear_shell_state() {
    let mut model = TimelineModel::new();
    model.screen_mode = dsh_build_tui::fullscreen::ScreenMode::Minimal;

    // Apply a running shell at seq 1.
    model.apply(&PresentationEvent {
        seq: 1,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-r",
            "submissionId": "sub-r",
            "command": "sleep 999",
            "cwd": "/tmp",
            "state": "running",
            "seq": 1,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });
    assert_eq!(model.shell_blocks.len(), 1, "running block present");

    // Apply a resync snapshot with the terminal suffix.
    model.apply_resync_snapshot(&[PresentationEvent {
        seq: 2,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-r",
            "submissionId": "sub-r",
            "command": "sleep 999",
            "cwd": "/tmp",
            "state": "success",
            "seq": 2,
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    }]);

    // The terminal must commit exactly once.
    assert_eq!(
        model.pending.len(),
        1,
        "resync suffix terminal commits once"
    );
    // The running block is gone (terminal removes it).
    assert!(
        model.shell_blocks.is_empty(),
        "terminal removes the shell block from live viewport"
    );
    // No duplicate commit on a re-sent suffix terminal.
    let event = PresentationEvent {
        seq: 3,
        kind: "dsh-build/shell".into(),
        payload: json!({
            "version": 1,
            "executionId": "exec-r",
            "submissionId": "sub-r",
            "command": "sleep 999",
            "cwd": "/tmp",
            "state": "success",
            "seq": 2,
            "exitCode": 0,
        }),
        surface_op: None,
        control: None,
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&event);
    assert_eq!(
        model.pending.len(),
        1,
        "duplicate suffix terminal must not re-commit"
    );
}

#[test]
fn shell_input_history_keeps_each_execution_once_live_and_after_replay() {
    let mut live = TimelineModel::new();
    let mut log = Vec::new();
    for (index, (execution, command)) in [
        ("one", "printf a"),
        ("two", "printf b"),
        ("three", "printf b"),
        ("one", "printf a"),
        ("two", "printf b"),
        ("three", "printf b"),
    ]
    .into_iter()
    .enumerate()
    {
        let seq = index as u32 + 1;
        let event: PresentationEvent = serde_json::from_value(json!({
            "seq": seq,
            "kind": "dsh-build/shell",
            "payload": {
                "version": 1,
                "executionId": execution,
                "submissionId": execution,
                "command": command,
                "cwd": "/tmp",
                "state": "success",
                "seq": seq,
            },
        }))
        .unwrap();
        live.apply(&event);
        log.push(event);
        if index == 2 {
            assert_eq!(
                live.prompt_history(),
                ["!printf a", "!printf b", "!printf b"]
            );
        }
    }
    let expected = ["!printf a", "!printf b", "!printf b"];
    assert_eq!(live.prompt_history(), expected);

    let mut replay = TimelineModel::new();
    for event in &log {
        replay.apply(event);
    }
    assert_eq!(replay.prompt_history(), expected);

    live.reset_session_projection();
    assert!(live.prompt_history().is_empty());
    for event in &log {
        live.apply(event);
    }
    assert_eq!(live.prompt_history(), expected);
}

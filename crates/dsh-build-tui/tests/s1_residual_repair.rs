//! residual repair — focused public-surface regressions for the coordinator's
//! –corrections. Synthetic presentation events; no provider/PTY.
//!
//! These tests pin the existing approved change, not a new standard: the log
//! occurrence interval, exact raw/rendered copy mapping, one derived
//! Tool/Shell/JobOutput outcome, flags-only completeness, raw user source, and
//! partial error identity.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNode, FullscreenNodeKind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

fn durable(seq: u32, name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, name, payload)
}
fn control(name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, name, payload).with_control(true)
}
fn chat(session: &str, generation: u64) -> PresentationEvent {
    control(
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": generation, "cwd": "/tmp" }),
    )
}
fn call(seq: u32, turn: u32, step: u32, id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": turn, "step": step, "callId": id, "name": "bash",
            "arguments": "{\"command\":\"probe\"}",
            "view": { "card": "terminal", "title": format!("bash {id}") },
        }),
    )
}
fn result(seq: u32, turn: u32, step: u32, id: &str, out: &str, time: f64) -> PresentationEvent {
    let mut event = durable(
        seq,
        kind::TOOL_RESULT,
        json!({
            "turn": turn, "step": step, "name": "bash", "callId": id,
            "isError": false, "rawContent": [{ "type": "text", "text": out }],
            "rawMeta": { "exitCode": 0 },
            "view": { "card": "terminal", "title": format!("bash {id}"), "output": out },
        }),
    );
    event.time = Some(time);
    event
}
fn reg(seq: u32, job: &str, id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job, "owner": "parent", "kind": "bash",
            "label": format!("label-{job}"), "startedAt": 100.0,
            "toolCall": { "callId": id, "rootCallId": id },
        }),
    )
}
fn settled(
    seq: u32,
    job: &str,
    id: &str,
    status: &str,
    detail: &str,
    at: f64,
) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_SETTLED,
        json!({
            "jobId": job, "owner": "parent", "kind": "bash",
            "label": format!("label-{job}"), "startedAt": 100.0,
            "finishedAt": at, "status": status, "cause": "kill",
            "producerReported": true, "detail": detail,
            "toolCall": { "callId": id, "rootCallId": id },
        }),
    )
}
fn batch(job: &str, chunks: Value, flags: Value) -> PresentationEvent {
    let mut payload = json!({
        "sessionId": "parent", "generation": 1, "jobId": job,
        "jobOwner": "parent", "jobKind": "bash", "jobLabel": format!("label-{job}"),
        "chunks": chunks, "fromTotal": 0, "toTotal": 64,
        "lossy": false, "channels": ["stdout"],
    });
    if let Some(object) = flags.as_object() {
        for (key, value) in object {
            payload[key] = value.clone();
        }
    }
    control(kind::JOB_OUTPUT, payload)
}
fn tools(model: &TimelineModel) -> Vec<&FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Tool)
        .collect()
}
fn nodes(model: &TimelineModel, kind: FullscreenNodeKind) -> Vec<&FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == kind)
        .collect()
}
fn tool<'a>(model: &'a TimelineModel, call_id: &str) -> &'a FullscreenNode {
    tools(model)
        .into_iter()
        .find(|node| node.execution_call_id() == Some(call_id))
        .expect("tool node")
}
fn viewport(model: &mut TimelineModel) -> String {
    model
        .fullscreen_mut()
        .viewport(120, 80)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}
fn section_copies(node: &FullscreenNode) -> Vec<String> {
    node.execution_sections()
        .iter()
        .flat_map(|section| section.lines.iter().filter_map(|line| line.copy.clone()))
        .collect()
}

// /occurrence interval, no one-candidate join, no sticky steal.

#[test]
fn registration_after_the_result_stays_unknown_and_visible() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-1"));
    model.apply(&result(2, 1, 1, "call-1", "RESULT-BEFORE-REG\n", 1_000.0));
    model.apply(&reg(3, "job-late", "call-1"));
    let node = tool(&model, "call-1");
    assert!(
        node.linked_job_ids().is_empty(),
        "no interval proof, no join"
    );
    let provisional = nodes(&model, FullscreenNodeKind::JobOutput);
    assert_eq!(
        provisional.len(),
        1,
        "the real job stays visible as UNKNOWN"
    );
}

#[test]
fn invalid_reused_id_order_never_steals_the_older_execution() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-reused"));
    model.apply(&result(2, 1, 1, "call-reused", "FIRST-TURN\n", 1_000.0));
    // Turn 2's registration is delivered first, but its seq (3) is before the
    // later call (4), so no interval proves it belongs to either occurrence.
    model.apply(&reg(3, "job-2", "call-reused"));
    model.apply(&batch(
        "job-2",
        json!([{ "at": 0, "text": "SECOND-OUTPUT\n", "channel": "stdout" }]),
        json!({}),
    ));
    model.apply(&call(4, 2, 1, "call-reused"));
    model.apply(&result(5, 2, 1, "call-reused", "SECOND-TURN\n", 2_000.0));
    let first = tools(&model)
        .into_iter()
        .find(|node| node.body.contains("FIRST-TURN"))
        .expect("first turn");
    assert!(
        !first.linked_job_ids().contains(&"job-2".to_string()),
        "the older occurrence must not be stolen"
    );
    assert!(
        !section_copies(first)
            .iter()
            .any(|copy| copy.contains("SECOND-OUTPUT")),
        "the later job's bytes stay off the older execution"
    );
    let second = tools(&model)
        .into_iter()
        .find(|node| node.body.contains("SECOND-TURN"))
        .expect("second turn");
    assert!(
        second.linked_job_ids().is_empty(),
        "an unproven order stays explicitly UNKNOWN"
    );
    assert!(!nodes(&model, FullscreenNodeKind::JobOutput).is_empty());
}

#[test]
fn realistic_reordered_registration_joins_its_actual_occurrence() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    // Durable order: call(1) < registration(2) < result(3); delivery order is
    // registration → output → late call → result.
    model.apply(&reg(2, "job-1", "call-1"));
    model.apply(&batch(
        "job-1",
        json!([{ "at": 0, "text": "EARLY\n", "channel": "stdout" }]),
        json!({}),
    ));
    model.apply(&call(1, 1, 1, "call-1"));
    model.apply(&result(3, 1, 1, "call-1", "canonical\n", 1_000.0));
    assert_eq!(tools(&model).len(), 1);
    assert!(nodes(&model, FullscreenNodeKind::JobOutput).is_empty());
    let node = tool(&model, "call-1");
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
    assert_eq!(section_copies(node), vec!["EARLY".to_string()]);
    assert_eq!(node.body.matches("canonical").count(), 1);
}

// /exact source copy; no channel gutter/chrome.

#[test]
fn selected_observer_block_copy_preserves_retained_whitespace_and_blank_lines() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-1"));
    model.apply(&reg(2, "job-1", "call-1"));
    model.apply(&result(3, 1, 1, "call-1", "CANONICAL\n", 1_000.0));
    model.apply(&batch(
        "job-1",
        json!([{ "at": 0, "text": "A  \n\nB\n", "channel": "stdout" }]),
        json!({}),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    model.fullscreen_mut().viewer_lines(120, 80);
    let mut copy = model.presentation().selected_reader_block_text();
    for _ in 0..40 {
        if copy
            .as_deref()
            .is_some_and(|text| text.contains("A  \n\nB"))
        {
            break;
        }
        assert!(
            model
                .fullscreen_mut()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
        );
        copy = model.presentation().selected_reader_block_text();
    }
    let copy = copy.expect("observer block copy");
    assert!(
        copy.contains("A  \n\nB"),
        "source spaces/blank lines preserved: {copy:?}"
    );
    assert!(!copy.contains("[stdout]"), "gutter is chrome: {copy:?}");
    assert!(
        !copy.contains("后台观察输出"),
        "section header is chrome: {copy:?}"
    );
}

#[test]
fn provisional_copy_has_no_channel_gutter_or_second_body() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&batch(
        "job-u",
        json!([{ "at": 0, "text": "PROVISIONAL-BYTES\n", "channel": "stdout" }]),
        json!({}),
    ));
    model.fullscreen_mut().jump_end();
    let selected = model
        .fullscreen_mut()
        .copy_text()
        .expect("selected block primary source");
    assert_eq!(selected, "PROVISIONAL-BYTES\n", "block copy has no gutter");
    model.fullscreen_mut().open_viewer();
    let whole = model
        .fullscreen_mut()
        .viewer_copy_text()
        .expect("provisional primary source");
    assert_eq!(whole, "PROVISIONAL-BYTES\n");
    model.fullscreen_mut().viewer_lines(120, 80);
    let visible = model
        .presentation()
        .selected_reader_block_text()
        .expect("selected observer block");
    assert!(!visible.contains("[stdout]"));
    assert_eq!(visible, "PROVISIONAL-BYTES\n");
}

// member order survives physical wrapping.

#[test]
fn wrapped_member_rows_keep_registration_order() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-1"));
    model.apply(&reg(2, "job-1", "call-1"));
    model.apply(&reg(3, "job-2", "call-1"));
    model.apply(&result(4, 1, 1, "call-1", "canonical\n", 1_000.0));
    model.apply(&settled(
        5,
        "job-1",
        "call-1",
        "failed",
        "DETAIL-ALPHA-0123456789ABCDEF",
        2_000.0,
    ));
    model.apply(&settled(
        6,
        "job-2",
        "call-1",
        "failed",
        "DETAIL-BETA-0123456789ABCDEF",
        3_000.0,
    ));
    let rows: Vec<String> = model
        .fullscreen_mut()
        .viewport(28, 120)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect();
    let alpha = rows
        .iter()
        .position(|row| row.contains("DETAIL-ALPHA"))
        .expect("alpha row");
    let beta = rows
        .iter()
        .position(|row| row.contains("DETAIL-BETA"))
        .expect("beta row");
    assert!(
        alpha < beta,
        "registration order: alpha={alpha} beta={beta}"
    );
}

// completeness facts survive zero chunks.

#[test]
fn flags_only_sections_and_rows_keep_completeness_facts() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-1"));
    model.apply(&reg(2, "job-1", "call-1"));
    model.apply(&result(3, 1, 1, "call-1", "canonical\n", 1_000.0));
    model.apply(&batch(
        "job-1",
        json!([]),
        json!({
            "lossy": true,
            "truncatedHead": true,
            "spillPaths": ["/tmp/all-evicted.spill"]
        }),
    ));
    let node = tool(&model, "call-1");
    let section = node
        .execution_sections()
        .first()
        .expect("metadata-only section");
    assert!(section.lines.is_empty());
    assert!(section.banners.iter().any(|b| b.contains("前段输出已截断")));
    assert!(section.banners.iter().any(|b| b.contains("输出已落盘")));
    assert!(
        !node.execution_rows().is_empty(),
        "collapsed hint names the limit"
    );
    let card = viewport(&mut model);
    assert!(card.contains("前段输出已截断") || card.contains("输出已落盘"));
}

// actual manual-Shell background frame, default fold preserved.

#[test]
fn manual_shell_background_frame_shows_launch_hint_and_terminal_status() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&durable(
        1,
        "dsh-build/shell",
        json!({
            "version": 1, "executionId": "shell-1", "submissionId": "sub-1",
            "command": "echo TOKEN && sleep 40", "cwd": "/tmp",
            "state": "success", "seq": 1, "background": true, "jobId": "bash-2",
        }),
    ));
    model.apply(&reg(2, "bash-2", "shell-call-1"));
    model.apply(&batch(
        "bash-2",
        json!([{ "at": 0, "text": "TOKEN\n", "channel": "stdout" }]),
        json!({}),
    ));
    model.apply(&settled(
        3,
        "bash-2",
        "shell-call-1",
        "killed",
        "cancelled from dsh-build TUI",
        2_000.0,
    ));
    let shell = nodes(&model, FullscreenNodeKind::Shell)
        .into_iter()
        .next()
        .expect("one shell node");
    assert!(!shell.collapsed, "existing default fold is preserved");
    assert!(
        !shell.body.contains("✓ success"),
        "launch is not completion"
    );
    assert!(shell.body.contains("✓"));
    assert!(shell.linked_job_ids() == ["bash-2".to_string()]);
    assert!(!shell.execution_rows().is_empty());
    let text = viewport(&mut model);
    assert!(
        text.contains("Job output") || text.contains("后台输出"),
        "retained-output hint: {text}"
    );
    assert!(text.contains("stdout"), "real channel: {text}");
    assert!(text.contains("TOKEN"), "observed bytes: {text}");
    assert!(
        text.contains("Job stopped") || text.contains("后台任务已终止"),
        "terminal status visible: {text}"
    );
    assert!(nodes(&model, FullscreenNodeKind::JobOutput).is_empty());
}

#[test]
fn e_on_an_expanded_non_foldable_shell_does_not_hide_the_body() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&durable(
        1,
        "dsh-build/shell",
        json!({
            "version": 1, "executionId": "shell-1", "submissionId": "sub-1",
            "command": "echo TOKEN && sleep 40", "cwd": "/tmp",
            "state": "success", "seq": 1, "background": true, "jobId": "bash-2",
        }),
    ));
    model.apply(&reg(2, "bash-2", "shell-call-1"));
    model.apply(&batch(
        "bash-2",
        json!([{ "at": 0, "text": "TOKEN\n", "channel": "stdout" }]),
        json!({}),
    ));
    model.fullscreen_mut().jump_end();
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    assert!(
        model.fullscreen_mut().handle_key(&tab),
        "focus the timeline"
    );
    let key = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE);
    assert!(model.fullscreen_mut().handle_key(&key));
    let shell = nodes(&model, FullscreenNodeKind::Shell)
        .into_iter()
        .next()
        .expect("shell");
    assert!(
        !shell.collapsed,
        "non-foldable Shell keeps its existing body"
    );
    let text = viewport(&mut model);
    assert!(text.contains("TOKEN"), "{text}");
}

// raw user source; partial error identity.

#[test]
fn user_source_survives_as_raw_public_data() {
    let source = json!({
        "kind": "agent-instructions",
        "form": "instructions",
        "name": "AGENTS.md",
        "changes": [{ "path": "AGENTS.md", "op": "clear" }]
    });
    let mut model = TimelineModel::new();
    model.apply(&durable(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "INJECTED", "source": source }),
    ));
    let user = nodes(&model, FullscreenNodeKind::User)
        .into_iter()
        .next()
        .expect("user node");
    assert_eq!(user.user_source(), Some(&source));
}

#[test]
fn partial_error_identity_keeps_the_present_half() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-err"));
    model.apply(&durable(
        2,
        kind::TOOL_RESULT,
        json!({
            "turn": 1, "step": 1, "name": "bash", "callId": "call-err",
            "isError": true, "rawContent": [{ "type": "text", "text": "denied" }],
            "errorName": "ToolDenied",
            "view": { "card": "terminal", "title": "bash call-err", "output": "denied" },
        }),
    ));
    let node = tool(&model, "call-err");
    assert_eq!(node.result_error_name(), Some("ToolDenied"));
    assert_eq!(node.result_error_code(), None);
    assert_eq!(node.result_error_identity(), None, "no fabricated pair");
}

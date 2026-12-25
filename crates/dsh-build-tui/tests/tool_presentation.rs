//! Tool-presentation acceptance tests (presentation-model note:
//! `[test: crates/dsh-build-tui/tests/tool_presentation.rs]`).
//!
//! The renderer only interprets the stable DSH `ToolCallView` /
//! `ToolResultView` DTOs (produced by `ctx.tools.get` +
//! `presentCall/presentResult` on the TS side, generic fallback guaranteed):
//! - terminal cards fold long output (bash 长输出折叠);
//! - diff cards render +/− hunks (edit/diff);
//! - read cards show a numbered window; every model call prints one action
//!   title by default and expands through the real `/expand` entry;
//! - search/web cards summarize;
//! - a missing view (unknown tool) falls back to the generic card.

#[path = "support/reading.rs"]
mod reading;
use reading::Gesture;
use serde_json::json;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{CommittedKind, TimelineModel, handle_key};
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
}

fn tool_call(name: &str, view: serde_json::Value) -> PresentationEvent {
    ev(
        1,
        "tool_call",
        json!({ "name": name, "callId": "c1", "view": view }),
    )
}

fn tool_result(name: &str, view: serde_json::Value, failed: bool) -> PresentationEvent {
    let mut payload = json!({ "name": name, "callId": "c1", "view": view });
    if failed {
        payload["error"] = json!(true);
    }
    ev(2, "tool_result", payload)
}

#[test]
fn generic_fallback_renders_title_and_content() {
    let mut model = minimal_model();
    // Unknown tool: the TS bridge guarantees a generic view even when the
    // definition is absent — the renderer still handles a bare fallback.
    model.apply(&tool_call(
        "mystery.tool",
        json!({ "card": "generic", "title": "mystery.tool", "kind": "other" }),
    ));
    let tail = model.live_tail();
    assert!(
        tail.iter()
            .any(|(_, l)| l[0].to_string().contains("mystery.tool"))
    );
    model.apply(&tool_result(
        "mystery.tool",
        json!({
            "card": "generic",
            "title": "mystery.tool",
            "content": [{ "type": "text", "text": "some raw output" }],
        }),
        false,
    ));
    let commits = model.take_commits(80);
    let joined: String = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("mystery.tool"));
    // Default prints one action title; the body is behind /expand.
    assert!(
        !joined.contains("some raw output") && joined.contains("/expand"),
        "collapsed generic card: {joined}"
    );
    model.request_expand();
    let expanded = model.take_commits(80);
    let expanded: String = expanded
        .iter()
        .flat_map(|commit| commit.lines.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(expanded.contains("some raw output"), "{expanded}");
}

#[test]
fn generic_fallback_renders_raw_input() {
    let mut model = minimal_model();
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "mystery.tool",
            "callId": "c1",
            "view": {
                "card": "generic",
                "title": "mystery.tool",
                "rawInput": { "x": 1 }
            }
        }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "mystery.tool",
            "callId": "c1",
            "view": {
                "card": "generic",
                "title": "mystery.tool",
                "rawInput": { "x": 1 },
                "content": [{ "type": "text", "text": "unknown tool" }]
            }
        }),
    ));
    let commits = model.take_commits(80);
    let text = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    // no field-style `args` section inline. The complete raw invocation
    // remains on the shared node for the Viewer detail (regression:
    // `s3_remediation::f8_raw_input_fallback_is_reachable_in_the_viewer`).
    assert!(
        !text.contains("args {"),
        "raw args must not be an inline field: {text}"
    );
    assert!(
        !text.contains("unknown tool") && text.contains("/expand"),
        "T8: the generic body waits behind /expand: {text}"
    );
    model.request_expand();
    let expanded = model.take_commits(80);
    let expanded: String = expanded
        .iter()
        .flat_map(|commit| commit.lines.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(expanded.contains("unknown tool"), "raw result: {expanded}");
}

#[test]
fn terminal_card_defaults_to_collapsed_output() {
    let mut model = minimal_model();
    let long_output = (0..40)
        .map(|i| format!("line {i:02} of the command output"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&tool_call(
        "bash",
        json!({ "card": "terminal", "title": "pnpm test", "cwd": "/repo" }),
    ));
    model.apply(&tool_result(
        "bash",
        json!({
            "card": "terminal",
            "title": "pnpm test",
            "output": long_output,
            "exitCode": 0,
        }),
        false,
    ));
    model.apply(&ev(3, "session_meta", json!({})));
    let commits = model.take_commits(80);
    let text = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("pnpm test"), "title: {text}");
    assert!(
        text.contains("/expand"),
        "real Minimal expansion entry: {text}"
    );
    assert!(
        !text.contains("exit 0"),
        "T1: no fixed success/exit footer in the default card: {text}"
    );
    assert!(
        !text.contains("隐藏") && !text.contains("省略"),
        "T1: collapsed card is one main title, not a count: {text}"
    );
    assert!(!text.contains("line 00"), "agent tool starts collapsed");
    assert!(
        !text.contains("line 39"),
        "tail not printed in collapsed state"
    );
}

#[test]
fn minimal_ctrl_e_and_expand_reprint_latest_truncated_committed_tool_in_full() {
    let mut model = minimal_model();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    let long_output = (0..40)
        .map(|index| format!("line {index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&tool_call(
        "bash",
        json!({ "card": "terminal", "title": "long command" }),
    ));
    model.apply(&tool_result(
        "bash",
        json!({
            "card": "terminal",
            "title": "long command",
            "output": long_output,
            "exitCode": 0
        }),
        false,
    ));
    let preview = model.take_commits(80);
    let preview_text = preview[0]
        .lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(preview_text.contains("/expand"));
    assert!(!preview_text.contains("line 39"));

    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    let expanded = model.take_commits(80);
    let expanded_text = expanded[0]
        .lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(expanded_text.contains("line 39"), "{expanded_text}");

    model.apply(&ev(u32::MAX, "expand", json!({})).with_control(true));
    assert!(
        model.peek_commits(80)[0]
            .lines
            .iter()
            .any(|line| line.to_string().contains("line 39"))
    );
}

#[test]
fn expand_without_any_truncated_block_reports_a_clear_hint_instead_of_silently_nooping() {
    let mut model = minimal_model();
    // No tool has committed, so `last_expandable` is None — the exact state
    // right after switching from Fullscreen to Minimal.
    model.apply(&ev(u32::MAX, "expand", json!({})).with_control(true));
    let hint = model
        .command_hint_line()
        .expect("no-object expand must surface a hint");
    let text = hint.to_string();
    assert!(
        text.contains("没有可展开"),
        "hint must name the missing precondition: {text}"
    );
    assert!(
        !model.has_pending_commits(),
        "no phantom expand block is committed"
    );
}

#[test]
fn diff_card_renders_hunks() {
    let mut model = minimal_model();
    model.apply(&tool_call(
        "str-replace-editor",
        json!({
            "card": "diff",
            "title": "Edit src/foo.ts",
            "diffs": [{ "path": "src/foo.ts", "oldText": "old line", "newText": "new line" }],
        }),
    ));
    model.apply(&tool_result(
        "str-replace-editor",
        json!({
            "card": "diff",
            "title": "Edit src/foo.ts",
            "diffs": [{ "path": "src/foo.ts", "oldText": "old line", "newText": "new line" }],
        }),
        false,
    ));
    let commits = model.take_commits(80);
    let text = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    // the edit call is one action title by default; /expand is real.
    assert!(
        text.contains("修改") && text.contains("src/foo.ts"),
        "action+object title: {text}"
    );
    assert!(
        !text.contains("- old line") && !text.contains("+ new line"),
        "diff body must wait behind /expand: {text}"
    );
    assert!(text.contains("/expand"), "{text}");
    model.request_expand();
    let expanded = model.take_commits(80);
    let expanded: String = expanded
        .iter()
        .flat_map(|commit| commit.lines.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(expanded.contains("- old line"), "removed line: {expanded}");
    assert!(expanded.contains("+ new line"), "added line: {expanded}");
}

#[test]
fn read_card_renders_numbered_window() {
    let mut model = minimal_model();
    model.apply(&tool_call(
        "fs_read",
        json!({ "card": "generic", "title": "Read src/a.ts", "kind": "read" }),
    ));
    model.apply(&tool_result(
        "fs_read",
        json!({
            "card": "read",
            "title": "Read src/a.ts",
            "path": "src/a.ts",
            "offset": 1,
            "totalLines": 100,
            "lines": [
                { "number": 1, "text": "export const a = 1;" },
                { "number": 2, "text": "export const b = 2;" },
            ],
        }),
        false,
    ));
    model.apply(&ev(3, "session_meta", json!({})));
    let commits = model.take_commits(80);
    let text = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("src/a.ts"), "{text}");
    assert!(text.contains("读取"), "action word: {text}");
    assert!(
        !text.contains("export const a = 1;"),
        "read starts collapsed: {text}"
    );
    assert!(text.contains("/expand"), "real expansion entry: {text}");
    model.request_expand();
    let expanded = model.take_commits(80);
    assert!(
        expanded[0]
            .lines
            .iter()
            .any(|line| line.to_string().contains("export const a = 1;"))
    );
}

#[test]
fn consecutive_same_name_tool_results_keep_individual_minimal_cards() {
    let mut model = minimal_model();
    for i in 0..3 {
        let id = format!("c{i}");
        model.apply(&ev(
            10 + i * 2,
            "tool_call",
            json!({ "name": "fs_read", "callId": id, "view": { "card": "generic", "title": "Read x" } }),
        ));
        model.apply(&ev(
            11 + i * 2,
            "tool_result",
            json!({ "name": "fs_read", "callId": id, "view": { "card": "read", "title": "Read x", "path": "x" } }),
        ));
    }
    model.apply(&ev(20, "session_meta", json!({})));
    let commits = model.take_commits(80);
    // print-once has no group header; name equality must not erase the
    // three independent call identities.
    assert_eq!(commits.len(), 3, "one card per member");
    for (index, commit) in commits.iter().enumerate() {
        let text = commit.lines[0].to_string();
        assert!(text.contains("读取"), "member {index}: {text}");
        assert!(text.contains('x'), "member {index} object: {text}");
        assert!(!text.contains("×"), "no synthetic count: {text}");
    }
}

#[test]
fn non_read_tool_results_keep_each_output_card() {
    let mut model = minimal_model();
    for (index, (call_id, output)) in [("bash-1", "first output"), ("bash-2", "second output")]
        .into_iter()
        .enumerate()
    {
        let seq = (index * 2 + 1) as u32;
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": "bash", "callId": call_id, "view": { "card": "terminal", "title": "echo" } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({
                "name": "bash",
                "callId": call_id,
                "view": { "card": "terminal", "title": "echo", "output": output, "exitCode": 0 }
            }),
        ));
    }
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 2, "terminal results keep separate cards");
    let text = commits
        .iter()
        .flat_map(|commit| commit.lines.iter())
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("first output") && !text.contains("second output"),
        "agent outputs remain collapsed: {text}"
    );
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .any(|node| node.body.contains("first output"))
    );
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .any(|node| node.body.contains("second output"))
    );
    model.request_expand();
    assert!(
        model.take_commits(80)[0]
            .lines
            .iter()
            .any(|line| line.to_string().contains("second output"))
    );
}

#[test]
fn failed_tool_renders_error_state() {
    let mut model = minimal_model();
    model.apply(&tool_call(
        "bash",
        json!({ "card": "terminal", "title": "false" }),
    ));
    model.apply(&tool_result(
        "bash",
        json!({ "card": "terminal", "title": "false", "output": "", "exitCode": 1 }),
        true,
    ));
    let commits = model.take_commits(80);
    assert_eq!(commits[0].kind, CommittedKind::Tool);
    let text = commits[0]
        .lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("exit 1"), "{text}");
}

#[test]
fn diagnosis_i6_agent_execute_is_folded_but_manual_shell_finishes_fully_expanded() {
    let mut model = minimal_model();
    let output = (0..40)
        .map(|i| format!("SHELL-ROW-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&tool_call(
        "arbitrary-plugin",
        json!({"card":"terminal","title":"run"}),
    ));
    model.apply(&tool_result(
        "arbitrary-plugin",
        json!({"card":"terminal","title":"run","output":output}),
        false,
    ));
    model.apply(&ev(
        3,
        "dsh-build/shell",
        json!({
            "executionId":"manual", "submissionId":"manual-submit", "seq":3,
            "command":"print rows", "cwd":"/repo", "state":"success", "stdout":output, "exitCode":0
        }),
    ));
    let commits = model.take_commits(80);
    let agent = commits
        .iter()
        .find(|block| block.kind == CommittedKind::Tool)
        .unwrap();
    let shell = commits
        .iter()
        .find(|block| block.kind == CommittedKind::Shell)
        .unwrap();
    assert!(
        !agent
            .lines
            .iter()
            .any(|line| line.to_string().contains("SHELL-ROW-39"))
    );
    assert!(
        shell
            .lines
            .iter()
            .any(|line| line.to_string().contains("SHELL-ROW-39"))
    );
    assert!(
        !shell
            .lines
            .iter()
            .any(|line| line.to_string().contains("隐藏"))
    );
}

#[test]
fn diagnosis_i6_manual_expansion_survives_settle_for_execute_and_read() {
    for card in ["terminal", "read"] {
        let mut model = TimelineModel::new();
        model.apply(&tool_call(
            "custom-name",
            json!({"card":card,"title":"tool"}),
        ));
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().toggle_selected_fold();
        assert!(!model.fullscreen().nodes()[0].collapsed);
        model.apply(&tool_result("custom-name", json!({"card":card,"title":"tool", "output":"RESULT", "path":"x", "lines":[{"number":1,"text":"RESULT"}]}), false));
        // a read only auto-collapses when the user has not touched it.
        assert!(
            !model.fullscreen().nodes()[0].collapsed,
            "{card}: settle reset the manual fold"
        );
    }

    let mut untouched = TimelineModel::new();
    untouched.apply(&tool_call(
        "read-untouched",
        json!({"card":"read","title":"Read x"}),
    ));
    untouched.apply(&tool_result(
        "read-untouched",
        json!({"card":"read","title":"Read x","path":"x","lines":[{"number":1,"text":"RESULT"}]}),
        false,
    ));
    assert!(
        untouched.fullscreen().nodes()[0].collapsed,
        "default read still starts collapsed"
    );
}

#[test]
fn diagnosis_i6_search_toggles_full_content_and_double_click_opens_its_viewer() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;
    let mut model = TimelineModel::new();
    let files = (0..20).map(|f| json!({"path":format!("file-{f:02}"),"matches":(0..20).map(|m|json!({"lineNumber":m,"line":format!("MATCH-{f:02}-{m:02}")})).collect::<Vec<_>>()})).collect::<Vec<_>>();
    model.apply(&tool_call(
        "custom-search",
        json!({"card":"search","title":"find"}),
    ));
    model.apply(&tool_result(
        "custom-search",
        json!({"card":"search","title":"find","files":files,"total":400}),
        false,
    ));
    model.fullscreen_mut().jump_end();
    let folded = model.fullscreen_mut().viewport(80, 10);
    assert!(
        !folded
            .rows
            .iter()
            .any(|row| row.to_string().contains("MATCH-"))
    );
    model.fullscreen_mut().toggle_selected_fold();
    let expanded = model.fullscreen_mut().viewport(80, 500);
    assert_eq!(
        expanded
            .rows
            .iter()
            .filter(|row| row.to_string().contains("MATCH-"))
            .count(),
        400
    );
    model.fullscreen_mut().toggle_selected_fold();
    let folded = model.fullscreen_mut().viewport(80, 10);
    let id = model.fullscreen().selected_id().unwrap();
    let row = folded
        .row_node_ids
        .iter()
        .position(|v| *v == Some(id))
        .unwrap() as u16;
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 10)));
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 8,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let mut gesture = Gesture::default();
    assert!(gesture.click(model.fullscreen_mut(), click));
    assert!(gesture.click(model.fullscreen_mut(), click));
    assert!(model.fullscreen().viewer().is_some());
    let rows = model.fullscreen_mut().viewer_lines(80, 500);
    assert!(
        rows.iter()
            .any(|row| row.to_string().contains("MATCH-19-19"))
    );
}

#[test]
fn diagnosis_i6_narrow_wrapped_preview_remembers_the_actual_expand_target() {
    let mut model = minimal_model();
    model.apply(&tool_call(
        "old-tool",
        json!({"card":"terminal","title":"old"}),
    ));
    model.apply(&tool_result(
        "old-tool",
        json!({"card":"terminal","title":"old","output":"OLD TARGET"}),
        false,
    ));
    model.take_commits(80);
    let output = format!("{}NEW TAIL", "x".repeat(900));
    let mut call = tool_call("new-tool", json!({"card":"generic","title":"new"}));
    call.seq = 3;
    model.apply(&call);
    let mut result = tool_result(
        "new-tool",
        json!({"card":"generic","title":"new","text":output}),
        false,
    );
    result.seq = 4;
    model.apply(&result);
    let preview = model.peek_commits(40);
    assert!(
        preview
            .iter()
            .flat_map(|b| &b.lines)
            .any(|l| l.to_string().contains("/expand"))
    );
    model.ack_commits_n(preview.len());
    model.request_expand();
    let expanded = model.take_commits(40);
    let text = expanded
        .iter()
        .flat_map(|b| &b.lines)
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("NEW TAIL"), "{text}");
    assert!(!text.contains("OLD TARGET"), "{text}");
    assert!(
        expanded.iter().flat_map(|b| &b.lines).count()
            > preview.iter().flat_map(|b| &b.lines).count()
    );
}

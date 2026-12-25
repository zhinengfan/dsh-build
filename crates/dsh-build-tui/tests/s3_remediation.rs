//! regressions: real tool duration in
//! Minimal handoff/transcript, Default collapse for every model call,
//! Viewer value copy + zero-output command copy, detail reachability,
//! typed unfinished state, bidi-control stripping.
//!
//! These are implementation regressions over the presentation DTO/model — not
//! PTY, provider, UX or.

use std::collections::HashMap;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn timed(mut event: PresentationEvent, time: f64) -> PresentationEvent {
    event.time = Some(time);
    event
}

/// Viewer scroll is body-relative: walk down until the single visible body row
/// contains `needle`. Tests then never encode a fixed-chrome physical offset.
fn scroll_to_body_row(model: &mut TimelineModel, width: usize, needle: &str) -> bool {
    model.fullscreen_mut().viewer_scroll(-10_000);
    for _ in 0..512 {
        let row = model.fullscreen_mut().viewer_lines(width, 1);
        if row
            .first()
            .is_some_and(|row| row.to_string().contains(needle))
        {
            return true;
        }
        model.fullscreen_mut().viewer_scroll(1);
    }
    false
}

fn display_items(tool_timing: bool) -> HashMap<String, bool> {
    [
        ("user", true),
        ("assistant", true),
        ("thinking", true),
        ("tools", true),
        ("mergeTools", true),
        ("turnBoundary", true),
        ("stepBoundary", false),
        ("turnTiming", false),
        ("toolTiming", tool_timing),
        ("turnUsage", false),
        ("messageClock", false),
        ("contextInjection", false),
        ("compaction", true),
        ("requestRoute", false),
        ("sessionLifecycle", false),
        ("unknownFallback", false),
        ("notifications", true),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect()
}

fn minimal_map() -> Value {
    json!({
        "showTool": true, "showThinking": true, "thinkingCollapsed": false,
        "showTurn": true, "showStep": false
    })
}

fn custom_config(tool_timing: bool) -> PresentationEvent {
    control(
        "display_config",
        json!({
            "preset": "custom",
            "items": serde_json::to_value(display_items(tool_timing)).unwrap(),
            "minimal": minimal_map()
        }),
    )
}

fn tool_call(seq: u32, call_id: &str, view: Value) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_CALL,
        json!({ "name": "t", "callId": call_id, "view": view }),
    )
}

fn tool_result(seq: u32, call_id: &str, view: Value) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_RESULT,
        json!({ "name": "t", "callId": call_id, "isError": false, "view": view }),
    )
}

fn timed_terminal(model: &mut TimelineModel, call_id: &str) {
    model.apply(&timed(
        tool_call(1, call_id, json!({ "card": "terminal", "title": "probe" })),
        1_000.0,
    ));
    model.apply(&timed(
        tool_result(
            2,
            call_id,
            json!({ "card": "terminal", "title": "probe", "output": "OUT", "exitCode": 0 }),
        ),
        2_500.0,
    ));
}

fn commit_text(model: &mut TimelineModel, width: usize) -> String {
    model
        .take_commits(width)
        .iter()
        .flat_map(|commit| commit.lines.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn viewport_text(model: &mut TimelineModel, width: u16, height: u16) -> String {
    model
        .fullscreen_mut()
        .viewport(width, height)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn viewer_text(model: &mut TimelineModel, width: usize, height: usize) -> String {
    model
        .fullscreen_mut()
        .viewer_lines(width, height)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}


#[test]
fn g1_minimal_handoff_shows_real_duration_when_facet_on() {
    let mut model = TimelineModel::new();
    model.apply(&custom_config(true));
    timed_terminal(&mut model, "handoff");
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let before = viewport_text(&mut model, 80, 12);
    assert!(before.contains("1.5s"), "fullscreen control: {before}");

    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let after = commit_text(&mut model, 100);
    assert!(
        after.contains("1.5s"),
        "G1: Minimal handoff must keep the real duration: {after}"
    );
}

#[test]
fn g1_minimal_handoff_hides_duration_when_facet_off() {
    let mut model = TimelineModel::new();
    model.apply(&custom_config(false));
    timed_terminal(&mut model, "handoff-off");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let after = commit_text(&mut model, 100);
    assert!(
        !after.contains("1.5s"),
        "G1: facet off must hide the duration: {after}"
    );
}

#[test]
fn g1_transcript_shows_real_duration_only_when_facet_on() {
    let mut on = TimelineModel::new();
    on.apply(&custom_config(true));
    timed_terminal(&mut on, "tr-on");
    let text = on
        .session_transcript_lines(100)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("1.5s"),
        "G1: /transcript must keep the real duration when the facet is on: {text}"
    );

    let mut off = TimelineModel::new();
    off.apply(&custom_config(false));
    timed_terminal(&mut off, "tr-off");
    let text = off
        .session_transcript_lines(100)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("1.5s"),
        "G1: /transcript must hide the duration when the facet is off: {text}"
    );
}

#[test]
fn g1_replay_keeps_cancelled_identity_and_job_rows() {
    // The durable error identity and the linked-job status rows live on the
    // shared node; replay must resolve them instead of printing a generic
    // "失败" card with no job context.
    let mut model = TimelineModel::new();
    model.apply(&custom_config(false));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({ "name": "bash", "callId": "cancel-replay",
                "view": { "card": "terminal", "title": "sleep 9" } }),
    ));
    model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({ "jobId": "job-replay", "owner": "parent", "kind": "bash",
                "label": "sleep", "startedAt": 100.0,
                "toolCall": { "callId": "cancel-replay", "rootCallId": "cancel-replay" } }),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({ "name": "bash", "callId": "cancel-replay", "isError": true,
                "errorName": "ToolAborted", "errorCode": "TOOL_ABORTED",
                "view": { "card": "terminal", "title": "sleep 9", "output": "" } }),
    ));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = commit_text(&mut model, 120);
    assert!(
        text.contains("已取消"),
        "G1: replay keeps the real abort identity: {text}"
    );
    assert!(
        text.contains("job-replay"),
        "G1: replay keeps the linked-job status row: {text}"
    );
}

#[test]
fn g1_unknown_end_time_never_fabricates_a_duration() {
    let mut model = TimelineModel::new();
    model.apply(&custom_config(true));
    model.apply(&timed(
        tool_call(
            1,
            "unknown",
            json!({ "card": "terminal", "title": "probe" }),
        ),
        1_000.0,
    ));
    // Result without envelope time: no duration, no fabricated value.
    model.apply(&tool_result(
        2,
        "unknown",
        json!({ "card": "terminal", "title": "probe", "output": "OUT", "exitCode": 0 }),
    ));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let after = commit_text(&mut model, 100);
    assert!(
        !after.contains("耗时") && !after.contains("1.5s"),
        "G1: unknown end time must not invent a duration: {after}"
    );
}


fn minimal_default_card(call_id: &str, view: Value, marker: &str) {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&tool_call(1, call_id, view.clone()));
    model.apply(&tool_result(2, call_id, view));
    let collapsed = commit_text(&mut model, 120);
    assert!(
        !collapsed.contains(marker),
        "G2: {call_id} must not print its result body by default: {collapsed}"
    );
    assert!(
        collapsed.contains("/expand"),
        "G2: {call_id} needs the real /expand entry: {collapsed}"
    );
    model.request_expand();
    let expanded = commit_text(&mut model, 120);
    assert!(
        expanded.contains(marker),
        "G2: /expand must still reach the result body for {call_id}: {expanded}"
    );
}

#[test]
fn g2_minimal_default_collapses_every_model_call() {
    minimal_default_card(
        "diff",
        json!({ "card": "diff", "title": "Edit y",
                "diffs": [{ "path": "y", "oldText": "OLD-MARK", "newText": "NEW-MARK" }] }),
        "NEW-MARK",
    );
    minimal_default_card(
        "web",
        json!({ "card": "web", "kind": "search", "title": "find web",
                "sources": [{ "url": "https://example.test", "snippet": "WEB-MARK" }] }),
        "WEB-MARK",
    );
    minimal_default_card(
        "generic",
        json!({ "card": "generic", "title": "mystery.tool",
                "content": [{ "type": "text", "text": "GENERIC-MARK" }] }),
        "GENERIC-MARK",
    );
}

#[test]
fn g2_fullscreen_default_is_the_same_one_title_grammar() {
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "diff-fs",
        json!({ "card": "diff", "title": "Edit y",
                "diffs": [{ "path": "y", "oldText": "OLD-MARK", "newText": "NEW-MARK" }] }),
    ));
    model.apply(&tool_result(
        2,
        "diff-fs",
        json!({ "card": "diff", "title": "Edit y",
                "diffs": [{ "path": "y", "oldText": "OLD-MARK", "newText": "NEW-MARK" }] }),
    ));
    let text = viewport_text(&mut model, 80, 12);
    assert!(
        !text.contains("NEW-MARK"),
        "G2 control: Fullscreen Default stays collapsed: {text}"
    );
    assert!(text.contains("修改"), "action title: {text}");
}

#[test]
fn g2_minimal_collapsed_manual_shell_is_untouched() {
    // Manual `!` shell keeps FINAL_ONLY full output; the model-call collapse
    // must not leak into the Shell kind.
    let output = (0..30)
        .map(|i| format!("SHELL-ROW-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(
        3,
        "dsh-build/shell",
        json!({ "executionId": "manual", "submissionId": "s", "seq": 3,
                "command": "print rows", "cwd": "/repo", "state": "success",
                "stdout": output, "exitCode": 0 }),
    ));
    let text = commit_text(&mut model, 100);
    assert!(text.contains("SHELL-ROW-29"), "FINAL_ONLY full: {text}");
    assert!(
        !text.contains("省略"),
        "no collapse for manual shell: {text}"
    );
}

// Viewer range copy reaches real values; whole-block stays canonical

#[test]
fn f9_interrupted_tool_keeps_status_out_of_the_title_text() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "tool_call",
        json!({ "name": "read", "callId": "a",
                "view": { "card": "read", "title": "read a" } }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));
    let tool = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Tool)
        .expect("tool node");
    assert!(tool.failed, "interrupted tool is failed");
    assert!(
        !tool.title.contains("未完成"),
        "F9: the title must stay action+object, not carry the status text: {}",
        tool.title
    );
    let text = viewport_text(&mut model, 80, 12);
    assert!(
        text.contains("未完成"),
        "F9: the explicit status text stays visible: {text}"
    );
}


#[test]
fn f8_raw_input_fallback_is_reachable_in_the_viewer() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({ "name": "mystery.tool", "callId": "raw",
                "view": { "card": "generic", "title": "mystery.tool", "rawInput": { "x": 1 } } }),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({ "name": "mystery.tool", "callId": "raw", "isError": false,
                "view": { "card": "generic", "title": "mystery.tool",
                          "rawInput": { "x": 1 }, "content": [{ "type": "text", "text": "ok" }] } }),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let text = viewer_text(&mut model, 100, 200);
    assert!(
        text.contains("原始参数") && text.contains("\"x\""),
        "F8: rawInput fallback stays reachable: {text}"
    );
}

#[test]
fn f8_read_offset_and_total_are_reachable_in_the_viewer() {
    let view = json!({
        "card": "read", "path": "src/a.ts", "offset": 41, "totalLines": 100,
        "lines": [{ "number": 41, "text": "row" }]
    });
    let mut model = TimelineModel::new();
    model.apply(&tool_call(1, "r", view.clone()));
    model.apply(&tool_result(2, "r", view));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let text = viewer_text(&mut model, 100, 200);
    assert!(
        text.contains("起始行") && text.contains("41"),
        "F8: read offset must be a detail field: {text}"
    );
    assert!(
        text.contains("总行数") && text.contains("100"),
        "F8: read totalLines must be a detail field: {text}"
    );
}


#[test]
fn g5_bidi_controls_are_stripped_without_losing_rtl_or_zwj() {
    let title = "safe\u{202E}evil\u{202C} עברית 👩\u{200D}💻";
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "bidi",
        json!({ "card": "terminal", "title": title }),
    ));
    model.apply(&tool_result(
        2,
        "bidi",
        json!({ "card": "terminal", "title": title, "output": "" }),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut model, 120, 10);
    for forbidden in ['\u{202E}', '\u{202C}', '\u{200E}', '\u{200F}', '\u{2066}'] {
        assert!(
            !text.contains(forbidden),
            "G5: bidi control {forbidden:?} survived: {text:?}"
        );
    }
    assert!(text.contains("עברית"), "G5: RTL text stays: {text:?}");
    assert!(
        text.contains("👩\u{200D}💻"),
        "G5: ZWJ emoji cluster stays intact: {text:?}"
    );
}

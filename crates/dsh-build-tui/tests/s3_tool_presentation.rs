//! tool-card regressions: one compact title, physical-row previews,
//! complete Viewer facts, copy boundaries, readable roles, fold preservation,
//! browse grouping boundaries, real tool timing, and independent identities.
//!
//! These are implementation tests over the presentation DTO/model — not UX,
//! PTY, provider, or.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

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

fn display_items(tool_timing: bool, merge_tools: bool) -> HashMap<String, bool> {
    [
        ("user", true),
        ("assistant", true),
        ("thinking", true),
        ("tools", true),
        ("mergeTools", merge_tools),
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

fn items_json(tool_timing: bool) -> Value {
    let map = display_items(tool_timing, true);
    serde_json::to_value(map).expect("items json")
}

fn apply_items(model: &mut TimelineModel, tool_timing: bool) {
    let mut items = items_json(tool_timing);
    // The Matrix remains authoritative in TS; this fixture only mirrors the
    // fields these assertions exercise.
    items["stepBoundary"] = json!(false);
    items["turnTiming"] = json!(false);
    items["mergeTools"] = json!(true);
    model.apply(&control(
        "display_config",
        json!({
            "preset": "custom",
            "items": items,
            "minimal": {
                "showTool": true,
                "showThinking": true,
                "thinkingCollapsed": false,
                "showTurn": true,
                "showStep": false,
            }
        }),
    ));
}

fn tool_call(seq: u32, id: &str, name: &str, view: Value) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_CALL,
        json!({ "name": name, "callId": id, "view": view }),
    )
}

fn tool_result(seq: u32, id: &str, name: &str, view: Value, failed: bool) -> PresentationEvent {
    let mut payload = json!({ "name": name, "callId": id, "view": view });
    if failed {
        payload["error"] = json!(true);
    }
    ev(seq, kind::TOOL_RESULT, payload)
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

fn visible_copy(model: &mut TimelineModel, _width: usize, _height: usize) -> Option<String> {
    model.presentation().selected_reader_block_text()
}

fn whole_copy(model: &mut TimelineModel) -> Option<String> {
    model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
}

fn tool_node<'a>(
    model: &'a TimelineModel,
    call_id: &str,
) -> &'a dsh_build_tui::fullscreen::FullscreenNode {
    model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| {
            node.kind == FullscreenNodeKind::Tool && node.execution_call_id() == Some(call_id)
        })
        .expect("tool node")
}


#[test]
fn t1_long_multiline_emoji_title_is_one_safe_row_and_full_text_stays_in_viewer() {
    let mut model = TimelineModel::new();
    let full_title = format!("{}\n\"quoted\" 👩‍💻", "很长的中文标题与对象".repeat(6));
    model.apply(&tool_call(
        1,
        "long",
        "bash",
        json!({ "card": "terminal", "title": full_title, "cwd": "/repo" }),
    ));
    model.apply(&tool_result(
        2,
        "long",
        "bash",
        json!({ "card": "terminal", "output": "ok", "exitCode": 0 }),
        false,
    ));

    let rows = model.fullscreen_mut().viewport(46, 20);
    let title_rows: Vec<String> = rows
        .rows
        .iter()
        .map(ToString::to_string)
        .filter(|row| row.contains("执行") || row.contains("▸") || row.contains("▾"))
        .collect();
    assert_eq!(title_rows.len(), 1, "exactly one title row: {title_rows:?}");
    assert!(
        title_rows[0].contains('…'),
        "title is elided: {title_rows:?}"
    );
    for row in &rows.rows {
        let text = row.to_string();
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= 46,
            "title/row overflow: {text:?}"
        );
    }
    // The presenter title remains complete on the node and in the Viewer.
    let node = tool_node(&model, "long");
    assert!(node.title.contains("很长的中文标题与对象"));
    assert!(node.title.contains("👩‍💻"));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 200)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(viewer.contains("quoted"), "{viewer}");
    assert!(viewer.contains("👩‍💻"), "{viewer}");
}


#[test]
fn t2_twelve_and_four_line_previews_use_physical_rows_and_resize_recounts() {
    let output = (0..12)
        .map(|index| format!("line-{index:02}-{}", "x".repeat(40)))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "preview",
        "bash",
        json!({ "card": "terminal", "title": "echo hello" }),
    ));
    model.apply(&tool_result(
        2,
        "preview",
        "bash",
        json!({ "card": "terminal", "output": output, "exitCode": 0 }),
        false,
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();

    let wide = model.fullscreen_mut().viewport(80, 40);
    let text = wide
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        text.matches("line-").count(),
        5,
        "first 2 + last 3 physical output rows only: {text}"
    );
    assert!(text.contains("line-00") && text.contains("line-01"));
    assert!(!text.contains("line-02"), "{text}");
    assert!(text.contains("line-11"));
    assert!(text.contains("省略 7 行 · Enter 查看详情"), "{text}");
    assert!(
        !text.contains("echo hello") || text.matches("echo hello").count() == 1,
        "the title command is not repeated in the body: {text}"
    );
    // The hint is UI chrome, not an output row.
    assert_eq!(
        wide.rows
            .iter()
            .filter(|row| row.to_string().contains("line-"))
            .count(),
        5,
        "hint must not count as output"
    );

    let narrow = model.fullscreen_mut().viewport(40, 80);
    let text = narrow
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("省略 19 行 · Enter 查看详情"),
        "resize recount must match real wrapped rows: {text}"
    );

    // A 4-physical-row result is fully visible (no hint).
    let mut four = TimelineModel::new();
    four.apply(&tool_call(
        1,
        "four",
        "bash",
        json!({ "card": "terminal", "title": "four" }),
    ));
    four.apply(&tool_result(
        2,
        "four",
        "bash",
        json!({ "card": "terminal", "output": "a\nb\nc\nd" }),
        false,
    ));
    four.fullscreen_mut().jump_end();
    four.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut four, 80, 20);
    for line in ["a", "b", "c", "d"] {
        assert!(text.contains(line), "{text}");
    }
    assert!(
        !text.contains("省略"),
        "4 rows fit without omission: {text}"
    );
}


#[test]
fn t3_viewer_shows_raw_arguments_result_meta_times_and_preserves_crlf_copy() {
    let body = "A \r\n\r\nB  \r\n";
    let mut model = TimelineModel::new();
    model.apply(&timed(
        tool_call(
            1,
            "detail",
            "bash",
            json!({
                "card": "terminal",
                "title": "printf hi",
                "cwd": "/repo",
                "description": "say hi"
            }),
        ),
        1_000.0,
    ));
    model.apply(&timed(
        ev(
            2,
            kind::TOOL_RESULT,
            json!({
                "name": "bash",
                "callId": "detail",
                "isError": false,
                "arguments": "{\"command\":\"printf hi\",\"workdir\":\"/repo\"}",
                "rawContent": [{ "type": "text", "text": body }],
                "rawMeta": { "truncated": true, "spillPath": "/tmp/spill.log" },
                "view": {
                    "card": "terminal",
                    "output": body,
                    "exitCode": 0,
                    "cwd": "/repo",
                    "description": "say hi"
                }
            }),
        ),
        2_500.0,
    ));

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(90, 400)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    for expected in [
        "原始参数",
        "原始结果",
        "结果元数据",
        "工作目录",
        "/repo",
        "printf hi",
        "结果已截断",
        "spill.log",
        "开始",
        "完成",
        "退出码",
        "0",
    ] {
        assert!(viewer.contains(expected), "missing {expected}: {viewer}");
    }

    // the canonical result bytes keep CRLF/blank lines
    // and trailing spaces; diagnostic raw argument/result/meta and fact values
    // are rendered but excluded from ordinary `y` copy. Labels/separators/outer
    // indent stay chrome. Whole-block copy remains the canonical source only.
    let range = visible_copy(&mut model, 90, 400).expect("range copy");
    assert!(
        range.starts_with("A \r\n"),
        "the selected first paragraph starts with its exact source bytes: {range:?}"
    );
    model
        .fullscreen_mut()
        .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    let second = visible_copy(&mut model, 90, 400).expect("second paragraph copy");
    assert_eq!(
        second, "B  \r\n",
        "the next block keeps trailing spaces and CRLF exactly"
    );
    assert!(
        !range.contains("\"command\":\"printf hi\"") && !range.contains("/tmp/spill.log"),
        "diagnostic raw argument/meta values must not be copied: {range:?}"
    );
    for chrome in ["原始参数", "结果元数据", "执行事实", "工作目录"] {
        assert!(
            !range.contains(chrome),
            "detail labels stay chrome: {chrome} in {range:?}"
        );
    }
    let whole = whole_copy(&mut model).expect("whole document copy");
    assert!(
        whole.starts_with(body)
            && whole.contains("\"command\":\"printf hi\"")
            && whole.contains("/tmp/spill.log")
            && whole.contains("结果已截断"),
        "Y covers body + raw/detail/observer source sections: {whole:?}"
    );
    for chrome in ["原始参数", "结果元数据", "执行事实", "工作目录"] {
        assert!(
            !whole.contains(chrome),
            "detail labels stay chrome: {chrome} in {whole:?}"
        );
    }

    // Esc returns to the same node and reading position.
    let selected = model.fullscreen().selected_id();
    let rows_before: Vec<Option<u64>> = model.fullscreen_mut().viewport(90, 12).row_node_ids;
    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
    );
    assert!(
        model.fullscreen().viewer().is_none(),
        "Esc closes the Viewer"
    );
    assert_eq!(model.fullscreen().selected_id(), selected);
    assert_eq!(
        model.fullscreen_mut().viewport(90, 12).row_node_ids,
        rows_before
    );
}

#[test]
fn t3_raw_failure_identity_is_visible_without_fabricated_values() {
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "err",
        "bash",
        json!({ "card": "terminal", "title": "fail" }),
    ));
    model.apply(&timed(
        ev(
            2,
            kind::TOOL_RESULT,
            json!({
                "name": "bash",
                "callId": "err",
                "error": true,
                "isError": true,
                "errorName": "ToolError",
                "errorCode": "E_DENIED",
                "view": { "card": "generic", "content": [{ "type": "text", "text": "denied" }] }
            }),
        ),
        1_100.0,
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 200)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(viewer.contains("ToolError"), "{viewer}");
    assert!(viewer.contains("E_DENIED"), "{viewer}");
    assert!(
        !viewer.contains("exit 0"),
        "no fabricated exit code: {viewer}"
    );
}

#[test]
fn t3_canonical_and_independent_observer_source_copy_remain_separate() {
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "split",
        "bash",
        json!({ "card": "terminal", "title": "run" }),
    ));
    model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "job-1",
            "owner": "parent",
            "kind": "bash",
            "label": "label-1",
            "startedAt": 100.0,
            "toolCall": { "callId": "split", "rootCallId": "split" }
        }),
    ));
    model.apply(&control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "parent",
            "generation": 1,
            "jobId": "job-1",
            "jobOwner": "parent",
            "jobKind": "bash",
            "jobLabel": "label-1",
            "chunks": [{ "at": 0, "text": "OBS\r\n", "channel": "stdout" }],
            "fromTotal": 0,
            "toTotal": 5,
            "lossy": false,
            "channels": ["stdout"]
        }),
    ));
    model.apply(&tool_result(
        3,
        "split",
        "bash",
        json!({ "card": "terminal", "output": "CANON\r\n", "exitCode": 0 }),
        false,
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    assert_eq!(
        visible_copy(&mut model, 80, 400).as_deref(),
        Some("CANON\r\n"),
        "the canonical block is selected first"
    );
    // Retained observer sources are separate blocks; Up/Down selects them and
    // `y` copies their exact bytes without the channel gutter.
    model.fullscreen_mut().viewer_lines(80, 400);
    let mut observer = None;
    for _ in 0..40 {
        assert!(
            model
                .fullscreen_mut()
                .handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE))
                || true
        );
        assert!(
            model
                .fullscreen_mut()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
        );
        let copy = visible_copy(&mut model, 80, 400);
        if copy.as_deref() == Some("OBS\r\n") {
            observer = copy;
            break;
        }
    }
    assert_eq!(
        observer.as_deref(),
        Some("OBS\r\n"),
        "the observer block keeps exact source bytes and stays separate"
    );
    let whole = whole_copy(&mut model).expect("whole document copy");
    assert!(
        whole.contains("CANON\r\n") && whole.contains("OBS\r\n"),
        "Y covers canonical body + retained observer source: {whole:?}"
    );
    assert!(
        !whole.contains("[stdout]") && !whole.contains("后台观察输出"),
        "observer chrome never enters the composite payload: {whole:?}"
    );
}


#[test]
fn t4_tool_body_and_continuations_align_two_columns_and_assistant_returns_to_baseline() {
    let output = format!("{}END", "x".repeat(120));
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "indent",
        "bash",
        json!({ "card": "terminal", "title": "run long" }),
    ));
    model.apply(&tool_result(
        2,
        "indent",
        "bash",
        json!({ "card": "terminal", "output": output }),
        false,
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "ASSISTANT-BODY" }),
    ));
    model.fullscreen_mut().jump_end();
    // select the assistant? jump_end is on the assistant; go up is fine.
    let rows = model.fullscreen_mut().viewport(40, 40);
    let texts: Vec<String> = rows.rows.iter().map(ToString::to_string).collect();
    let title = texts
        .iter()
        .find(|text| text.contains("run long"))
        .expect("tool title");
    let action_at = title.find("执行").expect("action word");
    let x = UnicodeWidthStr::width(&title[..action_at]);
    // 行首 1 列焦点槽（selection bar）之后才是卡片自身的 `▾ ` 前缀。
    assert_eq!(
        x, 3,
        "Fullscreen title text starts after the focus gutter + card marker: {title:?}"
    );
    let mut saw_tool = false;
    let mut saw_assistant = false;
    for text in &texts {
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= 40,
            "row overflow: {text:?}"
        );
        if text.contains('x') || text.contains("END") {
            saw_tool = true;
            assert_eq!(
                UnicodeWidthStr::width(&text[..text.find(['x', 'E']).unwrap()]),
                x + 2,
                "tool body/soft-wrap starts exactly at X+2 terminal columns: {text:?}"
            );
        }
        if text.contains("ASSISTANT-BODY") {
            saw_assistant = true;
            assert_eq!(
                text.chars().take_while(|ch| *ch == ' ').count(),
                1,
                "assistant body returns to the normal message column after the gutter: {text:?}"
            );
        }
    }
    assert!(saw_tool && saw_assistant, "both kinds rendered: {texts:?}");
}


#[test]
fn t6_running_failed_cancelled_and_nonzero_exit_are_explicit_text() {
    // Running.
    let mut running = TimelineModel::new();
    running.apply(&tool_call(
        1,
        "run",
        "bash",
        json!({ "card": "terminal", "title": "sleep 1" }),
    ));
    let text = viewport_text(&mut running, 80, 10);
    assert!(
        text.contains("执行 × 1") && !text.contains("运行中"),
        "{text}"
    );
    running.fullscreen_mut().jump_end();
    running.fullscreen_mut().toggle_selected_fold();
    let expanded = viewport_text(&mut running, 80, 10);
    assert!(expanded.contains("运行中"), "{expanded}");

    // Failed: one real short reason, no error duplicated into the title.
    let mut failed = TimelineModel::new();
    failed.apply(&tool_call(
        1,
        "fail",
        "bash",
        json!({ "card": "terminal", "title": "false" }),
    ));
    failed.apply(&tool_result(
        2,
        "fail",
        "bash",
        json!({ "card": "generic", "content": [{ "type": "text", "text": "permission denied" }] }),
        true,
    ));
    let text = viewport_text(&mut failed, 80, 10);
    assert!(text.contains("失败"), "{text}");
    assert!(text.contains("permission denied"), "{text}");
    assert!(
        failed.fullscreen().nodes()[0].title.as_ref() == "false",
        "the title stays action+object"
    );

    // Cancelled signal is text, not just a colour.
    let mut cancelled = TimelineModel::new();
    cancelled.apply(&tool_call(
        1,
        "cancel",
        "bash",
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    cancelled.apply(&tool_result(
        2,
        "cancel",
        "bash",
        json!({ "card": "terminal", "output": "", "signal": "SIGINT" }),
        true,
    ));
    let text = viewport_text(&mut cancelled, 80, 10);
    assert!(text.contains("■ 已停止"), "{text}");
    assert!(text.contains("SIGINT"), "{text}");

    // Real durable abort identity (no signal field) is still a cancel.
    let mut aborted = TimelineModel::new();
    aborted.apply(&tool_call(
        1,
        "aborted",
        "bash",
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    aborted.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "name": "bash",
            "callId": "aborted",
            "error": true,
            "isError": true,
            "errorName": "ToolAborted",
            "errorCode": "TOOL_ABORTED",
            "view": { "card": "generic", "content": [{ "type": "text", "text": "aborted" }] }
        }),
    ));
    let text = viewport_text(&mut aborted, 80, 10);
    assert!(text.contains("已取消"), "{text}");

    // A successful terminal result with a non-zero exit never hides it.
    let mut exit = TimelineModel::new();
    exit.apply(&tool_call(
        1,
        "exit",
        "bash",
        json!({ "card": "terminal", "title": "probe" }),
    ));
    exit.apply(&tool_result(
        2,
        "exit",
        "bash",
        json!({ "card": "terminal", "output": "", "exitCode": 3 }),
        false,
    ));
    let text = viewport_text(&mut exit, 80, 10);
    assert!(text.contains("exit 3"), "{text}");

    // Normal success: no fixed exit-0/duration footer.
    let mut ok = TimelineModel::new();
    ok.apply(&tool_call(
        1,
        "ok",
        "bash",
        json!({ "card": "terminal", "title": "true" }),
    ));
    ok.apply(&tool_result(
        2,
        "ok",
        "bash",
        json!({ "card": "terminal", "output": "", "exitCode": 0 }),
        false,
    ));
    let text = viewport_text(&mut ok, 80, 10);
    assert!(!text.contains("exit 0"), "{text}");
    assert!(!text.contains("耗时"), "{text}");
}

#[test]
fn t6_live_output_and_background_updates_do_not_reset_a_manual_fold() {
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "live",
        "bash",
        json!({ "card": "terminal", "title": "tail -f" }),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    model.fullscreen_mut().toggle_selected_fold();
    model.fullscreen_mut().toggle_selected_fold();
    assert!(!model.fullscreen().nodes()[0].collapsed, "fixture expanded");
    model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "job-live",
            "owner": "parent",
            "kind": "bash",
            "label": "live",
            "startedAt": 100.0,
            "toolCall": { "callId": "live", "rootCallId": "live" }
        }),
    ));
    model.apply(&control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "parent",
            "generation": 1,
            "jobId": "job-live",
            "jobOwner": "parent",
            "jobKind": "bash",
            "jobLabel": "live",
            "chunks": [{ "at": 0, "text": "STREAM\r\n", "channel": "stdout" }],
            "fromTotal": 0,
            "toTotal": 8,
            "lossy": false,
            "channels": ["stdout"]
        }),
    ));
    assert!(
        !model.fullscreen().nodes()[0].collapsed,
        "live output reset the manual fold"
    );
}


#[test]
fn t7_grouping_needs_presenter_categories_and_keeps_member_details() {
    let read = |model: &mut TimelineModel, seq: u32, id: &str, path: &str| {
        model.apply(&tool_call(
            seq,
            id,
            "read",
            json!({ "card": "generic", "kind": "read", "title": format!("Read {path}") }),
        ));
        model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({
                "name": "read",
                "callId": id,
                "isError": false,
                "view": {
                    "card": "read",
                    "path": path,
                    "lines": [{ "number": 1, "text": format!("BODY-{path}") }],
                    "totalLines": 1
                }
            }),
        ));
    };
    let mut model = TimelineModel::new();
    apply_items(&mut model, false);
    read(&mut model, 1, "r1", "a.rs");
    read(&mut model, 3, "r2", "b.rs");
    let text = viewport_text(&mut model, 80, 20);
    assert!(text.contains("读取 × 2"), "grouped preview: {text}");
    assert!(!text.contains("a.rs") && !text.contains("b.rs"));

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut model, 80, 20);
    assert!(text.contains("a.rs") && text.contains("b.rs"), "{text}");

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 40)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(viewer.contains("b.rs"), "member detail: {viewer}");
    assert!(viewer.contains("BODY-b.rs"), "member body: {viewer}");
}

#[test]
fn t7_hidden_nodes_and_real_events_break_a_browse_run() {
    let read = |model: &mut TimelineModel, seq: u32, id: &str, path: &str| {
        model.apply(&tool_call(
            seq,
            id,
            "read",
            json!({ "card": "generic", "kind": "read", "title": format!("Read {path}") }),
        ));
        model.apply(&tool_result(
            seq + 1,
            id,
            "read",
            json!({ "card": "read", "path": path, "lines": [{ "number": 1, "text": "ok" }] }),
            false,
        ));
    };
    let scenarios: Vec<(&str, Box<dyn Fn(&mut TimelineModel, u32)>)> = vec![
        (
            "hidden context",
            Box::new(|model, seq| {
                model.apply(&ev(
                    seq,
                    "system_message",
                    json!({ "text": "HIDDEN-CONTEXT" }),
                ));
            }),
        ),
        (
            "assistant stage reply",
            Box::new(|model, seq| {
                model.apply(&ev(
                    seq,
                    "assistant_message",
                    json!({ "content": "stage done" }),
                ));
            }),
        ),
        (
            "modification",
            Box::new(|model, seq| {
                model.apply(&tool_call(
                    seq,
                    "edit",
                    "write",
                    json!({ "card": "diff", "title": "Write y", "diffs": [{ "path": "y", "oldText": "", "newText": "y" }] }),
                ));
                model.apply(&tool_result(
                    seq + 1,
                    "edit",
                    "write",
                    json!({ "card": "diff", "title": "Write y", "diffs": [{ "path": "y", "oldText": "", "newText": "y" }] }),
                    false,
                ));
            }),
        ),
        (
            "failure",
            Box::new(|model, seq| {
                model.apply(&tool_call(
                    seq,
                    "bad",
                    "read",
                    json!({ "card": "generic", "kind": "read", "title": "Read bad" }),
                ));
                model.apply(&tool_result(
                    seq + 1,
                    "bad",
                    "read",
                    json!({ "card": "generic", "content": [{ "type": "text", "text": "boom" }] }),
                    true,
                ));
            }),
        ),
    ];
    for (name, breaker) in scenarios {
        let mut model = TimelineModel::new();
        apply_items(&mut model, false);
        read(&mut model, 1, "a", "a.rs");
        breaker(&mut model, 3);
        let next = if name == "modification" { 5 } else { 4 };
        read(&mut model, next, "b", "b.rs");
        let text = viewport_text(&mut model, 80, 30);
        assert!(!text.contains("浏览"), "{name} must split the run: {text}");
        assert!(
            text.contains("a") && text.contains("b"),
            "{name}: members stay reachable: {text}"
        );
    }
}


#[test]
fn t8_tool_timing_renders_only_real_duration_and_never_changes_the_body() {
    let mut model = TimelineModel::new();
    apply_items(&mut model, false);
    model.apply(&timed(
        tool_call(
            1,
            "timed",
            "bash",
            json!({ "card": "terminal", "title": "probe" }),
        ),
        1_000.0,
    ));
    model.apply(&timed(
        tool_result(
            2,
            "timed",
            "bash",
            json!({ "card": "terminal", "output": "OUT", "exitCode": 0 }),
            false,
        ),
        2_500.0,
    ));
    let off = viewport_text(&mut model, 80, 10);
    assert!(!off.contains("1.5s"), "toolTiming off hides it: {off}");
    let body_before = tool_node(&model, "timed").body.clone();

    model
        .fullscreen_mut()
        .set_display_items(&display_items(true, true));
    let on = viewport_text(&mut model, 80, 10);
    assert!(
        on.contains("1.5s"),
        "toolTiming on shows the real duration: {on}"
    );
    assert_eq!(
        tool_node(&model, "timed").body,
        body_before,
        "the facet must not switch/edit the result body"
    );

    // Unknown end time: no fabricated duration even with the facet on.
    let mut unknown = TimelineModel::new();
    apply_items(&mut unknown, true);
    unknown.apply(&timed(
        tool_call(
            1,
            "unknown",
            "bash",
            json!({ "card": "terminal", "title": "probe" }),
        ),
        1_000.0,
    ));
    unknown.apply(&tool_result(
        2,
        "unknown",
        "bash",
        json!({ "card": "terminal", "output": "OUT" }),
        false,
    ));
    let text = viewport_text(&mut unknown, 80, 10);
    assert!(
        !text.contains("1.5s") && !text.contains("耗时"),
        "no fabricated timing: {text}"
    );
}

#[test]
fn t8_minimal_tool_timing_uses_the_same_facet_switch() {
    let mut on = TimelineModel::new();
    on.apply(&control(
        "display_config",
        json!({
            "preset": "custom",
            "items": items_json(true),
            "minimal": {
                "showTool": true, "showThinking": true, "thinkingCollapsed": false,
                "showTurn": true, "showStep": false
            }
        }),
    ));
    on.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    on.apply(&timed(
        tool_call(
            1,
            "m-timed",
            "bash",
            json!({ "card": "terminal", "title": "probe" }),
        ),
        1_000.0,
    ));
    on.apply(&timed(
        tool_result(
            2,
            "m-timed",
            "bash",
            json!({ "card": "terminal", "output": "OUT" }),
            false,
        ),
        2_500.0,
    ));
    let commits = on.take_commits(80);
    let text = commits[0]
        .lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("1.5s"), "{text}");

    let mut off = TimelineModel::new();
    off.apply(&control(
        "display_config",
        json!({
            "preset": "custom",
            "items": items_json(false),
            "minimal": {
                "showTool": true, "showThinking": true, "thinkingCollapsed": false,
                "showTurn": true, "showStep": false
            }
        }),
    ));
    off.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    off.apply(&timed(
        tool_call(
            1,
            "m-timed",
            "bash",
            json!({ "card": "terminal", "title": "probe" }),
        ),
        1_000.0,
    ));
    off.apply(&timed(
        tool_result(
            2,
            "m-timed",
            "bash",
            json!({ "card": "terminal", "output": "OUT" }),
            false,
        ),
        2_500.0,
    ));
    let commits = off.take_commits(80);
    let text = commits[0]
        .lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!text.contains("1.5s"), "{text}");
}


#[test]
fn same_text_two_independent_executions_remain_two_nodes() {
    let mut model = TimelineModel::new();
    for (index, call_id) in ["same-1", "same-2"].iter().enumerate() {
        let seq = (index as u32) * 3 + 1;
        let job_id = format!("same-job-{}", index + 1);
        model.apply(&tool_call(
            seq,
            call_id,
            "bash",
            json!({ "card": "terminal", "title": "echo SAME" }),
        ));
        model.apply(&ev(
            seq + 1,
            kind::JOB_REGISTERED,
            json!({
                "jobId": job_id,
                "owner": "parent",
                "kind": "bash",
                "label": "same",
                "startedAt": 100.0,
                "toolCall": { "callId": call_id, "rootCallId": call_id }
            }),
        ));
        model.apply(&tool_result(
            seq + 2,
            call_id,
            "bash",
            json!({ "card": "terminal", "output": "SAME\r\n", "exitCode": 0 }),
            false,
        ));
    }
    let tools: Vec<_> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(tools.len(), 2, "same command/output is not an identity");
    assert_eq!(tools[0].execution_call_id(), Some("same-1"));
    assert_eq!(tools[1].execution_call_id(), Some("same-2"));
    assert_eq!(tools[0].linked_job_ids(), ["same-job-1"]);
    assert_eq!(tools[1].linked_job_ids(), ["same-job-2"]);
    let text = viewport_text(&mut model, 80, 10);
    assert_eq!(text.matches("执行 echo SAME").count(), 2, "{text}");
}

// (fresh): Run cards stay compact and truthful

fn apply_linked_job(
    model: &mut TimelineModel,
    seq: u32,
    call_id: &str,
    job_id: &str,
    chunks: Value,
    channels: Value,
    detail: &str,
) {
    model.apply(&ev(
        seq,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job_id,
            "owner": "parent",
            "kind": "bash",
            "label": format!("label-{job_id}"),
            "startedAt": 100.0,
            "toolCall": { "callId": call_id, "rootCallId": call_id }
        }),
    ));
    model.apply(&control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "parent",
            "generation": 1,
            "jobId": job_id,
            "jobOwner": "parent",
            "jobKind": "bash",
            "jobLabel": format!("label-{job_id}"),
            "chunks": chunks,
            "fromTotal": 0,
            "toTotal": 64,
            "lossy": false,
            "channels": channels,
        }),
    ));
    model.apply(&ev(
        seq + 1,
        kind::JOB_SETTLED,
        json!({
            "jobId": job_id,
            "owner": "parent",
            "kind": "bash",
            "label": format!("label-{job_id}"),
            "startedAt": 100.0,
            "finishedAt": 101.0,
            "status": "completed",
            "cause": "producer",
            "producerReported": true,
            "detail": detail,
            "toolCall": { "callId": call_id, "rootCallId": call_id }
        }),
    ));
}

#[test]
fn f1_run_card_has_no_fixed_observer_hint_and_preview_follows_title() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "run",
        "bash",
        json!({
            "card": "terminal",
            "title": "printf 'L1\\nL2\\nL3\\nL4\\n'",
            "description": "Print probe lines L1-L4"
        }),
    ));
    apply_linked_job(
        &mut model,
        2,
        "run",
        "job-run",
        json!([
            { "at": 0, "text": "L1\nL2\n", "channel": "stdout" },
            { "at": 8, "text": "Job output · literal\nL4\n", "channel": "stdout" }
        ]),
        json!(["stdout"]),
        "exit code: 0",
    );
    model.apply(&tool_result(
        4,
        "run",
        "bash",
        json!({
            "card": "terminal",
            "title": "printf 'L1\\nL2\\nL3\\nL4\\n'",
            "description": "Print probe lines L1-L4",
            "output": "L1\nJob output · literal\nL3\nL4",
            "exitCode": 0
        }),
        false,
    ));

    // Collapsed: one action/object title. No observer metadata hint, no
    // stdout channel, no presenter description.
    let collapsed = viewport_text(&mut model, 120, 40);
    assert!(collapsed.contains("Run printf"), "{collapsed}");
    assert!(!collapsed.contains("Job output"), "{collapsed}");
    assert!(!collapsed.contains("后台输出"), "{collapsed}");
    assert!(!collapsed.contains("stdout"), "{collapsed}");
    assert!(
        !collapsed.contains("Print probe lines L1-L4"),
        "{collapsed}"
    );

    // Expanded: preview directly follows the title (no description/hint row).
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let expanded = viewport_text(&mut model, 120, 40);
    let lines: Vec<String> = expanded.lines().map(str::to_string).collect();
    let title = lines
        .iter()
        .position(|line| line.contains("Run printf"))
        .expect("tool title");
    let preview = lines
        .iter()
        .position(|line| line.trim_start() == "└ L1")
        .expect("direct preview");
    assert_eq!(preview, title + 1, "preview is not adjacent: {lines:#?}");
    assert!(!expanded.contains("Print probe lines L1-L4"), "{expanded}");
    assert!(
        expanded.contains("Job output · literal"),
        "literal output text is retained, not filtered: {expanded}"
    );

    // The presenter description stays reachable in the existing Viewer detail.
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(viewer.contains("Presenter description"), "{viewer}");
    assert!(viewer.contains("Print probe lines L1-L4"), "{viewer}");
    assert!(
        viewer.contains("Background observer output"),
        "the retained observer section is readable: {viewer}"
    );

    // Y covers the body, its detail facts and the retained observer source;
    // UI labels/channel gutters stay out.
    let whole = whole_copy(&mut model).expect("whole document copy");
    assert!(
        whole.contains("L1\nJob output · literal\nL3\nL4")
            && whole.contains("Print probe lines L1-L4")
            && whole.contains("L2"),
        "Y covers body + detail + observer source: {whole:?}"
    );
    assert!(
        !whole.contains("Background observer output") && !whole.contains("[stdout]"),
        "observer chrome never enters the composite payload: {whole:?}"
    );
    let node = tool_node(&model, "run");
    let copies: Vec<String> = node
        .execution_sections()
        .iter()
        .flat_map(|section| section.lines.iter().filter_map(|line| line.copy.clone()))
        .collect();
    assert!(copies.iter().any(|copy| copy == "Job output · literal"));
}

#[test]
fn f2_nonzero_terminal_uses_typed_stderr_cause_not_display_text() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "fail",
        "bash",
        json!({
            "card": "terminal",
            "title": "bash -lc 'echo boom >&2; exit 7'",
            "description": "Run command that fails with exit 7"
        }),
    ));
    apply_linked_job(
        &mut model,
        2,
        "fail",
        "job-fail",
        json!([{ "at": 0, "text": "boom\n", "channel": "stderr" }]),
        json!(["stderr"]),
        "exit code: 7",
    );
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "name": "bash",
            "callId": "fail",
            "isError": false,
            "rawContent": [{ "type": "text", "text": "[stderr]\nboom\n[exit code: 7]" }],
            "view": {
                "card": "terminal",
                "title": "bash -lc 'echo boom >&2; exit 7'",
                "output": "[stderr]\nboom",
                "exitCode": 7
            }
        }),
    ));

    let collapsed = viewport_text(&mut model, 120, 40);
    assert!(collapsed.contains("exit 7"), "{collapsed}");
    assert!(!collapsed.contains("Job output"), "{collapsed}");
    assert!(!collapsed.contains("Run command that fails"), "{collapsed}");
    let lines: Vec<String> = collapsed.lines().map(str::to_string).collect();
    let title = lines
        .iter()
        .position(|line| line.contains("Run bash"))
        .expect("tool title");
    let reason = lines
        .iter()
        .position(|line| line.contains("reason · boom"))
        .expect("typed stderr cause");
    assert_eq!(reason, title + 1, "cause row position: {lines:#?}");

    // Complete raw detail and copy remain reachable and unchanged.
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(viewer.contains("Failure reason"), "{viewer}");
    assert!(viewer.contains("boom"), "{viewer}");
    assert!(viewer.contains("[exit code: 7]"), "{viewer}");
    let whole = whole_copy(&mut model).expect("whole document copy");
    assert!(
        whole.starts_with("[stderr]\nboom") && whole.contains("boom") && whole.contains("7"),
        "Y covers body + typed failure detail: {whole:?}"
    );

    let node = tool_node(&model, "fail");
    assert_eq!(node.failure_reason.as_deref(), Some("boom"));
    assert_eq!(node.job_status(), Some("completed"));
    assert_eq!(node.job_detail(), Some("exit code: 7"));
}

#[test]
fn f2_controls_do_not_invent_causes_or_override_host_reason() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    // (a) stdout carries literal [stderr]/Job output text and the canonical
    // view repeats it: no typed stderr -> no fabricated cause.
    let mut stdout_model = TimelineModel::new();
    stdout_model.apply(&tool_call(
        1,
        "stdout",
        "bash",
        json!({ "card": "terminal", "title": "echo marker" }),
    ));
    apply_linked_job(
        &mut stdout_model,
        2,
        "stdout",
        "job-stdout",
        json!([{ "at": 0, "text": "Job output · 1 lines · stdout\n[stderr]\nnot-a-cause\n", "channel": "stdout" }]),
        json!(["stdout"]),
        "exit code: 7",
    );
    stdout_model.apply(&tool_result(
        4,
        "stdout",
        "bash",
        json!({
            "card": "terminal",
            "title": "echo marker",
            "output": "[stderr]\nnot-a-cause",
            "exitCode": 7
        }),
        false,
    ));
    let node = tool_node(&stdout_model, "stdout");
    assert_eq!(node.failure_reason, None, "stdout is not a cause source");
    let text = viewport_text(&mut stdout_model, 120, 40);
    assert!(text.contains("exit 7"), "{text}");
    assert!(!text.contains("reason ·"), "no invented cause: {text}");

    // (b) successful exit 0 with a real typed stderr warning: no failure cause.
    let mut warning_model = TimelineModel::new();
    warning_model.apply(&tool_call(
        1,
        "warning",
        "bash",
        json!({ "card": "terminal", "title": "warn" }),
    ));
    apply_linked_job(
        &mut warning_model,
        2,
        "warning",
        "job-warning",
        json!([{ "at": 0, "text": "warning: deprecated\n", "channel": "stderr" }]),
        json!(["stderr"]),
        "exit code: 0",
    );
    warning_model.apply(&tool_result(
        4,
        "warning",
        "bash",
        json!({ "card": "terminal", "title": "warn", "output": "ok", "exitCode": 0 }),
        false,
    ));
    assert_eq!(
        tool_node(&warning_model, "warning").failure_reason,
        None,
        "a successful stderr warning is not a failure cause"
    );
    let text = viewport_text(&mut warning_model, 120, 40);
    assert!(!text.contains("reason ·"), "{text}");

    // (c) signal/nonzero with no typed stderr: status stays truthful, no cause.
    let mut signal_model = TimelineModel::new();
    signal_model.apply(&tool_call(
        1,
        "signal",
        "bash",
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    apply_linked_job(
        &mut signal_model,
        2,
        "signal",
        "job-signal",
        json!([]),
        json!([]),
        "signal: SIGTERM",
    );
    signal_model.apply(&tool_result(
        4,
        "signal",
        "bash",
        json!({ "card": "terminal", "title": "sleep 9", "output": "", "signal": "SIGTERM" }),
        false,
    ));
    assert_eq!(
        tool_node(&signal_model, "signal").failure_reason,
        None,
        "absent typed data is honest absence"
    );
    let text = viewport_text(&mut signal_model, 120, 40);
    assert!(text.contains("SIGTERM"), "{text}");
    assert!(!text.contains("reason ·"), "{text}");

    // (d) host reason priority: a failed result's raw reason wins over the
    // typed stderr text of the same execution.
    let mut host_model = TimelineModel::new();
    host_model.apply(&tool_call(
        1,
        "host",
        "bash",
        json!({ "card": "terminal", "title": "deny" }),
    ));
    apply_linked_job(
        &mut host_model,
        2,
        "host",
        "job-host",
        json!([{ "at": 0, "text": "boom\n", "channel": "stderr" }]),
        json!(["stderr"]),
        "exit code: 1",
    );
    host_model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "name": "bash",
            "callId": "host",
            "error": true,
            "isError": true,
            "reason": "permission denied",
            "view": { "card": "generic", "content": [{ "type": "text", "text": "permission denied" }] }
        }),
    ));
    let node = tool_node(&host_model, "host");
    assert_eq!(node.failure_reason.as_deref(), Some("permission denied"));
    let text = viewport_text(&mut host_model, 120, 40);
    assert!(text.contains("reason · permission denied"), "{text}");
    assert!(!text.contains("reason · boom"), "{text}");

    // (e) the real host reason settles first; a late typed-stderr flush must
    // not overwrite it (observer data can arrive after the result).
    let mut late_model = TimelineModel::new();
    late_model.apply(&tool_call(
        1,
        "late",
        "bash",
        json!({ "card": "terminal", "title": "late" }),
    ));
    late_model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "job-late",
            "owner": "parent",
            "kind": "bash",
            "label": "late",
            "startedAt": 100.0,
            "toolCall": { "callId": "late", "rootCallId": "late" }
        }),
    ));
    late_model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({
            "name": "bash",
            "callId": "late",
            "error": true,
            "isError": true,
            "reason": "permission denied",
            "view": { "card": "generic", "content": [{ "type": "text", "text": "permission denied" }] }
        }),
    ));
    late_model.apply(&control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "parent",
            "generation": 1,
            "jobId": "job-late",
            "jobOwner": "parent",
            "jobKind": "bash",
            "jobLabel": "late",
            "chunks": [{ "at": 0, "text": "boom\n", "channel": "stderr" }],
            "fromTotal": 0,
            "toTotal": 5,
            "lossy": false,
            "channels": ["stderr"],
        }),
    ));
    let node = tool_node(&late_model, "late");
    assert_eq!(
        node.failure_reason.as_deref(),
        Some("permission denied"),
        "late typed data never overwrites the host reason"
    );
    let text = viewport_text(&mut late_model, 120, 40);
    assert!(text.contains("reason · permission denied"), "{text}");
    assert!(!text.contains("reason · boom"), "{text}");
}


fn minimal_commit_text(model: &mut TimelineModel, width: usize) -> String {
    model
        .take_commits(width)
        .iter()
        .flat_map(|commit| commit.lines.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A settled Minimal terminal call whose description lives on the CALL view
/// (the official presenter shape); the result view omits it.
fn minimal_terminal_model(call_id: &str, description: Option<&str>, output: &str) -> TimelineModel {
    let mut model = TimelineModel::new();
    apply_items(&mut model, false);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut call_view = json!({ "card": "terminal", "title": "printf probe" });
    if let Some(description) = description {
        call_view["description"] = json!(description);
    }
    model.apply(&tool_call(1, call_id, "bash", call_view));
    model.apply(&tool_result(
        2,
        call_id,
        "bash",
        json!({
            "card": "terminal",
            "title": "printf probe",
            "output": output,
            "exitCode": 0
        }),
        false,
    ));
    model
}

fn twelve_line_output() -> String {
    (1..=12)
        .map(|line| format!("line-{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn f1_minimal_expand_restores_presenter_description_after_preview() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    let output = twelve_line_output();
    let mut model = minimal_terminal_model("min-desc", Some("presenter-style summary"), &output);

    // Collapsed inline card stays the compact action/object title: no
    // description chrome, no fixed retained-output row.
    let collapsed = minimal_commit_text(&mut model, 80);
    assert!(collapsed.contains("Run printf probe"), "{collapsed}");
    assert!(
        !collapsed.contains("presenter-style summary"),
        "inline card stays compact: {collapsed}"
    );
    assert!(
        !collapsed.contains("Presenter description"),
        "no description label inline: {collapsed}"
    );
    assert!(!collapsed.contains("Job output"), "{collapsed}");

    // The explicit full reprint restores the retained presenter fact after
    // the complete preview, and still follows the title directly.
    model.request_expand();
    let expanded = minimal_commit_text(&mut model, 80);
    assert!(
        expanded.contains("Presenter description"),
        "explicit /expand restores the label: {expanded}"
    );
    assert!(
        expanded.contains("presenter-style summary"),
        "explicit /expand restores the description text: {expanded}"
    );
    for line in 1..=12 {
        assert!(
            expanded.contains(&format!("line-{line}")),
            "full preview keeps line-{line}: {expanded}"
        );
    }
    let lines: Vec<&str> = expanded.lines().collect();
    let title = lines
        .iter()
        .position(|line| line.contains("Run printf probe"))
        .expect("title row");
    assert!(
        lines[title + 1].contains("line-1"),
        "title->preview adjacency survives the detail footer: {lines:#?}"
    );
    let last_preview = lines
        .iter()
        .position(|line| line.contains("line-12"))
        .expect("last preview row");
    let description = lines
        .iter()
        .position(|line| line.contains("presenter-style summary"))
        .expect("description row");
    assert!(
        description > last_preview,
        "description is a labeled detail footer after the full preview: {lines:#?}"
    );
}

#[test]
fn f1_minimal_expand_omits_absent_or_blank_description() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);
    let output = twelve_line_output();

    for (label, description) in [("absent", None), ("blank", Some("   \n  \t "))] {
        let call_id = format!("min-{label}");
        let mut model = minimal_terminal_model(&call_id, description, &output);
        let _ = minimal_commit_text(&mut model, 80);
        model.request_expand();
        let expanded = minimal_commit_text(&mut model, 80);
        assert!(
            !expanded.contains("Presenter description"),
            "{label}: an absent/blank description adds no fabricated row: {expanded}"
        );
        assert!(
            expanded.contains("line-12"),
            "{label}: the explicit reprint still reaches the full preview: {expanded}"
        );
    }
}

#[test]
fn f1_minimal_expand_wraps_long_cjk_description_without_loss() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    let long_run = "这是一段很长的宿主描述用于验证窄窗口折行不会截断任何内容并且保留全文中段标记甲";
    let description = format!("{long_run}{long_run}{long_run}尾部标记丙\n第二段-标记乙-内容");
    let output = twelve_line_output();
    let mut model = minimal_terminal_model("min-long", Some(&description), &output);
    let _ = minimal_commit_text(&mut model, 40);
    model.request_expand();
    let expanded = minimal_commit_text(&mut model, 40);

    assert!(expanded.contains("Presenter description"));
    // No silent truncation: head, middle and tail of the long CJK run survive,
    // and the hard newline keeps its second paragraph reachable. The wrapper
    // may split a run between rows, so compare the re-joined visible text.
    let lines: Vec<&str> = expanded.lines().collect();
    let joined = lines
        .iter()
        .map(|line| line.trim())
        .collect::<Vec<_>>()
        .join("");
    assert!(joined.contains("这是一段很长的宿主描述"), "{expanded}");
    assert!(joined.contains("中段标记甲"), "{expanded}");
    assert!(joined.contains("尾部标记丙"), "{expanded}");
    assert!(joined.contains("第二段-标记乙-内容"), "{expanded}");

    let second = lines
        .iter()
        .position(|line| line.contains("第二段-标记乙-内容"))
        .expect("second description paragraph");
    assert!(
        lines[second].trim_start().starts_with("第二段"),
        "the description newline is a hard break, not flattened into the first row: {lines:#?}"
    );
    for line in &lines {
        assert!(
            UnicodeWidthStr::width(*line) <= 40,
            "every physical row stays within the narrow width: {line:?}"
        );
    }
}

// Boundary rework: live/replay snapshot parity, empty/short body, label

/// A settled terminal execution printed once, then a new chat identity makes
/// the live node unreachable: the explicit `/expand` must use the retained
/// printed snapshot. `replay` applies the same events in Fullscreen first so
/// Minimal's replay path prints the card, mirroring the same lifecycle.
fn minimal_snapshot_text(description: &str, output: &str, replay: bool) -> String {
    let mut model = TimelineModel::new();
    apply_items(&mut model, false);
    if !replay {
        model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    }
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "session-a", "generation": 1, "cwd": "/tmp" }),
    ));
    model.apply(&tool_call(
        1,
        "snapshot",
        "bash",
        json!({
            "card": "terminal",
            "title": "snapshot probe",
            "description": description
        }),
    ));
    model.apply(&tool_result(
        2,
        "snapshot",
        "bash",
        json!({
            "card": "terminal",
            "title": "snapshot probe",
            "output": output,
            "exitCode": 0
        }),
        false,
    ));
    if replay {
        model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    }
    let _ = minimal_commit_text(&mut model, 80);
    // A new chat identity is the existing snapshot-only branch: live node
    // lookup is rejected, the stored printed view is the honest fallback.
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "session-b", "generation": 2, "cwd": "/tmp" }),
    ));
    model.request_expand();
    minimal_commit_text(&mut model, 80)
}

#[test]
fn f1_minimal_live_snapshot_and_replay_agree_on_presenter_description() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    let live = minimal_snapshot_text("snapshot retained summary", "out-1\nout-2", false);
    let replay = minimal_snapshot_text("snapshot retained summary", "out-1\nout-2", true);
    for (path, text) in [("live", &live), ("replay", &replay)] {
        assert!(
            text.contains("historical snapshot reprint"),
            "{path}: expected the explicit snapshot fallback: {text}"
        );
        assert!(
            text.contains("Presenter description"),
            "{path}: snapshot detail must retain the labeled description: {text}"
        );
        assert!(
            text.contains("snapshot retained summary"),
            "{path}: snapshot detail must retain the presenter text: {text}"
        );
    }
}

#[test]
fn f1_minimal_expand_reaches_description_with_empty_body() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    let mut model = minimal_terminal_model("empty-body", Some("silent command summary"), "");
    let collapsed = minimal_commit_text(&mut model, 80);
    assert!(
        !collapsed.contains("silent command summary")
            && !collapsed.contains("Presenter description"),
        "inline card stays compact: {collapsed}"
    );
    model.request_expand();
    let expanded = minimal_commit_text(&mut model, 80);
    assert!(
        expanded.contains("Presenter description"),
        "explicit /expand must reach the retained description even with no output body: {expanded}"
    );
    assert!(
        expanded.contains("silent command summary"),
        "the full description text survives: {expanded}"
    );
    assert!(
        !expanded.contains("省略") && !expanded.contains("omitted"),
        "no fabricated truncation count for an untruncated body: {expanded}"
    );
}

#[test]
fn f1_minimal_expand_short_body_description_control() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    let mut model = minimal_terminal_model("short-body", Some("short body summary"), "one\ntwo");
    let collapsed = minimal_commit_text(&mut model, 80);
    assert!(
        !collapsed.contains("short body summary") && !collapsed.contains("Presenter description"),
        "inline card stays compact: {collapsed}"
    );
    assert!(
        !collapsed.contains("省略") && !collapsed.contains("omitted"),
        "a short body is not falsely counted as truncated: {collapsed}"
    );
    model.request_expand();
    let expanded = minimal_commit_text(&mut model, 80);
    let lines: Vec<&str> = expanded.lines().collect();
    let title = lines
        .iter()
        .position(|line| line.contains("Run printf probe"))
        .expect("title row");
    assert!(
        lines[title + 1].contains("one"),
        "title->preview adjacency survives: {lines:#?}"
    );
    assert!(
        expanded.contains("Presenter description") && expanded.contains("short body summary"),
        "short-body description remains reachable: {expanded}"
    );
    assert!(
        !expanded.contains("省略") && !expanded.contains("omitted"),
        "the short body still carries no fabricated count: {expanded}"
    );
}

#[test]
fn f1_minimal_expand_empty_body_absent_or_blank_adds_no_row() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    for (label, description) in [("absent", None), ("blank", Some("   \n \t "))] {
        let mut model = minimal_terminal_model(&format!("empty-{label}"), description, "");
        let _ = minimal_commit_text(&mut model, 80);
        model.request_expand();
        let expanded = minimal_commit_text(&mut model, 80);
        assert!(
            !expanded.contains("Presenter description"),
            "{label}: no fabricated description row: {expanded}"
        );
        let hint = model
            .command_hint_line()
            .map(|line| line.to_string())
            .unwrap_or_default();
        assert!(
            hint.contains("No expandable truncated block"),
            "{label}: empty body with no retained description must stay honestly non-expandable: {hint:?}"
        );
    }
}

#[test]
fn f3_minimal_expand_wraps_label_at_narrow_and_wide_widths() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);

    for width in [10usize, 20, 22, 40, 60, 80, 120] {
        let mut model = minimal_terminal_model(
            &format!("label-{width}"),
            Some("narrow label summary"),
            &twelve_line_output(),
        );
        let _ = minimal_commit_text(&mut model, width);
        model.request_expand();
        let expanded = minimal_commit_text(&mut model, width);
        let compact = expanded
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>();
        assert!(
            compact.contains("Presenterdescription"),
            "width {width}: the complete localized label is recoverable: {expanded:?}"
        );
        assert!(
            compact.contains("narrowlabelsummary"),
            "width {width}: the full description remains: {expanded:?}"
        );
        for line in expanded.lines() {
            assert!(
                UnicodeWidthStr::width(line) <= width,
                "width {width}: every physical row stays within the width: {line:?}"
            );
        }
    }
}

#[test]
fn todo_result_cards_keep_each_successful_replacement_in_live_and_replay() {
    fn updates(model: &mut TimelineModel) {
        for (index, todos) in [
            json!([{"content":"历史任务👩‍💻", "status":"in_progress"},
                   {"content":"待做", "status":"pending"}]),
            json!([{"content":"新任务🧪", "status":"in_progress"}]),
            json!([]),
        ]
        .into_iter()
        .enumerate()
        {
            let seq = index as u32 * 3 + 1;
            let call = format!("todo-{index}");
            let mut wire = tool_call(
                seq,
                &call,
                "todo_write",
                json!({"card":"generic","title":"Update todo list"}),
            );
            wire.payload["arguments"] = json!(json!({"todos":todos}).to_string());
            model.apply(&wire);
            model.apply(&ev(seq + 1, kind::TODO_WRITE, json!({"todos":todos})));
            model.apply(&tool_result(
                seq + 2,
                &call,
                "todo_write",
                json!({"card":"generic","title":"Update todo list",
                       "content":[{"type":"text","text":"The model-facing result"}]}),
                false,
            ));
        }
    }

    for mode in ["fullscreen", "minimal"] {
        let mut model = TimelineModel::new();
        apply_items(&mut model, false);
        model.apply(&control("screen_mode", json!({"mode":mode})));
        updates(&mut model);
        let text = if mode == "minimal" {
            minimal_commit_text(&mut model, 60)
        } else {
            viewport_text(&mut model, 120, 40)
        };
        for needle in ["历史任务👩‍💻", "新任务🧪", "待办 1", "待办 0"] {
            assert!(text.contains(needle), "{mode} {needle}: {text}");
        }
        assert!(!text.contains("/expand"), "{text}");
        assert_eq!(text.matches("历史任务👩‍💻").count(), 1, "{text}");
    }
}

#[test]
fn p2_07_unpaired_failure_reuses_the_paired_presenter_summary() {
    let mut paired = TimelineModel::new();
    paired.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "name": "bash",
            "callId": "paired",
            "view": { "card": "terminal", "title": "run" },
        }),
    ));
    paired.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "name": "bash",
            "callId": "paired",
            "isError": true,
            "view": { "error": "presenter-only failure" },
        }),
    ));
    assert_eq!(
        tool_node(&paired, "paired").failure_reason.as_deref(),
        Some("presenter-only failure"),
        "a paired result without a raw reason still names the presenter error"
    );

    let mut unpaired = TimelineModel::new();
    unpaired.apply(&ev(
        1,
        kind::TOOL_RESULT,
        json!({
            "name": "bash",
            "callId": "unpaired",
            "isError": true,
            "view": { "error": "presenter-only failure" },
        }),
    ));
    assert_eq!(
        tool_node(&unpaired, "unpaired").failure_reason.as_deref(),
        Some("presenter-only failure"),
        "an unpaired failed result carries the same summary"
    );
}

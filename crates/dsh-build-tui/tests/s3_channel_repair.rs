//! tool-channel regressions: compact-title sanitization, Minimal /expand
//! timing, interrupted-tool print-once, late-result identity, display-filter
//! boundaries, duplicate turn/end, pending/unknown order and session reset.
//!
//! These pin behavior through the public presentation API; they are not a
//! mirror of the implementation and do not replace PTY/UX/.

use std::collections::HashMap;

use dsh_build_tui::dto::{DisplayHint, PresentationEvent, kind};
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

fn hinted(
    seq: u32,
    kind: &str,
    payload: Value,
    item: &str,
    label: &str,
    body: &str,
) -> PresentationEvent {
    let mut event = ev(seq, kind, payload);
    event.display = Some(DisplayHint {
        item: Some(item.into()),
        label: Some(label.into()),
        body: Some(body.into()),
        raw: None,
        node: None,
        title: None,
    });
    event
}

fn display_items(tool_timing: bool, tools: bool, unknown: bool) -> HashMap<String, bool> {
    [
        ("user", true),
        ("assistant", true),
        ("thinking", true),
        ("tools", tools),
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
        ("unknownFallback", unknown),
        ("notifications", true),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect()
}

fn minimal_map(tools: bool) -> Value {
    json!({
        "showTool": tools, "showThinking": true, "thinkingCollapsed": false,
        "showTurn": true, "showStep": false
    })
}

fn custom_config(tool_timing: bool, tools: bool, unknown: bool) -> PresentationEvent {
    control(
        "display_config",
        json!({
            "preset": "custom",
            "items": serde_json::to_value(display_items(tool_timing, tools, unknown)).unwrap(),
            "minimal": minimal_map(tools)
        }),
    )
}

fn switch_minimal() -> PresentationEvent {
    control("screen_mode", json!({ "mode": "minimal" }))
}

fn tool_call(seq: u32, call_id: &str, view: Value) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_CALL,
        json!({ "name": "bash", "callId": call_id, "view": view }),
    )
}

fn tool_call_with_args(
    seq: u32,
    call_id: &str,
    view: Value,
    arguments: Value,
) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_CALL,
        json!({
            "name": "bash",
            "callId": call_id,
            "view": view,
            "arguments": serde_json::to_string(&arguments).unwrap()
        }),
    )
}

fn tool_result(seq: u32, call_id: &str, view: Value, failed: bool) -> PresentationEvent {
    let mut payload = json!({ "name": "bash", "callId": call_id, "view": view });
    if failed {
        payload["error"] = json!(true);
    }
    ev(seq, kind::TOOL_RESULT, payload)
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
            false,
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

fn peek_text(model: &TimelineModel, width: usize) -> String {
    model
        .peek_commits(width)
        .iter()
        .flat_map(|commit| commit.lines.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_title_count(text: &str, title: &str) -> usize {
    text.matches(title).count()
}

fn has_bidi(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
    })
}

fn tool_nodes(model: &TimelineModel) -> Vec<&dsh_build_tui::fullscreen::FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Tool)
        .collect()
}

const OBJ: &str = "safe\u{202E}evil\u{202C} עברית 👩\u{200D}💻";

#[test]
fn title_sanitizes_every_object_source_and_keeps_raw_arguments() {
    let cases: Vec<(&str, &str, Value, Option<Value>)> = vec![
        (
            "read path",
            "读取",
            json!({ "card": "read", "title": "Read a", "path": OBJ }),
            None,
        ),
        (
            "read locations",
            "读取",
            json!({ "card": "read", "title": "Read b", "locations": [{ "path": OBJ }] }),
            None,
        ),
        (
            "read raw argument",
            "读取",
            json!({ "card": "read", "title": "Read c" }),
            Some(json!({ "file_path": OBJ })),
        ),
        (
            "diff path",
            "修改",
            json!({ "card": "diff", "title": "Edit",
                    "diffs": [{ "path": OBJ, "oldText": "a", "newText": "b" }] }),
            None,
        ),
        (
            "diff raw argument",
            "修改",
            json!({ "card": "diff", "title": "Edit", "diffs": [] }),
            Some(json!({ "file_path": OBJ })),
        ),
        (
            "search raw argument",
            "搜索",
            json!({ "card": "search", "title": "Grep", "files": [], "total": 0 }),
            Some(json!({ "pattern": OBJ })),
        ),
        (
            "web raw argument",
            "打开",
            json!({ "card": "web", "kind": "fetch" }),
            Some(json!({ "url": OBJ })),
        ),
        (
            "read kind path",
            "读取",
            json!({ "card": "generic", "kind": "read", "title": "Read d", "path": OBJ }),
            None,
        ),
        (
            "search kind raw argument",
            "搜索",
            json!({ "card": "generic", "kind": "search", "title": "Grep e" }),
            Some(json!({ "pattern": OBJ })),
        ),
        (
            "list kind path",
            "浏览",
            json!({ "card": "generic", "kind": "list", "title": "List f", "path": OBJ }),
            None,
        ),
        (
            "execute kind raw argument",
            "执行",
            json!({ "card": "generic", "kind": "execute" }),
            Some(json!({ "command": OBJ })),
        ),
    ];

    for (label, action, view, arguments) in cases {
        let mut model = TimelineModel::new();
        let event = match arguments {
            Some(arguments) => tool_call_with_args(1, label, view, arguments),
            None => tool_call(1, label, view),
        };
        model.apply(&event);
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().toggle_selected_fold();
        let row = model
            .fullscreen_mut()
            .viewport(160, 10)
            .rows
            .iter()
            .map(ToString::to_string)
            .find(|row| row.contains("safeevil"))
            .unwrap_or_else(|| panic!("{label}: title row missing"));
        assert!(
            !has_bidi(&row),
            "{label}: bidi controls survived the compact title: {row:?}"
        );
        assert!(
            row.contains("safeevil") && row.contains("עברית") && row.contains("👩\u{200D}💻"),
            "{label}: real object text/RTL/ZWJ lost: {row:?}"
        );
    }

    let mut raw = TimelineModel::new();
    raw.apply(&tool_call_with_args(
        1,
        "raw-retained",
        json!({ "card": "read", "title": "Read raw" }),
        json!({ "file_path": OBJ }),
    ));
    let node = tool_nodes(&raw)
        .into_iter()
        .find(|node| node.execution_call_id() == Some("raw-retained"))
        .expect("tool node");
    assert!(
        node.raw_arguments()
            .is_some_and(|arguments| arguments.contains('\u{202E}')),
        "raw arguments must keep their original bytes"
    );
}

#[test]
fn minimal_expand_uses_real_timing_on_off_and_unknown() {
    let mut on = TimelineModel::new();
    on.apply(&custom_config(true, true, false));
    on.apply(&switch_minimal());
    timed_terminal(&mut on, "expand-on");
    let collapsed = commit_text(&mut on, 100);
    assert!(collapsed.contains("1.5s"), "control: {collapsed:?}");
    on.request_expand();
    let expanded = commit_text(&mut on, 100);
    assert!(
        expanded.contains("1.5s"),
        "expand must keep the enabled real duration: {expanded:?}"
    );

    let mut off = TimelineModel::new();
    off.apply(&custom_config(false, true, false));
    off.apply(&switch_minimal());
    timed_terminal(&mut off, "expand-off");
    off.request_expand();
    let expanded = commit_text(&mut off, 100);
    assert!(
        !expanded.contains("1.5s") && !expanded.contains("耗时"),
        "facet off must hide the duration: {expanded:?}"
    );

    let mut unknown = TimelineModel::new();
    unknown.apply(&custom_config(true, true, false));
    unknown.apply(&switch_minimal());
    unknown.apply(&timed(
        tool_call(
            1,
            "expand-unknown",
            json!({ "card": "terminal", "title": "probe" }),
        ),
        1_000.0,
    ));
    unknown.apply(&tool_result(
        2,
        "expand-unknown",
        json!({ "card": "terminal", "title": "probe", "output": "OUT", "exitCode": 0 }),
        false,
    ));
    unknown.request_expand();
    let expanded = commit_text(&mut unknown, 100);
    assert!(
        !expanded.contains("1.5s") && !expanded.contains("耗时"),
        "unknown end time must not invent a duration: {expanded:?}"
    );
}

fn minimal_unfinished(call_id: &str, handoff: bool) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&custom_config(false, true, false));
    if !handoff {
        model.apply(&switch_minimal());
    }
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&tool_call(
        2,
        call_id,
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    if handoff {
        model.apply(&switch_minimal());
    }
    model.apply(&ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));
    model
}

fn assert_one_unfinished_card(mut model: TimelineModel, title: &str) {
    let text = commit_text(&mut model, 120);
    assert_eq!(
        tool_title_count(&text, title),
        1,
        "exactly one interrupted card: {text:?}"
    );
    assert!(text.contains("未完成"), "typed status: {text:?}");
    assert!(
        !text.contains("1.5s") && !text.contains("耗时") && !text.contains("exit 0"),
        "no fabricated end time/duration/exit: {text:?}"
    );
}

#[test]
fn minimal_live_unfinished_prints_once_after_the_boundary() {
    let mut model = TimelineModel::new();
    model.apply(&custom_config(false, true, false));
    model.apply(&switch_minimal());
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&tool_call(
        2,
        "live-unfinished",
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    let running = peek_text(&model, 120);
    assert!(
        !running.contains("执行 sleep 9"),
        "running tool must not commit before the boundary: {running:?}"
    );
    model.apply(&ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));
    assert_one_unfinished_card(model, "执行 sleep 9");
}

#[test]
fn minimal_midturn_handoff_unfinished_prints_once() {
    let model = minimal_unfinished("handoff-unfinished", true);
    assert_one_unfinished_card(model, "执行 sleep 9");
}

#[test]
fn minimal_post_turn_replay_unfinished_prints_once() {
    // The turn settles in Fullscreen, then Minimal replays the interrupted
    // node. This is the replay channel, not the live handoff path.
    let mut replay = TimelineModel::new();
    replay.apply(&custom_config(false, true, false));
    replay.apply(&ev(1, "turn", json!({ "turn": 1 })));
    replay.apply(&tool_call(
        2,
        "replay-unfinished",
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    replay.apply(&ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));
    replay.apply(&switch_minimal());
    assert_one_unfinished_card(replay, "执行 sleep 9");
}

#[test]
fn normal_result_prints_once_and_late_result_adds_no_primary_card() {
    let mut normal = TimelineModel::new();
    normal.apply(&custom_config(false, true, false));
    normal.apply(&switch_minimal());
    normal.apply(&ev(1, "turn", json!({ "turn": 1 })));
    normal.apply(&tool_call(
        2,
        "normal",
        json!({ "card": "terminal", "title": "probe" }),
    ));
    normal.apply(&tool_result(
        3,
        "normal",
        json!({ "card": "terminal", "title": "probe", "output": "OUT", "exitCode": 0 }),
        false,
    ));
    normal.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    let text = commit_text(&mut normal, 120);
    assert_eq!(tool_title_count(&text, "执行 probe"), 1, "{text:?}");
    assert!(!text.contains("未完成"), "{text:?}");

    let mut late = minimal_unfinished("late", false);
    let first = commit_text(&mut late, 120);
    assert_eq!(tool_title_count(&first, "执行 sleep 9"), 1, "{first:?}");
    late.apply(&tool_result(
        4,
        "late",
        json!({ "card": "terminal", "title": "sleep 9", "output": "LATE", "exitCode": 0 }),
        false,
    ));
    let second = commit_text(&mut late, 120);
    assert_eq!(
        tool_title_count(&second, "执行 sleep 9"),
        0,
        "late result must not create a second primary card: {second:?}"
    );
    let nodes = tool_nodes(&late);
    assert_eq!(nodes.len(), 1, "late result keeps the one shared tool node");
    let node = nodes[0];
    assert!(
        node.settled && !node.failed,
        "late success settles the shared node"
    );
    assert!(!node.unfinished, "shared node receives the late result");
    assert!(
        node.body.contains("LATE"),
        "shared body updated: {:?}",
        node.body
    );
}

#[test]
fn display_filter_drops_unprinted_card_and_preserves_printed_history() {
    let tools_off = custom_config(false, false, false);
    let mut before = minimal_unfinished("filter-before", false);
    before.apply(&tools_off);
    let dropped = commit_text(&mut before, 120);
    assert!(!dropped.contains("执行 sleep 9"), "{dropped:?}");
    before.apply(&custom_config(false, true, false));
    before.apply(&tool_result(
        4,
        "filter-before",
        json!({ "card": "terminal", "title": "sleep 9", "output": "LATE", "exitCode": 0 }),
        false,
    ));
    let first_print = commit_text(&mut before, 120);
    assert_eq!(
        tool_title_count(&first_print, "执行 sleep 9"),
        1,
        "released unprinted identity allows the first print: {first_print:?}"
    );
    assert!(!first_print.contains("未完成"), "{first_print:?}");

    let mut after = minimal_unfinished("filter-after", false);
    let printed = commit_text(&mut after, 120);
    assert_eq!(tool_title_count(&printed, "执行 sleep 9"), 1, "{printed:?}");
    after.apply(&tools_off);
    after.apply(&custom_config(false, true, false));
    after.apply(&tool_result(
        4,
        "filter-after",
        json!({ "card": "terminal", "title": "sleep 9", "output": "LATE", "exitCode": 0 }),
        false,
    ));
    let second = commit_text(&mut after, 120);
    assert_eq!(
        tool_title_count(&second, "执行 sleep 9"),
        0,
        "printed history is not treated as unprinted: {second:?}"
    );
}

#[test]
fn duplicate_turn_end_does_not_reprint_the_interrupted_card() {
    let mut model = minimal_unfinished("duplicate", false);
    let first = commit_text(&mut model, 120);
    assert_eq!(tool_title_count(&first, "执行 sleep 9"), 1, "{first:?}");
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));
    let second = commit_text(&mut model, 120);
    assert_eq!(
        tool_title_count(&second, "执行 sleep 9"),
        0,
        "a repeated turn/end has no newly settled tool: {second:?}"
    );
}

#[test]
fn interrupted_card_preserves_pending_unknown_event_order() {
    let mut model = TimelineModel::new();
    model.apply(&custom_config(false, true, false));
    model.apply(&switch_minimal());
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "user_message", json!({ "content": "USER-A" })));
    model.apply(&hinted(
        3,
        "plugin/custom",
        json!({ "intact": true }),
        "unknownFallback",
        "Unknown event",
        "UNKNOWN-U",
    ));
    model.apply(&tool_call(
        4,
        "order",
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    model.apply(&ev(
        5,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));
    model.apply(&custom_config(false, true, true));
    let text = peek_text(&model, 120);
    let user = text.find("USER-A").expect("user");
    let unknown = text.find("Unknown event").expect("unknown");
    let tool = text.find("执行 sleep 9").expect("tool");
    assert!(
        user < unknown && unknown < tool,
        "pending/unknown order preserved around the boundary card: {text:?}"
    );
}

#[test]
fn session_reset_clears_interrupted_print_once_identity() {
    let mut model = minimal_unfinished("reset-old", false);
    let old = commit_text(&mut model, 120);
    assert_eq!(tool_title_count(&old, "执行 sleep 9"), 1, "{old:?}");
    model.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": "reset-new" }),
    ));
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&tool_call(
        2,
        "reset-new",
        json!({ "card": "terminal", "title": "sleep 9" }),
    ));
    model.apply(&ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));
    let new = commit_text(&mut model, 120);
    assert_eq!(
        tool_title_count(&new, "执行 sleep 9"),
        1,
        "session reset must clear the print-once identity: {new:?}"
    );
    assert!(new.contains("未完成"), "{new:?}");
    assert!(
        !new.contains("filter-old") && !new.contains("reset-old"),
        "old session card must not be reprinted: {new:?}"
    );
}

//! source/purpose classification → visibility gates on real nodes.
//!
//! These tests construct the actual presentation DTO (the TS producer's wire
//! shape) and assert the Rust model only renders what the resolved `/display`
//! items allow. They do not claim UX acceptance.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{DisplayHint, PresentationEvent};
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::terminal_env::TerminalEnv;
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

/// Real producer output (see packages/dsh-build-plugin/tests/display-wire-fixture.test.ts):
/// the same JSON is asserted against the live TS projector and consumed here
/// through serde, so Rust cannot drift to a hand-built DTO shape.
const TS_WIRE: &str =
    include_str!("../../../packages/dsh-build-plugin/tests/fixtures/s2-display-hints.json");

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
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

fn title_hint(seq: u32, title: &str) -> PresentationEvent {
    let mut event = ev(seq, "session/title", json!({ "title": title }));
    event.display = Some(DisplayHint {
        item: None,
        label: None,
        body: None,
        raw: None,
        node: Some(false),
        title: Some(title.into()),
    });
    event
}

/// The resolved 17-item map, mirroring the approved TS preset matrix only for
/// the fields these assertions use (the TS tests own the full matrix).
fn items(preset: &str) -> Value {
    let mut items = json!({
        "user": true, "assistant": true, "thinking": true, "tools": true,
        "mergeTools": true, "turnBoundary": true, "stepBoundary": false,
        "turnTiming": true, "toolTiming": false, "turnUsage": false,
        "messageClock": false, "contextInjection": false, "compaction": true,
        "requestRoute": false, "sessionLifecycle": false,
        "unknownFallback": false, "notifications": true
    });
    match preset {
        "verbose" => {
            items["mergeTools"] = json!(false);
            items["stepBoundary"] = json!(true);
            items["turnTiming"] = json!(true);
            items["turnUsage"] = json!(true);
            items["contextInjection"] = json!(true);
            items["requestRoute"] = json!(true);
        }
        "debug" => {
            items["mergeTools"] = json!(false);
            items["stepBoundary"] = json!(true);
            items["turnTiming"] = json!(true);
            items["turnUsage"] = json!(true);
            items["messageClock"] = json!(true);
            items["contextInjection"] = json!(true);
            items["requestRoute"] = json!(true);
            items["sessionLifecycle"] = json!(true);
            items["unknownFallback"] = json!(true);
        }
        _ => {}
    }
    items
}

fn apply_preset(model: &mut TimelineModel, preset: &str) {
    model.apply(&control(
        "display_config",
        json!({ "preset": preset, "items": items(preset) }),
    ));
}

fn rows_text(model: &mut TimelineModel) -> String {
    model
        .fullscreen_mut()
        .viewport(100, 30)
        .rows
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn s2_context_hint_is_zero_rows_in_default_and_collapsed_in_verbose() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "default");
    model.apply(&hinted(
        1,
        "system_message",
        json!({ "text": "SYSTEM-BODY" }),
        "contextInjection",
        "系统指令",
        "SYSTEM-BODY",
    ));
    let text = rows_text(&mut model);
    assert!(!text.contains("系统指令"), "Default zero rows: {text}");
    assert!(!text.contains("SYSTEM-BODY"), "Default zero bytes: {text}");

    apply_preset(&mut model, "verbose");
    let text = rows_text(&mut model);
    assert!(text.contains("系统指令"), "Verbose source label: {text}");
    assert!(
        !text.contains("SYSTEM-BODY"),
        "Verbose keeps the summary collapsed: {text}"
    );

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let text = rows_text(&mut model);
    assert!(text.contains("SYSTEM-BODY"), "expandable body: {text}");
}

#[test]
fn s2_title_hint_updates_state_without_a_timeline_node() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "s1", "cwd": "/w" }),
    ));
    assert_eq!(
        model.fullscreen().nodes().len(),
        0,
        "chat_start adds no node"
    );
    model.apply(&title_hint(1, "Real Session Title"));
    assert_eq!(
        model.fullscreen().nodes().len(),
        0,
        "title is state, never a chat row"
    );
    let summary = model.exit_summary_line().unwrap_or_default();
    assert!(
        summary.contains("Real Session Title"),
        "title state updated: {summary}"
    );
}

#[test]
fn s2_route_hint_never_rides_the_locked_compaction_gate() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "default");
    model.apply(&hinted(
        1,
        "request_context",
        json!({ "provider": "sample-host", "model": "example-model-small", "contextWindow": 128000 }),
        "requestRoute",
        "路由 · sample-host/example-model-small · ctx 128000",
        "",
    ));
    model.apply(&ev(2, "compaction_start", json!({ "compactionId": "c1" })));
    let text = rows_text(&mut model);
    assert!(
        !text.contains("路由"),
        "requestRoute OFF hides the row: {text}"
    );
    assert!(
        text.contains("压缩中"),
        "locked compaction marker stays visible: {text}"
    );

    apply_preset(&mut model, "verbose");
    let text = rows_text(&mut model);
    assert!(text.contains("路由"), "Verbose shows the route: {text}");
}

#[test]
fn s2_unknown_hint_is_hidden_until_debug_and_raw_viewer_shows_full_data() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "default");
    let mut unknown = hinted(
        1,
        "plugin/custom",
        json!({ "intact": true, "payloadText": "x" }),
        "unknownFallback",
        "未知事件 · plugin/custom",
        "{\n  \"intact\": true\n}",
    );
    if let Some(display) = &mut unknown.display {
        display.raw = Some(json!({ "intact": true }));
    }
    model.apply(&unknown);
    let text = rows_text(&mut model);
    assert!(
        !text.contains("plugin/custom"),
        "unknown hidden by default: {text}"
    );

    apply_preset(&mut model, "debug");
    let text = rows_text(&mut model);
    assert!(
        text.contains("plugin/custom"),
        "Debug releases unknown: {text}"
    );

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('r'))));
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 20)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer.contains("\"intact\""),
        "raw data inspectable: {viewer}"
    );

    // A preset switch changes information level only; it never resets the
    // manually opened Viewer (the body was captured at open time).
    apply_preset(&mut model, "verbose");
    let viewer_after = model
        .fullscreen_mut()
        .viewer_lines(80, 20)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer_after.contains("\"intact\""),
        "preset switch keeps the open Viewer: {viewer_after}"
    );
}

#[test]
fn s2_errors_and_approvals_stay_reachable_with_every_item_off() {
    let mut model = TimelineModel::new();
    let mut all_off = json!({});
    for id in [
        "user",
        "assistant",
        "thinking",
        "tools",
        "mergeTools",
        "turnBoundary",
        "stepBoundary",
        "turnTiming",
        "toolTiming",
        "turnUsage",
        "messageClock",
        "contextInjection",
        "compaction",
        "requestRoute",
        "sessionLifecycle",
        "unknownFallback",
        "notifications",
    ] {
        all_off[id] = json!(false);
    }
    model.apply(&control(
        "display_config",
        json!({ "preset": "custom", "items": all_off }),
    ));
    model.apply(&hinted(
        1,
        "request_context",
        json!({ "provider": "p", "model": "m" }),
        "requestRoute",
        "路由 · p/m",
        "",
    ));
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "error", "message": "boom" } }),
    ));
    model.apply(&ev(
        3,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "callId": "c1", "toolName": "bash", "reason": "needs approval" }),
    ).with_control(true));
    let text = rows_text(&mut model);
    assert!(!text.contains("路由"), "route remains gated off: {text}");
    assert!(text.contains("✗"), "error stays visible: {text}");
    assert!(
        !model.blocking_lines().is_empty(),
        "approval surface remains reachable"
    );
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .any(|node| node.kind == FullscreenNodeKind::Error),
        "explicit Error node exists independent of display items"
    );
}

#[test]
fn s2_message_clock_and_turn_timing_are_real_gates() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "default");
    let mut user = ev(1, "user_message", json!({ "content": "hi" }));
    user.time = Some(1_000.0);
    model.apply(&user);
    let mut start = ev(2, "turn", json!({ "turn": 1 }));
    start.time = Some(1_000.0);
    model.apply(&start);
    let mut end = ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    );
    end.time = Some(4_800.0);
    model.apply(&end);

    let text = rows_text(&mut model);
    assert!(
        !text.contains("01-01"),
        "messageClock OFF hides timestamps: {text}"
    );
    assert!(
        text.contains("耗时 3.8 s") && !text.contains("tok/s"),
        "Default turnTiming ON renders the per-turn elapsed: {text}"
    );
    assert!(
        !text.contains("Tokens") && !text.contains("回合完成"),
        "Default footer keeps elapsed only without old marker/usage: {text}"
    );

    // Explicit user off is authoritative: the fallback marker stays, the elapsed
    // suffix follows the same gate in both screen modes.
    let mut off = items("default");
    off["turnTiming"] = json!(false);
    model.apply(&control(
        "display_config",
        json!({ "preset": "custom", "items": off }),
    ));
    let text = rows_text(&mut model);
    assert!(text.contains("回合完成"), "fallback marker stays: {text}");
    assert!(
        !text.contains("耗时 ") && !text.contains("3.8s") && !text.contains("tok/s"),
        "turnTiming OFF hides elapsed: {text}"
    );

    // Verbose keeps messageClock off while debug delivers messageClock ON.
    apply_preset(&mut model, "verbose");
    let text = rows_text(&mut model);
    assert!(
        !text.contains("01-01"),
        "verbose preset keeps messageClock off: {text}"
    );
    apply_preset(&mut model, "debug");
    let text = rows_text(&mut model);
    assert!(
        text.contains("01-01"),
        "debug preset delivers messageClock ON: {text}"
    );
    assert!(
        text.contains("耗时 3.8 s"),
        "turnTiming ON renders elapsed: {text}"
    );

    // Custom preset honors explicit messageClock ON and OFF.
    let mut custom_clock = items("debug");
    custom_clock["messageClock"] = json!(false);
    model.apply(&control(
        "display_config",
        json!({ "preset": "custom", "items": custom_clock }),
    ));
    let text = rows_text(&mut model);
    assert!(
        !text.contains("01-01"),
        "custom messageClock OFF hides timestamp: {text}"
    );
    custom_clock["messageClock"] = json!(true);
    model.apply(&control(
        "display_config",
        json!({ "preset": "custom", "items": custom_clock }),
    ));
    let text = rows_text(&mut model);
    assert!(
        text.contains("01-01"),
        "custom messageClock ON renders timestamp: {text}"
    );
    assert!(
        text.contains("耗时 3.8s"),
        "custom turnTiming ON renders elapsed: {text}"
    );
}

#[test]
fn s2_ts_projected_wire_json_is_consumed_and_gated_by_preset() {
    let fixture: Value = serde_json::from_str(TS_WIRE).expect("wire fixture JSON");
    let wire = fixture["projected"].as_array().expect("projected array");
    let events: Vec<PresentationEvent> = wire
        .iter()
        .cloned()
        .map(|value| serde_json::from_value::<PresentationEvent>(value).expect("wire DTO"))
        .collect();
    assert_eq!(events.len(), 16);
    assert!(
        events.iter().any(|event| event
            .display
            .as_ref()
            .is_some_and(|hint| hint.item.as_deref() == Some("user"))),
        "notice/content hints survive serde"
    );
    assert!(
        events[7].display.is_none(),
        "human message keeps existing node semantics (no hint)"
    );
    assert_eq!(
        events[11]
            .display
            .as_ref()
            .and_then(|hint| hint.title.as_deref()),
        Some("Real Session Title")
    );

    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "wire-session", "cwd": "/w" }),
    ));
    apply_preset(&mut model, "default");
    for event in &events {
        model.apply(event);
    }
    let text = rows_text(&mut model);
    assert!(
        text.contains("HUMAN-TEXT"),
        "human content prints once: {text}"
    );
    assert!(
        !text.contains("SYSTEM-TEXT"),
        "Default hides ambient context: {text}"
    );
    assert!(
        !text.contains("AGENTS-TEXT"),
        "Default hides AGENTS: {text}"
    );
    assert!(
        text.contains("Notice · something happened"),
        "notice summary reachable: {text}"
    );
    assert!(
        text.contains("aborted")
            && text.contains("child was stopped")
            && !text.contains("CHILD-OUTPUT"),
        "interrupted delegations show their outcome and keep partial output in the detail: {text}"
    );
    assert!(
        !text.contains("JOB-NOTICE-BODY"),
        "verified pure completion is Debug: {text}"
    );
    assert!(!text.contains("Route ·"), "route gated: {text}");
    assert!(!text.contains("Unknown event"), "unknown gated: {text}");
    assert!(
        model
            .exit_summary_line()
            .unwrap_or_default()
            .contains("Real Session Title"),
        "title updates state, not a row"
    );

    apply_preset(&mut model, "verbose");
    let text = rows_text(&mut model);
    assert!(
        text.contains("System instructions"),
        "Verbose shows source label: {text}"
    );
    assert!(
        text.contains("Workspace rules · AGENTS.md"),
        "Verbose AGENTS source: {text}"
    );
    assert!(
        !text.contains("JOB-NOTICE-BODY"),
        "Verbose keeps pure completion in Debug: {text}"
    );
    assert!(
        !text.contains("Unknown event"),
        "Verbose keeps unknown in Debug: {text}"
    );

    apply_preset(&mut model, "debug");
    let text = rows_text(&mut model);
    assert!(
        text.contains("Job notice"),
        "Debug exposes the runtime account row: {text}"
    );
    assert!(
        text.contains("Unknown event · plugin/custom"),
        "Debug exposes unknown: {text}"
    );
}

#[test]
fn s2_hidden_context_breaks_consecutive_tool_grouping() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "default");
    // Two genuinely aggregatable read calls with identical text: only a real
    // causal boundary can keep them apart. Terminal cards are NOT aggregatable
    // and would make this assertion vacuous.
    for (seq, call) in [(1u32, "c1"), (4, "c2")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME" } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME", "text": "ok" } }),
        ));
        if seq == 1 {
            // Hidden in Default, but still a causal boundary: the run
            // must not cross it and merge the two independent executions.
            model.apply(&hinted(
                3,
                "system_message",
                json!({ "text": "BOUNDARY" }),
                "contextInjection",
                "系统指令",
                "BOUNDARY",
            ));
        }
    }
    let text = rows_text(&mut model);
    assert_eq!(
        text.matches("READ-SAME").count(),
        2,
        "both read executions stay separate: {text}"
    );
    assert!(
        !text.contains("浏览"),
        "hidden context closes the browse run: {text}"
    );
}

#[test]
fn s2_legacy_no_hint_role_messages_have_no_always_visible_bypass() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "default");
    model.apply(&ev(
        1,
        "system_message",
        json!({ "role": "System", "text": "LEGACY-SYSTEM-BODY" }),
    ));
    let text = rows_text(&mut model);
    assert!(
        !text.contains("LEGACY-SYSTEM-BODY"),
        "old producer path is context-gated, not always visible: {text}"
    );

    apply_preset(&mut model, "verbose");
    let text = rows_text(&mut model);
    assert!(
        text.contains("LEGACY-SYSTEM-BODY"),
        "Verbose keeps the legacy row reachable: {text}"
    );
}

#[test]
fn s2_manual_fold_survives_preset_switch() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "verbose");
    model.apply(&hinted(
        1,
        "system_message",
        json!({ "text": "FOLD-BODY" }),
        "contextInjection",
        "系统指令",
        "FOLD-BODY",
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let expanded = rows_text(&mut model);
    assert!(
        expanded.contains("FOLD-BODY"),
        "manually expanded: {expanded}"
    );

    apply_preset(&mut model, "debug");
    let after = rows_text(&mut model);
    assert!(
        after.contains("FOLD-BODY"),
        "preset switch keeps the manual expansion: {after}"
    );
}

#[test]
fn timeline_markers_identify_events_even_with_identical_labels() {
    let mut model = TimelineModel::new();
    let mut enabled = items("debug");
    enabled["deliverables"] = json!(true);
    enabled["future"] = json!(true);
    model.apply(&control(
        "display_config",
        json!({"preset":"debug","items":enabled}),
    ));
    for (seq, item) in [
        (1, "user"),
        (2, "contextInjection"),
        (3, "requestRoute"),
        (4, "sessionLifecycle"),
        (5, "unknownFallback"),
        (6, "deliverables"),
        (7, "future"),
    ] {
        model.apply(&hinted(seq, "event", json!({}), item, "Label", "body"));
    }
    model.apply(&ev(8, "unclassified", json!({})));
    model.apply(&ev(9, "request_context", json!({"model":"route-a"})));
    model.apply(&ev(
        10,
        "request_header",
        json!({"reason":"change","header":{"config":{"provider":"p","model":"route-b"}}}),
    ));
    model.apply(&ev(11, "compaction_start", json!({"compactionId":"c"})));
    let text = rows_text(&mut model);
    let icons: String = text
        .lines()
        .filter_map(|line| line.trim_start().chars().next())
        .collect();
    let (expected, route) = if TerminalEnv::current().unicode {
        ("↳¦⇄◦◌◊◌◌⇄⇄◊", "⇄ ")
    } else {
        ("<#@,^/^^@@/", "@ ")
    };
    assert_eq!(icons, expected, "{text}");
    assert_eq!(text.matches(" Label").count(), 7, "{text}");

    apply_preset(&mut model, "default");
    let text = rows_text(&mut model);
    assert_eq!(text.matches(route).count(), 2, "{text}");
    assert!(
        text.contains("route-a") && text.contains("route-b"),
        "{text}"
    );

    let mut disabled = items("default");
    disabled["compaction"] = json!(false);
    model.apply(&control(
        "display_config",
        json!({"preset":"default","items":disabled}),
    ));
    let text = rows_text(&mut model);
    assert!(!text.contains(route), "{text}");
    assert!(
        !text.contains("route-a") && !text.contains("route-b"),
        "{text}"
    );
}

#[test]
fn selected_notice_uses_the_same_foreground_as_its_title() {
    let mut model = TimelineModel::new();
    apply_preset(&mut model, "debug");
    model.apply(&hinted(1, "event", json!({}), "user", "Notice", "body"));
    let timeline = model.fullscreen_mut();
    timeline.set_focus(dsh_build_tui::fullscreen::FullscreenFocus::Timeline);
    let frame = timeline.viewport(44, 10);
    let marker = if TerminalEnv::current().unicode {
        '↳'
    } else {
        '<'
    };
    let notice = format!("{marker} Notice");
    let row = frame
        .rows
        .iter()
        .find(|row| row.to_string().contains(&notice))
        .unwrap();
    let icon = row
        .spans
        .iter()
        .find(|s| s.content.contains(marker))
        .unwrap();
    let title = row
        .spans
        .iter()
        .find(|s| s.content.contains("Notice"))
        .unwrap();
    assert_eq!(icon.style.fg, title.style.fg);
}

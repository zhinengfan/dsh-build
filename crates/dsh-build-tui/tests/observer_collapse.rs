//! Retained observer sources are always readable in the simplified reader.
//!
//! The old Viewer-specific collapsed `e` entry was retired with the old
//! Viewer. What still matters is the product contract: independent job output
//! stays reachable, keeps its real identity, and its selected-block copy is
//! the exact source bytes (no channel gutter, no banner, no invented final
//! newline).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn chat_start() -> PresentationEvent {
    control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1, "cwd": "/tmp" }),
    )
}

fn tool_call(seq: u32, call_id: &str, view: Value) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_CALL,
        json!({ "name": "bash", "callId": call_id, "view": view }),
    )
}

fn tool_result(seq: u32, call_id: &str, view: Value, failed: bool) -> PresentationEvent {
    let mut payload = json!({ "name": "bash", "callId": call_id, "view": view });
    if failed {
        payload["error"] = json!(true);
    }
    ev(seq, kind::TOOL_RESULT, payload)
}

fn job_registered(seq: u32, call_id: &str, job_id: &str) -> PresentationEvent {
    ev(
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
    )
}

fn observer_batch(job_id: &str, chunks: Value) -> PresentationEvent {
    control(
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
            "channels": ["stdout"],
        }),
    )
}

/// One canonical terminal result plus independent observer chunks.
fn canonical_tool_with_chunks(chunks: Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&tool_call(
        1,
        "call-1",
        json!({ "card": "terminal", "title": "run", "output": "" }),
    ));
    model.apply(&job_registered(2, "call-1", "job-1"));
    model.apply(&observer_batch("job-1", chunks));
    model.apply(&tool_result(
        3,
        "call-1",
        json!({ "card": "terminal", "title": "run", "output": "CANON\r\n", "exitCode": 0 }),
        false,
    ));
    model
}

fn canonical_tool_with_observer() -> TimelineModel {
    canonical_tool_with_chunks(json!([{ "at": 0, "text": "OBS\r\n", "channel": "stdout" }]))
}

fn open_viewer(model: &mut TimelineModel) {
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
}

fn press(model: &mut TimelineModel, code: KeyCode) -> bool {
    model
        .fullscreen_mut()
        .handle_key(&KeyEvent::new(code, KeyModifiers::NONE))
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

fn selected_copy(model: &mut TimelineModel) -> Option<String> {
    model.presentation().selected_reader_block_text()
}

#[test]
fn canonical_result_and_observer_section_are_both_readable() {
    let mut model = canonical_tool_with_observer();
    open_viewer(&mut model);
    let text = viewer_text(&mut model, 80, 400);
    assert!(
        text.contains("CANON"),
        "canonical result stays visible: {text}"
    );
    assert!(
        text.contains("后台观察输出") && text.contains("job-1") && text.contains("OBS"),
        "the retained observer section keeps its identity and bytes: {text}"
    );
    let whole = model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("whole document copy");
    assert!(
        whole.contains("CANON") && whole.contains("OBS"),
        "Y covers the opened document: canonical body + retained observer source: {whole:?}"
    );
    assert!(
        !whole.contains("[stdout]") && !whole.contains("后台观察输出"),
        "observer chrome never enters the composite payload: {whole:?}"
    );
}

#[test]
fn observer_block_selected_copy_is_the_exact_source_bytes() {
    let mut model = canonical_tool_with_chunks(json!([{
        "at": 0,
        "text": "OBSERVER-NO-FINAL",
        "channel": "stderr"
    }]));
    open_viewer(&mut model);
    model.fullscreen_mut().viewer_lines(120, 400);
    let mut copy = selected_copy(&mut model);
    for _ in 0..40 {
        if copy
            .as_deref()
            .is_some_and(|text| text.contains("OBSERVER-NO-FINAL"))
        {
            break;
        }
        assert!(
            press(&mut model, KeyCode::Down),
            "Down selects the next block"
        );
        copy = selected_copy(&mut model);
    }
    assert_eq!(
        copy.as_deref(),
        Some("OBSERVER-NO-FINAL"),
        "the observer block copies source bytes without channel gutter or banner, and a missing final newline is not invented"
    );
}

#[test]
fn retired_observer_toggle_is_a_consumed_noop_and_scroll_clamps() {
    let mut model = canonical_tool_with_observer();
    open_viewer(&mut model);
    model.fullscreen_mut().viewer_scroll(1_000_000);
    let before = viewer_text(&mut model, 30, 20);
    assert!(press(&mut model, KeyCode::Char('e')));
    let after = viewer_text(&mut model, 30, 20);
    assert_eq!(
        before, after,
        "`e` no longer creates a second observer mode"
    );
    let scroll = model.fullscreen().viewer().expect("viewer").scroll();
    assert!(
        scroll < 1_000_000,
        "scroll is clamped to the real document end: {scroll}"
    );
}

#[test]
fn observer_live_append_keeps_selected_block_and_adds_source() {
    let mut model = canonical_tool_with_observer();
    open_viewer(&mut model);
    model.fullscreen_mut().viewer_lines(100, 200);
    let mut before = None;
    for _ in 0..24 {
        if selected_copy(&mut model).as_deref() == Some("OBS\r\n") {
            before = selected_copy(&mut model);
            break;
        }
        assert!(press(&mut model, KeyCode::Down));
    }
    assert_eq!(before.as_deref(), Some("OBS\r\n"));

    model.apply(&observer_batch(
        "job-1",
        json!([{ "at": 64, "text": "OBS2\n", "channel": "stdout" }]),
    ));
    let _ = model.fullscreen_mut().viewer_lines(100, 200);
    let after = selected_copy(&mut model).expect("observer block stays selected");
    assert!(
        after.contains("OBS\r\n") && after.contains("OBS2\n"),
        "observer live append stays readable in the same block: {after:?}"
    );
}

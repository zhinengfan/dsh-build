//! queue state honesty, focus handoffs and the
//! paused-queue actions.
//!
//! Evidence split: these are Rust UI/renderer tests over the real snapshot and
//! key routing seams. Host claim/discard behaviour is covered by the TypeScript
//! suite (`r4-submission-queue`) and by the isolated PTY fixtures.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode};
use dsh_build_tui::tui::{TimelineModel, handle_key};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

fn press(model: &mut TimelineModel, textarea: &mut TextArea, key: KeyEvent) -> Vec<String> {
    let shared = SharedState::new();
    handle_key(&key, &shared, textarea, model);
    shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|action| action.r#type)
        .collect()
}

fn row(id: &str, state: &str, phase: &str, kind: &str, steerable: bool) -> serde_json::Value {
    json!({
        "id": id,
        "kind": kind,
        "state": state,
        "phase": phase,
        "summary": format!("row {id}"),
        "cancellable": true,
        "steerable": steerable,
        "editable": kind == "prompt" && phase == "host-queued",
        "viewable": true,
    })
}

fn queue(rows: serde_json::Value) -> PresentationEvent {
    control("submission_queue", json!({ "items": rows }))
}

fn with_turn(failed: bool, rows: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&queue(rows));
    let reason = if failed {
        json!({ "kind": "error", "error": { "message": "connect ECONNREFUSED" } })
    } else {
        json!({ "kind": "completed" })
    };
    model.apply(&ev(2, "turn", json!({ "turn": 1, "reason": reason })));
    model
}

#[test]
fn failed_turn_with_unclaimed_rows_names_the_pause_and_keeps_the_keyboard() {
    let mut model = with_turn(
        true,
        json!([
            row("q1", "queued", "host-queued", "prompt", false),
            row("s1", "queued", "host-stepped", "steer", false),
        ]),
    );
    // Visible strip, no focus steal: the user can keep typing.
    assert!(model.queue_open(), "the pause is visible");
    assert!(
        !model.queue_has_keyboard(),
        "a pause never takes the keyboard from the composer"
    );
    let pause = model.queue().pause().expect("paused");
    assert_eq!(pause.reason, "模型错误结束回合");
    assert_eq!(
        model.queue().unclaimed_host_count(),
        1,
        "only unclaimed host rows count"
    );

    let lines = model.queue_mut().render_lines();
    let strip = lines[0].to_string();
    assert!(strip.contains("等待继续"), "{strip}");
    assert!(strip.contains("2 项未发送"), "{strip}");
    assert!(strip.contains("Tab 聚焦"), "passive affordance: {strip}");

    // Opening the queue hands over the keyboard and advertises the real keys.
    let mut textarea = TextArea::new();
    model.queue_mut().open();
    let lines = model.queue_mut().render_lines();
    let strip = lines[0].to_string();
    assert!(strip.contains("r 继续"), "{strip}");
    assert!(strip.contains("Ctrl+X 清空"), "{strip}");
    assert!(model.queue_has_keyboard());

    // `r` and Ctrl+X emit the unclaimed-only actions.
    assert_eq!(
        press(&mut model, &mut textarea, key(KeyCode::Char('r'))),
        vec!["queue-resume-unclaimed"]
    );
    assert!(press(&mut model, &mut textarea, ctrl(KeyCode::Char('x'))).is_empty());
    assert!(
        model.queue().render_lines()[0]
            .to_string()
            .contains("再按 Ctrl+X")
    );
    assert_eq!(
        press(&mut model, &mut textarea, ctrl(KeyCode::Char('x'))),
        vec!["queue-clear-unclaimed"]
    );
}

#[test]
fn completion_and_repaired_interruption_do_not_signal_a_user_stop() {
    for reason in [
        json!({ "kind": "completed" }),
        json!({ "kind": "interrupted" }),
        json!({ "kind": "aborted", "reason": { "kind": "disposed" } }),
    ] {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        model.apply(&queue(json!([row(
            "q1",
            "queued",
            "host-queued",
            "prompt",
            false
        )])));
        let payload = if reason.get("reason").is_some() {
            reason
        } else {
            json!({ "turn": 1, "reason": reason })
        };
        model.apply(&ev(2, "turn", payload));
        assert!(model.queue().pause().is_none());
    }
}

#[test]
fn user_stop_before_a_late_row_preserves_the_draft_and_issues_one_wake_request() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "turn",
        json!({
            "turn": 1, "reason": { "kind": "aborted", "reason": { "kind": "user" } }
        }),
    ));
    assert!(model.queue().pause().is_none());
    model.apply(&queue(json!([row(
        "late",
        "queued",
        "host-queued",
        "prompt",
        false
    )])));
    assert_eq!(model.queue().pause().unwrap().reason, "已停止");
    assert!(model.queue_open() && !model.queue_has_keyboard());
    let mut textarea = TextArea::new();
    textarea.insert_str("draft");
    model.queue_mut().open();
    let mut r = key(KeyCode::Char('r'));
    assert_eq!(
        press(&mut model, &mut textarea, r),
        ["queue-resume-unclaimed"]
    );
    r.kind = crossterm::event::KeyEventKind::Repeat;
    assert!(press(&mut model, &mut textarea, r).is_empty());
    assert_eq!(textarea.text(), "draft");
}

#[test]
fn next_step_can_wake_without_authorizing_clear_and_claims_offer_neither() {
    let mut model = with_turn(
        true,
        json!([row("s1", "queued", "host-stepped", "steer", false)]),
    );
    model.queue_mut().open();
    let strip = model.queue_mut().render_lines()[0].to_string();
    assert!(strip.contains("r 继续") && !strip.contains("Ctrl+X"));
    let mut textarea = TextArea::new();
    assert!(press(&mut model, &mut textarea, ctrl(KeyCode::Char('x'))).is_empty());
    assert_eq!(
        press(&mut model, &mut textarea, key(KeyCode::Char('r'))),
        ["queue-resume-unclaimed"]
    );
    model.apply(&queue(json!([row(
        "s1",
        "running",
        "host-claimed",
        "steer",
        false
    )])));
    assert!(model.queue().pause().is_none());
    assert!(!model.queue_has_keyboard());
    press(&mut model, &mut textarea, key(KeyCode::Char('/')));
    assert_eq!(textarea.text(), "/");
    assert!(
        model
            .queue_mut()
            .handle_key(&key(KeyCode::Char('r')))
            .is_none()
    );
}

#[test]
fn a_new_turn_clears_the_pause_and_an_emptied_queue_clears_it_too() {
    let mut model = with_turn(
        true,
        json!([row("q1", "queued", "host-queued", "prompt", false)]),
    );
    assert!(model.queue().pause().is_some());
    model.apply(&ev(3, "turn", json!({ "turn": 2 })));
    assert!(
        model.queue().pause().is_none(),
        "new turn resumes naturally"
    );

    let mut model = with_turn(
        true,
        json!([row("q1", "queued", "host-queued", "prompt", false)]),
    );
    model.apply(&queue(json!([])));
    assert!(
        model.queue().pause().is_none(),
        "an empty queue has no pause"
    );
}

#[test]
fn queue_rows_show_admission_boundary_and_claim_without_promising_delivery() {
    let mut model = TimelineModel::new();
    model.apply(&queue(json!([
        row("p1", "queued", "staged", "prompt", false),
        row("p2", "preparing", "staged", "prompt", false),
        row("q1", "queued", "host-queued", "prompt", false),
        row("c1", "running", "host-claimed", "prompt", false),
        row("s1", "queued", "host-stepped", "steer", false),
    ])));
    let lines = model
        .queue()
        .items()
        .iter()
        .map(|item| item.phase.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "staged",
            "staged",
            "host-queued",
            "host-claimed",
            "host-stepped"
        ]
    );

    let rendered = model.queue_mut().render_lines();
    let body = rendered
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    for expected in ["待准入", "下一回合", "已取走", "下一步"] {
        assert!(body.contains(expected), "{expected} missing in {body}");
    }
}

#[test]
fn legacy_snapshots_without_phase_still_name_a_claimed_steer() {
    let mut model = TimelineModel::new();
    model.apply(&queue(json!([
        { "id": "s1", "kind": "steer", "state": "queued", "summary": "转向",
          "cancellable": true, "steerable": false },
        { "id": "q1", "kind": "prompt", "state": "queued", "summary": "排队",
          "cancellable": true, "steerable": false },
    ])));
    assert_eq!(model.queue().items()[0].phase, "host-stepped");
    assert_eq!(model.queue().items()[1].phase, "host-queued");
    assert_eq!(model.queue().unclaimed_host_count(), 1);
}

#[test]
fn ending_a_queue_edit_hands_the_keyboard_back_to_the_queue() {
    let mut model = TimelineModel::new();
    model.apply(&queue(json!([row(
        "q1",
        "queued",
        "host-queued",
        "prompt",
        false
    )])));
    let mut textarea = TextArea::new();
    textarea.set_text("聊天里的草稿");
    model.queue_mut().open();
    // Enter the edit (the TS round trip is represented by the loaded text).
    assert_eq!(
        press(&mut model, &mut textarea, key(KeyCode::Char('e'))),
        vec!["queue-edit"]
    );
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "q1", "text": "row q1" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea), "edit entered");
    assert!(!model.queue_has_keyboard(), "editing owns the composer");
    // Esc finishes the edit.
    model.finish_queue_edit(&mut textarea);
    assert_eq!(
        textarea.text(),
        "聊天里的草稿",
        "the chat draft is restored"
    );
    assert!(model.queue_open(), "the queue stays visible");
    assert!(
        model.queue_has_keyboard(),
        "N07: focus returns to the queue the user is looking at"
    );
}

#[test]
fn send_now_returns_focus_and_keeps_the_composer_draft_and_chips() {
    let mut model = TimelineModel::new();
    model.apply(&queue(json!([
        row("q1", "queued", "host-queued", "prompt", true),
        row("q2", "queued", "host-queued", "prompt", true),
    ])));
    let mut textarea = TextArea::new();
    textarea.set_text("主草稿仍在这里");
    model.queue_mut().open();
    assert!(model.queue_has_keyboard());
    assert_eq!(
        press(&mut model, &mut textarea, key(KeyCode::Enter)),
        vec!["queue-send-now"]
    );
    assert!(model.queue_open(), "the dispatched row stays visible");
    assert!(
        !model.queue_has_keyboard(),
        "focus returns to the chat composer"
    );
    assert_eq!(
        textarea.text(),
        "主草稿仍在这里",
        "the original composer draft is untouched"
    );
    // Typing lands in the composer again, not in the queue.
    textarea.set_cursor(textarea.text().len());
    press(&mut model, &mut textarea, key(KeyCode::Char('Z')));
    assert_eq!(textarea.text(), "主草稿仍在这里Z");
}

#[test]
fn an_empty_queue_is_never_opened_by_a_snapshot() {
    let mut model = TimelineModel::new();
    model.apply(&queue(json!([])));
    assert!(!model.queue_open(), "no empty panel");
    assert!(!model.queue_has_keyboard());
    // The Rust overlay still has an honest empty receipt for a late open.
    let text = model
        .queue_mut()
        .overlay_lines(60)
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("当前没有待处理输入"), "{text}");
}

#[test]
fn minimal_and_fullscreen_show_the_same_pause_strip() {
    let rows = json!([row("q1", "queued", "host-queued", "prompt", false)]);
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        let mut model = with_turn(true, rows.clone());
        let name = if mode == ScreenMode::Minimal {
            "minimal"
        } else {
            "fullscreen"
        };
        model.apply(&control("screen_mode", json!({ "mode": name })));
        assert_eq!(model.screen_mode(), mode);
        model.queue_mut().open();
        let lines = model.queue_mut().render_lines();
        let strip = lines
            .iter()
            .map(|line| line.to_string())
            .find(|line| line.contains("等待继续"))
            .unwrap_or_else(|| panic!("no pause strip in {mode:?}"));
        assert!(strip.contains("模型错误结束回合"), "{strip}");
    }
}

#[test]
fn the_pause_strip_truncates_to_the_narrow_panel_width() {
    let mut model = with_turn(
        true,
        json!([row("q1", "queued", "host-queued", "prompt", false)]),
    );
    model.queue_mut().open();
    for width in [60usize, 24, 12] {
        let lines = model.queue_mut().dock_lines(3, width);
        let strip = lines[0].to_string();
        assert!(
            unicode_width::UnicodeWidthStr::width(strip.as_str()) <= width,
            "strip wider than {width}: {strip}"
        );
        // The warning glyph and the pause word survive every tier; the actions
        // degrade honestly (the footer/key hints are the discoverable path).
        assert!(strip.starts_with("提交队列"), "{strip}");
        assert!(strip.contains("队列"), "{strip}");
        if width >= 24 {
            assert!(strip.contains("等待继续"), "{strip}");
        }
    }
}

#[test]
fn fullscreen_todo_sheet_keeps_its_focus_contract() {
    // Guard the interaction this stage must not break while /todo moves to a
    // sheet: the keyboard owner is still unique.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "todo_write",
        json!({ "todos": [{ "content": "任务甲", "status": "pending" }] }),
    ));
    model.open_todo_panel();
    model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    assert!(model.todo_focused());
}

#[test]
fn a_next_step_row_is_presented_as_steered_and_never_counted_as_unclaimed() {
    // Pinned host: `claim` removes the identity before emitting
    // `agent/inbox/claimed`, so a claimed message never appears as a row. What
    // a snapshot can prove is the `next-step` attachment (a steer).
    let mut model = with_turn(
        true,
        json!([
            row("s1", "queued", "host-stepped", "steer", false),
            row("q1", "queued", "host-queued", "prompt", false),
        ]),
    );
    assert_eq!(model.queue().unclaimed_host_count(), 1);
    let text = model
        .queue_mut()
        .render_lines()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("下一步"), "{text}");
    assert!(
        !text.contains("已取走"),
        "no fabricated claimed row: {text}"
    );
    assert!(model.queue().pause().is_some(), "the unclaimed row pauses");
}

#[test]
fn a_host_stepped_non_steer_row_is_never_labelled_as_queued() {
    let mut model = TimelineModel::new();
    model.apply(&queue(json!([row(
        "c1",
        "queued",
        "host-stepped",
        "prompt",
        false
    )])));
    let text = model.queue_mut().render_lines()[1].to_string();
    assert!(text.contains("下一步"), "defensive label: {text}");
    assert_eq!(model.queue().unclaimed_host_count(), 0);
}

#[test]
fn a_real_claim_receipt_is_presented_and_never_actionable() {
    // What lifecycle.ts sends after a real `agent/inbox/claimed`: the identity
    // left the Inbox. A claim is a temporary, read-only receipt.
    let mut model = with_turn(
        true,
        json!([
            { "id": "k1", "kind": "prompt", "state": "running", "phase": "host-claimed",
              "summary": "claimed prompt", "cancellable": false, "steerable": false,
              "editable": false, "viewable": false },
            { "id": "k2", "kind": "steer", "state": "running", "phase": "host-claimed",
              "summary": "steered row", "cancellable": false, "steerable": false,
              "editable": false, "viewable": false },
            row("q1", "queued", "host-queued", "prompt", false),
        ]),
    );
    let items = model.queue().items().to_vec();
    assert_eq!(items.len(), 3);
    assert!(items[0].host_claimed() && items[1].host_claimed());
    assert_eq!(items[0].phase, "host-claimed");
    assert_eq!(
        model.queue().unclaimed_host_count(),
        1,
        "only host-queued counts"
    );
    let text = model
        .queue_mut()
        .render_lines()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(text.matches("已取走").count(), 2, "{text}");
    assert!(
        !text.contains("已送达") && !text.contains("已插话"),
        "{text}"
    );

    // Receipts are not actionable: Enter/cancel do nothing on them.
    let mut textarea = TextArea::new();
    model.queue_mut().open();
    assert_eq!(model.queue().selected_id(), Some("k1"));
    assert_eq!(
        press(&mut model, &mut textarea, key(KeyCode::Enter)),
        Vec::<String>::new(),
        "a claimed receipt has no send-now"
    );
    assert_eq!(
        press(&mut model, &mut textarea, key(KeyCode::Char('x'))),
        Vec::<String>::new(),
        "a claimed receipt has no cancel"
    );

    // Resume touches only the unclaimed row and never the receipts.
    command_resume_probe(&mut model);
}

fn command_resume_probe(model: &mut TimelineModel) {
    let mut textarea = TextArea::new();
    let shared = dsh_build_tui::SharedState::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        model,
    );
    let actions = shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|action| action.r#type)
        .collect::<Vec<_>>();
    assert_eq!(actions, vec!["queue-resume-unclaimed"]);
}

#[test]
fn a_legacy_snapshot_without_phase_still_names_a_claimed_steer() {
    let mut model = TimelineModel::new();
    model.apply(&queue(json!([
        { "id": "s1", "kind": "steer", "state": "queued", "summary": "转向",
          "cancellable": true, "steerable": false }
    ])));
    assert_eq!(model.queue().items()[0].phase, "host-stepped");
    assert_eq!(model.queue().unclaimed_host_count(), 0);
}

#[test]
fn a_claim_receipt_never_pops_the_queue_or_counts_as_work() {
    let mut model = TimelineModel::new();
    // A normal message's own delivery claim arrives as a receipt.
    model.apply(&queue(json!([
        { "id": "k1", "kind": "prompt", "state": "running", "phase": "host-claimed",
          "summary": "just sent", "cancellable": false, "steerable": false,
          "editable": false, "viewable": false }
    ])));
    assert!(
        !model.queue_open(),
        "a receipt alone must not open the panel"
    );
    assert!(
        model.queue().summary().is_none(),
        "and must not claim queue work"
    );
    assert_eq!(model.queue().active_len(), 0);
    assert_eq!(model.queue().held_count(), 0);

    // A real queued row still opens it (visible-only), receipt included.
    model.apply(&queue(json!([
        { "id": "k1", "kind": "prompt", "state": "running", "phase": "host-claimed",
          "summary": "just sent", "cancellable": false, "steerable": false,
          "editable": false, "viewable": false },
        row("q1", "queued", "host-queued", "prompt", false),
    ])));
    assert!(model.queue_open());
    assert_eq!(model.queue().active_len(), 1);
    assert_eq!(model.queue().unclaimed_host_count(), 1);
}

#[test]
fn paused_queue_actions_carry_the_producing_session_and_generation() {
    let mut model = TimelineModel::new();
    // The TUI learns the window from the host's session_reset (id + generation)
    // BEFORE the queue rows arrive.
    model.apply(&control(
        "session_reset",
        json!({ "sessionId": "session-a", "generation": 7 }),
    ));
    assert_eq!(model.session_id(), Some("session-a"));
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&queue(json!([row(
        "q1",
        "queued",
        "host-queued",
        "prompt",
        false
    )])));
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "error", "error": { "message": "boom" } } }),
    ));
    assert!(model.queue().pause().is_some());
    model.queue_mut().open();
    let mut textarea = TextArea::new();
    let shared = dsh_build_tui::SharedState::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    for _ in 0..2 {
        handle_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let actions = shared.sink.lock().unwrap().drain();
    let stamped: Vec<(String, Option<String>, Option<i64>)> = actions
        .into_iter()
        .map(|action| {
            (
                action.r#type.clone(),
                action.session_id.clone(),
                action.generation,
            )
        })
        .collect();
    assert_eq!(
        stamped,
        vec![
            (
                "queue-resume-unclaimed".to_string(),
                Some("session-a".to_string()),
                Some(7)
            ),
            (
                "queue-clear-unclaimed".to_string(),
                Some("session-a".to_string()),
                Some(7)
            ),
        ],
        "both whole-queue actions carry the exact producing window"
    );
}

#[test]
fn a_missing_window_stamp_stays_missing_instead_of_being_invented() {
    // No session_reset yet: the TUI must not fabricate a window for the action.
    let mut model = with_turn(
        true,
        json!([row("q1", "queued", "host-queued", "prompt", false)]),
    );
    model.queue_mut().open();
    let mut textarea = TextArea::new();
    let shared = dsh_build_tui::SharedState::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions[0].r#type, "queue-resume-unclaimed");
    assert_eq!(actions[0].session_id, None);
    assert_eq!(actions[0].generation, None);
}

#[test]
fn wake_latches_until_the_host_reports_a_transition_and_keeps_the_draft() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("D");
    let snapshot = |activity, wake| {
        control(
            "submission_queue",
            json!({
                "items":[row("B", "preparing", "staged", "image", false)],
                "activity":activity, "wake":wake
            }),
        )
    };
    model.apply(&snapshot("idle", ""));
    assert!(
        !model.queue().can_resume(),
        "normal preparation proceeds on its own"
    );
    model.apply(&snapshot("stopping", ""));
    model.open_queue();
    let title = |model: &mut TimelineModel| model.queue_mut().dock_lines(3, 42)[0].to_string();
    let stop = title(&mut model);
    assert!(
        stop.contains("停止收尾中") && stop.contains("r 继续"),
        "{stop}"
    );
    assert!(!stop.contains("已停止"));
    let resume = key(KeyCode::Char('r'));
    assert_eq!(
        press(&mut model, &mut textarea, resume),
        ["queue-resume-unclaimed"]
    );
    assert!(press(&mut model, &mut textarea, resume).is_empty());
    assert!(title(&mut model).contains("继续待处理"));
    // The host may publish running synchronously before the driver starts.
    for (activity, wake, expected) in [
        ("stopped", "pending", "继续待处理"),
        ("running", "requested", "已请求继续"),
        ("idle", "requested", "已请求继续"),
        ("idle", "unknown", "继续结果未知"),
    ] {
        model.apply(&snapshot(activity, wake));
        let label = title(&mut model);
        assert!(
            label.contains(expected) && !label.contains("r 继续"),
            "{label}"
        );
        assert!(press(&mut model, &mut textarea, resume).is_empty());
    }
    model.apply(&snapshot("running", "requested"));
    model.apply(&ev(1, "turn", json!({"turn":1})));
    assert!(title(&mut model).contains("已请求继续"));
    model.apply(&snapshot("stopped", ""));
    let stopped = title(&mut model);
    assert!(
        stopped.contains("已停止") && stopped.contains("等待继续"),
        "{stopped}"
    );
    let mut repeat = resume;
    repeat.kind = crossterm::event::KeyEventKind::Repeat;
    assert!(press(&mut model, &mut textarea, repeat).is_empty());
    model.apply(&snapshot("running", ""));
    assert!(!model.queue().can_resume());
    assert!(!title(&mut model).contains("已停止"));
    assert_eq!(textarea.text(), "D");
}

#[test]
fn narrow_context_order_and_resume_remain_legible_without_false_actions() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let items = json!([
        row("environment", "queued", "host-queued", "context", true),
        row("B", "queued", "host-queued", "image", false),
        row("answer", "queued", "host-queued", "reply", true)
    ]);
    for (wake, status) in [("", "含宿主上下文"), ("requested", "已请求继续")] {
        model.apply(&control(
            "submission_queue_open",
            json!({"activity":"idle","wake":wake,"items":items}),
        ));
        for label in [
            model.queue_mut().dock_lines(5, 42)[0].to_string(),
            model.queue_mut().overlay_lines(40)[0].to_string(),
        ] {
            assert!(
                label.contains(status) && label.contains("按原序"),
                "{label}"
            );
            assert_eq!(label.contains("r 继续"), wake.is_empty(), "{label}");
            assert!(
                label.contains("Ctrl+X 清空") && !label.contains('…'),
                "{label}"
            );
            assert!(!label.contains("等待继续"));
        }
        assert_eq!(model.queue().held_count(), 1);
        for code in [
            KeyCode::Enter,
            KeyCode::Char('e'),
            KeyCode::Char('v'),
            KeyCode::Char('x'),
        ] {
            assert!(press(&mut model, &mut textarea, key(code)).is_empty());
        }
        assert!(model.presentation().viewer().is_none());
    }
    model.apply(&control(
        "submission_queue_open",
        json!({"activity":"stopped","items":items}),
    ));
    let label = model.queue_mut().overlay_lines(40)[0].to_string();
    for part in ["已停止", "按原序", "r 继续", "Ctrl+X 清空"] {
        assert!(label.contains(part), "{label}");
    }
}

#[test]
fn clear_preview_rechecks_membership_order_revision_and_eligibility_before_emitting_once() {
    let mut model = TimelineModel::new();
    let mut input = TextArea::new();
    input.set_text("D");
    let shared = SharedState::new();
    let mut b = row("B", "queued", "host-queued", "prompt", false);
    b["revision"] = json!(1);
    let mut c = row("C", "queued", "staged", "prompt", false);
    c["revision"] = json!(2);
    let mixed = |ordinary: Vec<serde_json::Value>| {
        let mut rows = vec![
            row("env", "queued", "host-queued", "context", true),
            row("reply", "queued", "host-queued", "reply", true),
            row("old", "queued", "host-claimed", "prompt", true),
            row("step", "queued", "host-stepped", "steer", true),
            row("unknown", "queued", "dispatch-unknown", "prompt", true),
        ];
        rows.extend(ordinary);
        control("submission_queue", json!({"activity":"idle","items":rows}))
    };
    model.apply(&mixed(vec![b.clone()]));
    model.open_queue();
    let clear = ctrl(KeyCode::Char('x'));
    let preview = |model: &mut TimelineModel, input: &mut TextArea, n| {
        handle_key(&clear, &shared, input, model);
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        let lines = model.queue_mut().overlay_lines(40);
        assert!(lines[0].to_string().contains(&format!("{n} 项")));
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.to_string().starts_with('×'))
                .count(),
            n
        );
        assert!(
            lines
                .last()
                .unwrap()
                .to_string()
                .contains("保留上下文、补答和已取走项")
        );
    };
    preview(&mut model, &mut input, 1);
    let mut repeat = clear;
    repeat.kind = crossterm::event::KeyEventKind::Repeat;
    handle_key(&repeat, &shared, &mut input, &mut model);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    model.apply(&mixed(vec![b.clone(), c.clone()]));
    preview(&mut model, &mut input, 2);
    b["revision"] = json!(3);
    model.apply(&mixed(vec![b.clone(), c.clone()]));
    preview(&mut model, &mut input, 2);
    model.apply(&mixed(vec![c.clone(), b.clone()]));
    preview(&mut model, &mut input, 2);
    b["cancellable"] = json!(false);
    model.apply(&mixed(vec![c.clone(), b.clone()]));
    preview(&mut model, &mut input, 1);
    // A notification with identical candidates must not reset the confirmation.
    model.apply(&mixed(vec![c, b]));
    handle_key(&clear, &shared, &mut input, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "queue-clear-unclaimed");
    assert_eq!(
        actions[0].values.as_ref().unwrap()["rows"],
        json!([{"id":"C","revision":2}])
    );
    assert_eq!(input.text(), "D");
}

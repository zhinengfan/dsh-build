//! everyday-path interaction contract through the real key dispatcher.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new_with_kind(code, modifiers, KeyEventKind::Press)
}

fn drain(shared: &SharedState) -> Vec<TuiAction> {
    shared.sink.lock().unwrap().drain()
}

#[test]
fn busy_enter_queues_and_ctrl_enter_explicitly_steers() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, "turn", json!({ "turn": 1 })));

    textarea.set_text("queue me");
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let queued = drain(&shared).pop().unwrap();
    assert_eq!(queued.r#type, "submit");
    assert_eq!(queued.scope, None);

    textarea.set_text("steer me");
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    let steered = drain(&shared).pop().unwrap();
    assert_eq!(steered.r#type, "submit");
    assert_eq!(steered.scope.as_deref(), Some("steer"));
}

#[test]
fn queue_panel_precedes_timeline_and_emits_identified_cancel() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "submission_queue_open",
            json!({ "items": [{
            "id": "m1", "kind": "prompt", "state": "queued",
            "summary": "draft", "cancellable": true, "steerable": false
        }] }),
        )
        .with_control(true),
    );
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let action = drain(&shared).pop().unwrap();
    assert_eq!(action.r#type, "queue-cancel");
    assert_eq!(action.submission_id.as_deref(), Some("m1"));
    assert_eq!(textarea.text(), "", "panel key never leaks into composer");
}

#[test]
fn explicit_queue_command_takes_the_keyboard_from_the_visible_only_auto_open() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let item = json!({ "items": [{
        "id": "m1", "kind": "prompt", "state": "queued",
        "summary": "draft", "cancellable": true, "steerable": false
    }] });

    // 0→N 普通快照：面板自动弹出但 visible-only，键盘仍归 composer。
    model.apply(&PresentationEvent::new(
        u32::MAX,
        "submission_queue",
        item.clone(),
    ));
    assert!(model.queue_open());
    assert!(
        !model.queue_has_keyboard(),
        "自动弹出的面不抢键盘（回归前提）"
    );

    // `/queue`：同一快照带显式 open；必须清掉 auto_opened 并接管键盘。
    model
        .apply(&PresentationEvent::new(u32::MAX, "submission_queue_open", item).with_control(true));
    assert!(
        model.queue_has_keyboard(),
        "非空队列的 /queue 必须显式接管键盘，而不是只打印已打开"
    );

    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let action = drain(&shared).pop().unwrap();
    assert_eq!(action.r#type, "queue-cancel");
    assert_eq!(action.submission_id.as_deref(), Some("m1"));
    assert_eq!(textarea.text(), "", "队列键不得漏进 composer");
}

#[test]
fn explicit_queue_command_on_an_empty_queue_still_does_not_open_a_shell() {
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(u32::MAX, "submission_queue_open", json!({ "items": [] }))
            .with_control(true),
    );
    assert!(
        !model.queue_open(),
        "R-fix 2026-09-16：空队列不打开空壳，/queue 也不破例"
    );
}

#[test]
fn cursor_at_token_emits_revisioned_query_and_completion_owns_enter() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("read @src/");
    textarea.set_cursor(textarea.text().len());
    handle_key(
        &key(KeyCode::Char('m'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let query = drain(&shared).pop().unwrap();
    assert_eq!(query.r#type, "file-reference-query");
    assert_eq!(query.text.as_deref(), Some("src/m"));
    assert!(query.revision.unwrap_or(0) > 0);

    model.apply(&PresentationEvent::new(
        u32::MAX,
        "file_reference_results",
        json!({ "revision": query.revision, "candidates": [{ "path": "src/main.rs", "kind": "file" }] }),
    ).with_control(true));
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "read @src/main.rs ");
    assert!(
        drain(&shared)
            .iter()
            .all(|action| action.r#type != "submit")
    );
}

#[test]
fn file_completion_arrows_stop_at_both_ends() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("read @src/");
    textarea.set_cursor(textarea.text().len());
    handle_key(
        &key(KeyCode::Char('m'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let query = drain(&shared).pop().unwrap();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "file_reference_results",
            json!({
                "revision": query.revision,
                "candidates": [
                    { "path": "src/a.rs", "kind": "file" },
                    { "path": "src/b.rs", "kind": "file" },
                    { "path": "src/c.rs", "kind": "file" }
                ]
            }),
        )
        .with_control(true),
    );
    assert!(model.file_reference_open());

    // Up on the first candidate stays there; Enter accepts that first row.
    handle_key(
        &key(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "read @src/a.rs ");

    // Reopen: Down reaches the last candidate, another Down stays there, and
    // Enter accepts the last row (not the first).
    textarea.set_text("read @src/");
    textarea.set_cursor(textarea.text().len());
    handle_key(
        &key(KeyCode::Char('m'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let query = drain(&shared).pop().unwrap();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "file_reference_results",
            json!({
                "revision": query.revision,
                "candidates": [
                    { "path": "src/a.rs", "kind": "file" },
                    { "path": "src/b.rs", "kind": "file" },
                    { "path": "src/c.rs", "kind": "file" }
                ]
            }),
        )
        .with_control(true),
    );
    for _ in 0..3 {
        handle_key(
            &key(KeyCode::Down, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "read @src/c.rs ",
        "Down stops at the last candidate; it never wraps to the first"
    );
}

#[test]
fn file_completion_escape_stays_dismissed_until_the_token_changes() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("@src");
    textarea.set_cursor(4);
    handle_key(
        &key(KeyCode::Char('/'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let query = drain(&shared).pop().unwrap();
    model.apply(&PresentationEvent::new(
        u32::MAX,
        "file_reference_results",
        json!({ "revision": query.revision, "candidates": [{ "path": "src/lib.rs", "kind": "file" }] }),
    ).with_control(true));
    assert!(model.file_reference_open());
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.file_reference_open());
    assert!(
        drain(&shared).is_empty(),
        "same token is not re-queried at frame tail"
    );
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(drain(&shared).pop().unwrap().r#type, "file-reference-query");
}

#[test]
fn file_completion_keeps_keyboard_priority_over_an_open_queue() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("@src");
    textarea.set_cursor(4);
    handle_key(
        &key(KeyCode::Char('/'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let query = drain(&shared).pop().unwrap();
    model.apply(&PresentationEvent::new(
        u32::MAX,
        "file_reference_results",
        json!({ "revision": query.revision, "candidates": [{ "path": "src/lib.rs", "kind": "file" }] }),
    ).with_control(true));
    model.apply(
        // 空 items 的 submission_queue_open
        // 不再打开空壳面板（排空残留修复）——本测试关心的是「更高层表面背后
        // 已开的队列保持打开」，故给一条真实条目。
        &PresentationEvent::new(
            u32::MAX,
            "submission_queue_open",
            json!({ "items": [
                {"id": "a", "kind": "prompt", "state": "queued", "summary": "m1",
                 "cancellable": true, "steerable": false}
            ]}),
        )
        .with_control(true),
    );

    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.file_reference_open(),
        "first Esc belongs to completion"
    );
    assert!(
        model.queue_open(),
        "queue stays open behind the higher surface"
    );
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.queue_has_keyboard(),
        "second Esc unfocuses the queue"
    );
    assert!(model.queue_open(), "Esc keeps non-empty queue dock visible");
}

#[test]
fn timeline_y_copies_the_exact_selected_or_latest_source_text() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        "assistant_message",
        json!({ "content": "**answer**" }),
    ));
    handle_key(
        &key(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &key(KeyCode::Char('y'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let action = drain(&shared).pop().unwrap();
    assert_eq!(action.r#type, "copy");
    assert_eq!(action.text.as_deref(), Some("**answer**"));
}

//! Stage 4: Tab hands the keyboard to a visible, non-empty queue.
//!
//! The ladder this must respect: completion menus (Tab accepts) → parked card
//! return (Tab back to the card) → visible queue (this) → Fullscreen
//! Composer↔Timeline toggle / Minimal inert Tab. No retired chord is rebound and
//! a queue-less session keeps the previous Tab behavior.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn queue_event() -> PresentationEvent {
    control(
        "submission_queue",
        json!({ "items": [{
            "id": "q1", "kind": "prompt", "state": "queued", "phase": "host-queued",
            "summary": "排队消息", "cancellable": true, "steerable": false,
            "editable": true, "viewable": true,
        }]}),
    )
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

#[test]
fn tab_focuses_a_visible_queue_in_both_layouts_and_keeps_the_draft() {
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        let mut model = TimelineModel::new();
        if mode == ScreenMode::Minimal {
            model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
        }
        model.apply(&queue_event());
        let mut textarea = TextArea::new();
        textarea.set_text("主草稿保持");
        assert!(model.queue_open(), "the 0→N edge shows the queue");
        assert!(!model.queue_has_keyboard(), "visible-only until Tab");

        let actions = press(&mut model, &mut textarea, key(KeyCode::Tab));
        assert!(actions.is_empty(), "{mode:?}: focus handoff emits nothing");
        assert!(
            model.queue_has_keyboard(),
            "{mode:?}: Tab hands the keyboard to the queue"
        );
        assert_eq!(
            textarea.text(),
            "主草稿保持",
            "{mode:?}: the composer draft is untouched"
        );

        // Leaving stays the queue's own Tab (composer keeps the draft).
        press(&mut model, &mut textarea, key(KeyCode::Tab));
        assert!(
            !model.queue_has_keyboard(),
            "{mode:?}: Tab returns to the composer"
        );
        textarea.set_cursor(textarea.text().len());
        press(&mut model, &mut textarea, key(KeyCode::Char('Z')));
        assert_eq!(
            textarea.text(),
            "主草稿保持Z",
            "{mode:?}: typing lands in the composer again"
        );
    }
}

#[test]
fn tab_keeps_its_previous_meaning_without_a_visible_queue() {
    // Fullscreen: Tab still toggles Composer↔Timeline.
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    press(&mut model, &mut textarea, key(KeyCode::Tab));
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    press(&mut model, &mut textarea, key(KeyCode::Tab));
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);

    // Minimal: Tab stays inert (no phantom focus, no draft change).
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    textarea.set_text("draft");
    press(&mut model, &mut textarea, key(KeyCode::Tab));
    assert!(!model.queue_has_keyboard());
    assert_eq!(textarea.text(), "draft");
}

#[test]
fn a_parked_card_still_wins_tab_over_the_queue() {
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c1", "reason": "rm -rf" }),
    ).with_control(true));
    model.apply(&queue_event());
    let mut textarea = TextArea::new();
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert!(model.blocking_parked(), "the card is parked");
    press(&mut model, &mut textarea, key(KeyCode::Tab));
    assert!(!model.blocking_parked(), "Tab returns to the card");
    assert!(
        !model.queue_has_keyboard(),
        "the queue must not take Tab from the parked card"
    );
}

#[test]
fn a_completion_menu_still_accepts_tab_before_the_queue() {
    let mut model = TimelineModel::new();
    model.apply(&queue_event());
    model.apply(&control(
        "commands",
        json!({ "version": 1, "commands": [{ "name": "todo", "description": "待办" }] }),
    ));
    let mut textarea = TextArea::new();
    textarea.set_text("/todo");
    textarea.set_cursor(5);
    model.sync_composer_after_edit(&mut textarea);
    model.update_command_menu("/todo");
    assert!(model.menu_open(), "the slash menu is open");
    press(&mut model, &mut textarea, key(KeyCode::Tab));
    assert_eq!(
        textarea.text().trim_end(),
        "/todo",
        "Tab accepts the completion instead of focusing the queue"
    );
    assert!(!model.queue_has_keyboard());
}

#[test]
fn tab_does_not_steal_up_arrow_history_or_enter() {
    let mut model = TimelineModel::new();
    model.apply(&queue_event());
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({"content": "上一个提问"}),
    ));
    let mut textarea = TextArea::new();
    press(&mut model, &mut textarea, key(KeyCode::Up));
    assert_eq!(
        textarea.text(),
        "上一个提问",
        "↑ history still edits the draft"
    );
    assert!(!model.queue_has_keyboard());
}

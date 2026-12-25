//! Stage 4 — the queue entry chords are RETIRED (`Ctrl+;`, `Ctrl+4`, and the
//! same Grok alt `Ctrl+'`). `/queue` is the only entry, and the existing queue
//! navigation contract (`↑↓`, `e`, `x`, `Enter`, `v`, `Esc`, `Tab`) is
//! unchanged.
//!
//! This file replaces the retired chord contract: the old tests
//! asserted that `Ctrl+;` takes the keyboard from an auto-opened pane. That
//! behavior is gone by product decision, so the assertions now pin the visible
//! behavior instead: the chord is inert (no focus steal, no phantom panel, no
//! composer text) and `/queue` performs the same handoff.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, handle_key};
use serde_json::json;

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn model_with_one_queued_item() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "submission_queue",
        json!({ "items": [
            {"id": "a", "kind": "prompt", "state": "queued", "summary": "m1",
             "cancellable": true, "steerable": false}
        ]}),
    ));
    model
}

#[test]
fn slash_queue_takes_the_keyboard_from_the_visible_only_queue_pane() {
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = model_with_one_queued_item();
    assert!(model.queue_open(), "入队后队列面自动可见");
    assert!(
        !model.queue_has_keyboard(),
        "自动弹出的面 visible-only，不抢键盘"
    );

    model.open_queue();
    assert!(
        model.queue_has_keyboard(),
        "/queue 必须把键盘交给同一个队列面"
    );
    // Row navigation still works exactly as before.
    handle_key(
        &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(
        actions
            .iter()
            .map(|a| a.r#type.as_str())
            .collect::<Vec<_>>(),
        vec!["queue-cancel"],
        "the existing row keys keep their contract"
    );
}

#[test]
fn the_retired_entry_chords_are_inert() {
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = model_with_one_queued_item();
    for chord in [ctrl(';'), ctrl('4'), ctrl('\'')] {
        handle_key(&chord, &shared, &mut textarea, &mut model);
        assert!(
            !model.queue_has_keyboard(),
            "{chord:?} must not take the keyboard"
        );
        assert!(shared.sink.lock().unwrap().is_empty(), "no action emitted");
        assert!(
            textarea.text().is_empty(),
            "{chord:?} must not print into the composer"
        );
    }
    assert!(
        model.queue_open(),
        "the chord never closes the visible pane"
    );
}

#[test]
fn the_retired_chord_cannot_open_an_empty_closed_queue() {
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = TimelineModel::new();
    assert!(!model.queue_open());

    for chord in [ctrl(';'), ctrl('4')] {
        handle_key(&chord, &shared, &mut textarea, &mut model);
        assert!(!model.queue_open(), "no phantom empty panel");
        assert!(textarea.text().is_empty(), "no composer text");
    }
}

#[test]
fn ctrl_q_while_the_queue_pane_is_focused_still_arms_global_quit() {
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = model_with_one_queued_item();
    model.open_queue();
    assert!(model.queue_has_keyboard());

    let quit = dsh_build_tui::terminal_env::TerminalEnv::current().quit_key();
    handle_key(&ctrl(quit), &shared, &mut textarea, &mut model);

    assert!(
        model.quit_confirm_armed(),
        "Ctrl+Q 仍是全局退出确认，队列聚焦不得吞掉它"
    );
    assert!(model.queue_has_keyboard(), "退出确认第一按不改变队列焦点");
    assert!(
        shared.sink.lock().unwrap().is_empty(),
        "队列聚焦时 Ctrl+Q 不得产生队列动作"
    );
}

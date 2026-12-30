//! 输入路由职责化的优先级回归。
//!
//! 这些用例只钉行为边界，不依赖路由内部实现：
//! 不可见表面闸门不能吞掉 settings 的关闭 chord；
//! - 未 park 阻塞卡压住全局开合 chord 与队列入口，且零动作不漏进 Composer；
//! - 队列行编辑期间队列入口 chord 不得抢走编辑所有权。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{TimelineModel, handle_key};

fn control(kind_name: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn settings_fixture() -> serde_json::Value {
    json!({
        "revision": 1,
        "scope": "session",
        "scopes": ["session", "project", "user"],
        "fields": [{
            "id": "thinkingCollapsed",
            "label": "VISIBLE-SETTING",
            "kind": "bool",
            "value": true
        }]
    })
}

fn queue_with_one_item() -> PresentationEvent {
    control(
        kind::SUBMISSION_QUEUE,
        json!({ "items": [{
            "id": "p1", "kind": "prompt", "state": "queued",
            "summary": "queued", "cancellable": true, "steerable": false
        }]}),
    )
}

#[test]
fn settings_close_chord_outranks_the_invisible_surface_gate() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("settings_picker", settings_fixture()));
    // 80×6 is below the visible-modal threshold, so a non-Esc key must be
    // consumed with zero effect. The close chord is the one exception.
    model.update_terminal_area(Rect::new(0, 0, 80, 6));
    assert!(model.settings_picker_open());

    handle_key(&key(KeyCode::Char(' ')), &shared, &mut textarea, &mut model);
    assert!(
        model.settings_picker_open(),
        "hidden gate keeps the surface"
    );
    assert_eq!(
        textarea.text(),
        "",
        "a consumed no-op never leaks into the draft"
    );
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "a hidden surface must not emit an action"
    );

    handle_key(&key(KeyCode::F(2)), &shared, &mut textarea, &mut model);
    assert!(
        !model.settings_picker_open(),
        "the close chord stays above the hidden gate in both screen modes"
    );
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "closing the overlay is a local, zero-action transition"
    );
}

#[test]
fn unparked_card_swallows_global_chords_and_queue_entry() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        kind::APPROVAL_REQUEST,
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-7", "reason": "rm -rf" }),
    ).with_control(true));
    // A non-empty queue stays visible/actionable; only the card's priority can
    // keep it from taking the keyboard.
    model.apply(&queue_with_one_item());
    assert!(model.card_keyboard());
    assert!(!model.queue().items().is_empty());

    // Ctrl+. is deliberately reachable from a blocking card (the help sheet
    // is a read-only escape hatch), so it opens here rather than being
    // swallowed. Esc closes it before the remaining priority checks.
    handle_key(&ctrl('.'), &shared, &mut textarea, &mut model);
    assert!(model.shortcuts_open(), "the help sheet is card-reachable");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.shortcuts_open(), "Esc closes the help sheet");
    // the card outranks the settings-open chord (danger stays uncovered).
    handle_key(&key(KeyCode::F(2)), &shared, &mut textarea, &mut model);
    assert!(
        !model.settings_picker_open(),
        "settings must not open over an unparked approval"
    );
    // Stage 4: the queue entry chord is retired, and an explicit open is still
    // outranked by the card.
    handle_key(&ctrl(';'), &shared, &mut textarea, &mut model);
    assert!(
        !model.queue_has_keyboard(),
        "the retired chord never takes the keyboard"
    );
    assert!(model.card_keyboard(), "the card remains the owner");
    assert_eq!(textarea.text(), "", "global chords never become draft text");
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "none of the swallowed chords may emit an action"
    );
}

#[test]
fn queue_chord_never_steals_a_live_queue_edit() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&queue_with_one_item());
    model.queue_mut().open();
    assert!(model.queue_has_keyboard());

    // The real edit starts when the host answers `e` with `queue_edit_load`.
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "queued row" }),
    ));
    assert!(
        model.consume_queue_edit_load(&mut textarea),
        "edit round-trip entered"
    );
    assert!(model.queue_editing().is_some(), "the row is being edited");
    let edited = textarea.text().to_string();
    shared.sink.lock().unwrap().drain();

    handle_key(&ctrl(';'), &shared, &mut textarea, &mut model);
    assert!(
        model.queue_editing().is_some(),
        "the queue chord is a no-op while a row is being edited"
    );
    assert_eq!(
        textarea.text(),
        edited,
        "the edit owns the composer; the chord adds nothing"
    );
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "the chord must not emit a queue action during editing"
    );
}

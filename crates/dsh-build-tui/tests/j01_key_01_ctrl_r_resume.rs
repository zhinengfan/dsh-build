//! Composer 焦点的 `Ctrl+R`
//! 复用**现成的** `/resume` 命令、守卫与选择器，草稿保留。
//!
//! 契约（parity--plan 记录）：
//! - 只在 composer 焦点域绑定；Timeline 焦点、模态、阻塞卡、输入锁与队列
//!   行编辑态都不被抢；
//! - 发出的就是官方 `command-submit /resume`（同一 registry handler →
//!   同一 `resumeGuardHint` → 同一 `resume_picker`），Rust 不建第二 picker；
//! - 不碰 textarea：草稿原样保留；候选收集窗口的键入按既有
//!   `takesOverInput` 握手进 picker 搜索或退回草稿；
//! - `Ctrl+X` 速查表在 composer 上下文列出该 chord，其他焦点标不可用。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction};
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode};
use dsh_build_tui::i18n::{k, tr};
use dsh_build_tui::shortcuts::{HelpFocus, ShortcutContext, ShortcutRegistry};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl_r() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)
}

fn drain(shared: &SharedState) -> Vec<TuiAction> {
    shared.sink.lock().unwrap().drain().into_iter().collect()
}

fn model_with_resume_registry() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "commands",
        json!({
            "version": 1,
            "commands": [
                { "name": "resume", "description": "resume", "takesOverInput": true },
                { "name": "copy", "description": "copy" }
            ]
        }),
    ));
    model
}

/// Queue row editing owns its Enter/Esc/Ctrl+C ladder; `Ctrl+R` must not
/// bypass that mode (the row text lives in the composer while editing).
fn queue_editing_model(textarea: &mut TextArea) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&control(
        "submission_queue",
        json!({ "items": [
            { "id": "q1", "kind": "prompt", "state": "queued",
              "summary": "queued row", "cancellable": true, "steerable": false }
        ] }),
    ));
    model.queue_mut().open();
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "q1", "text": "queued row" }),
    ));
    assert!(
        model.consume_queue_edit_load(textarea),
        "pre-condition: queue row edit entered"
    );
    assert!(model.queue_editing().is_some());
    model
}

#[test]
fn composer_ctrl_r_submits_the_existing_resume_command_and_keeps_the_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("keep this draft");
    let mut model = model_with_resume_registry();

    handle_key(&ctrl_r(), &shared, &mut textarea, &mut model);

    let actions = drain(&shared);
    assert_eq!(actions.len(), 1, "one action, no second command path");
    assert_eq!(actions[0].r#type, "command-submit");
    assert_eq!(
        actions[0].line.as_deref(),
        Some("/resume"),
        "the official /resume command is the only route"
    );
    assert_eq!(textarea.text(), "keep this draft");
    assert!(
        !model.resume_picker_open(),
        "Rust never builds a local resume picker; the host pushes it"
    );

    // The candidate gather takes seconds. Keys typed in that window are
    // buffered by the existing takesOverInput handshake — they become the
    // picker search, never the composer, and the draft is untouched.
    handle_key(&key(KeyCode::Char('a')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('b')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "keep this draft");
    assert!(drain(&shared).is_empty(), "buffered keys emit nothing");

    model.apply(&control("resume_picker", json!({ "sessions": [] })));
    assert!(model.resume_picker_open());
    assert_eq!(
        model.take_pending_picker_query(),
        Some("ab".to_string()),
        "the pre-owner burst lands in the picker search"
    );
    assert_eq!(
        textarea.text(),
        "keep this draft",
        "opening the existing picker never clears the draft"
    );
}

#[test]
fn ctrl_r_works_in_both_screen_modes_with_the_same_command_and_draft() {
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        textarea.set_text(&format!("{mode:?} draft"));
        let mut model = model_with_resume_registry();
        model.apply(&control(
            "screen_mode",
            json!({ "mode": if mode == ScreenMode::Minimal { "minimal" } else { "fullscreen" } }),
        ));
        assert_eq!(model.screen_mode(), mode);

        handle_key(&ctrl_r(), &shared, &mut textarea, &mut model);

        let actions = drain(&shared);
        assert_eq!(actions.len(), 1, "{mode:?}: one command-submit");
        assert_eq!(actions[0].r#type, "command-submit");
        assert_eq!(actions[0].line.as_deref(), Some("/resume"));
        assert_eq!(textarea.text(), format!("{mode:?} draft"));
    }
}

#[test]
fn ctrl_r_never_fires_outside_the_composer_owner() {
    // 1) Fullscreen Timeline focus: Ctrl+R must stay unbound there (Grok's
    //    scrollback Ctrl+R is a different feature and is not copied).
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("timeline draft");
    let mut model = model_with_resume_registry();
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    handle_key(&ctrl_r(), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "Timeline keeps no Ctrl+R");
    assert_eq!(textarea.text(), "timeline draft");

    // 2) An un-parked blocking card owns the keyboard; the chord must not
    //    open a picker behind it.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("card draft");
    let mut model = model_with_resume_registry();
    model.apply(&ev(
        1,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-1", "reason": "runs a command" }),
    ).with_control(true));
    assert!(model.card_keyboard());
    handle_key(&ctrl_r(), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "blocking card keeps the chord");
    assert!(model.has_pending_approval());
    assert_eq!(textarea.text(), "card draft");

    // 3) The input lock (session transition / fork window) freezes
    //    submit-class actions; Ctrl+R takes the same visible refusal path and
    //    leaves the draft alone.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("locked draft");
    let mut model = model_with_resume_registry();
    model.apply(&control(
        "input_lock",
        json!({ "requestId": "L1", "reason": "fork" }),
    ));
    assert!(model.input_lock_alive());
    handle_key(&ctrl_r(), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "input lock is never bypassed");
    assert_eq!(textarea.text(), "locked draft");
}

#[test]
fn ctrl_r_never_steals_queue_row_editing() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = queue_editing_model(&mut textarea);
    let row_text = textarea.text().to_string();

    handle_key(&ctrl_r(), &shared, &mut textarea, &mut model);

    assert!(
        drain(&shared).is_empty(),
        "queue edit keeps Ctrl+R (save/cancel ladder only)"
    );
    assert_eq!(textarea.text(), row_text, "the queue row text is untouched");
    assert!(
        model.queue_editing().is_some(),
        "Ctrl+R does not silently leave edit mode"
    );
}

#[test]
fn shortcut_sheet_names_ctrl_r_only_where_it_is_live() {
    let composer = ShortcutContext {
        focus: HelpFocus::Composer,
        ..ShortcutContext::default()
    };
    let row = ShortcutRegistry::new(composer)
        .groups()
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .find(|(keys, _, _)| *keys == "Ctrl+R")
        .expect("Ctrl+R is discoverable in the Ctrl+X sheet");
    assert!(row.2, "active in composer focus");
    assert_eq!(row.1, k::SC_INPUT_RESUME);
    assert!(
        tr(k::SC_INPUT_RESUME).contains("resume"),
        "the action names the existing command: {}",
        tr(k::SC_INPUT_RESUME)
    );

    let timeline = ShortcutContext {
        focus: HelpFocus::Timeline,
        mode: ScreenMode::Fullscreen,
        ..ShortcutContext::default()
    };
    let row = ShortcutRegistry::new(timeline)
        .groups()
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .find(|(keys, _, _)| *keys == "Ctrl+R")
        .expect("row is listed for every context (dimmed when unavailable)");
    assert!(
        !row.2,
        "Timeline focus marks the composer chord unavailable"
    );

    let minimal = ShortcutContext {
        focus: HelpFocus::Composer,
        mode: ScreenMode::Minimal,
        ..ShortcutContext::default()
    };
    let row = ShortcutRegistry::new(minimal)
        .groups()
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .find(|(keys, _, _)| *keys == "Ctrl+R")
        .expect("Ctrl+R is discoverable in Minimal too");
    assert!(row.2, "Minimal composer focus is live");
}

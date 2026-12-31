//! Branch Navigation — Rust TUI side tests:
//!
//! 1. `rewind_picker` control event opens the rewind picker overlay;
//! 2. Enter arms the confirm phase; `y`/Enter emits `rewind-apply` with
//!    the selected row's boundary;
//! 3. Esc closes without emitting (picker and confirm phase);
//! 4. Esc gesture: idle + empty composer + no modal + ≥1 completed turn +
//!    double-Esc within 800 ms emits `rewind-open` exactly once;
//! 5. mid-turn Esc grace: an idle Esc within ~1 s after a busy Esc
//!    does NOT arm rewind, even when that busy Esc did not cancel; after the
//!    grace expires the normal double-Esc gesture works;
//! 6. Picker open consumes Esc first (picker closes, no rewind-open);
//! 7. Timeline `f` on an eligible turn emits
//!    `fork-apply` with that turn's boundary seq;
//! 8. mouse: row click selects, second click on the same row arms the
//!    confirm phase; confirm-option clicks apply/cancel.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::tui::{TimelineModel, handle_key};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn drain_types(shared: &SharedState) -> Vec<(String, Option<u32>)> {
    shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|a| (a.r#type, a.boundary))
        .collect()
}

fn rewind_picker_payload(turns: serde_json::Value) -> serde_json::Value {
    json!({ "sourceSessionId": "session-src", "projectionRevision": 42, "turns": turns })
}

fn open_rewind_picker(model: &mut TimelineModel, turns: serde_json::Value) {
    model.apply(&control("rewind_picker", rewind_picker_payload(turns)));
}


#[test]
fn rewind_picker_control_event_opens_the_overlay() {
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([
            { "turn": 1, "boundary": 5, "label": "帮我写个测试" },
            { "turn": 2, "boundary": 11, "label": "再跑一遍 lint" }
        ]),
    );
    assert!(model.rewind_picker_open(), "control event opens the picker");
    let picker = model.rewind_picker().expect("picker present");
    assert_eq!(picker.row_count(), 2, "two turn rows, no whole-session row");
    assert_eq!(picker.cursor, 0, "first row starts preselected");
    assert_eq!(picker.turns[0].boundary, 5);
    assert_eq!(picker.turns[1].boundary, 11);
}

#[test]
fn rewind_picker_enter_arms_confirm_then_y_applies() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([
            { "turn": 1, "boundary": 5, "label": "t1" },
            { "turn": 2, "boundary": 11, "label": "t2" }
        ]),
    );
    let mut textarea = TextArea::new();

    // Navigate to row 1 (turn 2) and Enter → 确认相（不直接 emit）。
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "Enter only arms the confirm phase"
    );
    let picker = model.rewind_picker().expect("picker still open");
    let confirm = picker.confirm.as_ref().expect("confirm phase armed");
    assert_eq!(confirm.boundary, 11, "confirm pins the selected boundary");
    let lines = picker
        .render_lines()
        .into_iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("回退对话到「t2」"), "confirm title: {lines}");
    assert!(lines.contains("y 确认回退"), "yes option: {lines}");
    assert!(lines.contains("n 取消"), "no option: {lines}");

    // `y` = 二次确认 → rewind-apply with the pinned boundary.
    handle_key(&key(KeyCode::Char('y')), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "rewind-apply");
    assert_eq!(actions[0].boundary, Some(11));
    assert_eq!(actions[0].projection_revision, Some(42));
    assert!(!model.rewind_picker_open(), "picker closes after confirm");
}

#[test]
fn rewind_picker_confirm_phase_keyboard_contract() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 3, "boundary": 20, "label": "t3" }]),
    );
    let mut textarea = TextArea::new();

    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);

    // `n` = Grok Dismissed：关闭整个 picker，不 emit。
    handle_key(&key(KeyCode::Char('n')), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "n cancels without emitting"
    );
    assert!(!model.rewind_picker_open(), "n closes the picker");

    // Esc 先放下二次确认，再关闭列表。
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "t1" }]),
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty());
    assert!(model.rewind_picker_open());
    assert!(model.rewind_picker().unwrap().confirm.is_none());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.rewind_picker_open());

    // Enter 在 n 光标 = 取消；↑↓ 移动选项光标。
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "t1" }]),
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(
        model
            .rewind_picker()
            .unwrap()
            .confirm
            .as_ref()
            .unwrap()
            .cursor,
        1,
        "Down moves the option cursor to n"
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(!model.rewind_picker_open(), "Enter on n cancels");
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn rewind_picker_mouse_click_selects_and_double_click_confirms() {
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([
            { "turn": 1, "boundary": 5, "label": "t1" },
            { "turn": 2, "boundary": 11, "label": "t2" }
        ]),
    );

    // 单击 turn 2 行（hit id = 行索引）：仅选中（不进确认相、不 emit）。
    {
        let picker = model.rewind_picker_mut().unwrap();
        assert!(picker.handle_click(Some(1)).is_none());
    }
    {
        let picker = model.rewind_picker().unwrap();
        assert_eq!(picker.cursor, 1, "click selects row 1");
        assert!(picker.confirm.is_none(), "single click never confirms");
    }

    // 双击（同窗内第二次点击同一行）→ 确认相。
    {
        let picker = model.rewind_picker_mut().unwrap();
        assert!(picker.handle_click(Some(1)).is_none());
    }
    let confirm = model
        .rewind_picker()
        .unwrap()
        .confirm
        .clone()
        .expect("double click arms the confirm phase");
    assert_eq!(
        confirm.boundary, 11,
        "confirm pins the clicked turn's boundary"
    );

    // 确认相单击 y 选项（hit 0）= 确认 → rewind-apply。
    {
        let picker = model.rewind_picker_mut().unwrap();
        let action = picker.handle_click(Some(0)).expect("y click applies");
        assert_eq!(action.r#type, "rewind-apply");
        assert_eq!(action.boundary, Some(11));
    }
    model.close_rewind_picker();

    // 确认相单击 n 选项（hit 1）= 取消，不 emit。
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "t1" }]),
    );
    {
        let picker = model.rewind_picker_mut().unwrap();
        assert!(
            picker.handle_click(Some(0)).is_none(),
            "click on the row selects"
        );
        assert!(
            picker.handle_click(Some(0)).is_none(),
            "second click arms confirm"
        );
        assert!(picker.handle_click(Some(1)).is_none(), "n click cancels");
        assert!(picker.closed, "n closes the picker");
    }

    // 装饰行（None / 越界）零消费。
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "t1" }]),
    );
    {
        let picker = model.rewind_picker_mut().unwrap();
        assert!(picker.handle_click(None).is_none());
        assert!(picker.handle_click(Some(99)).is_none());
        assert!(picker.confirm.is_none(), "decorative rows never arm");
    }
}

#[test]
fn rewind_picker_esc_closes_without_emitting() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "t1" }]),
    );
    let mut textarea = TextArea::new();

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);

    let actions = drain_types(&shared);
    assert!(actions.is_empty(), "Esc emits nothing");
    assert!(!model.rewind_picker_open(), "picker closes on Esc");
}

#[test]
fn rewind_picker_malformed_payload_degrades_to_empty() {
    let mut model = TimelineModel::new();
    // `turns` missing — the picker opens with zero rows (degraded).
    model.apply(&control("rewind_picker", json!({ "sourceSessionId": "x" })));
    assert!(
        model.rewind_picker_open(),
        "picker opens even without turns"
    );
    assert_eq!(model.rewind_picker().unwrap().row_count(), 0);
}


/// Helper: apply enough events to have ≥1 completed turn and an idle agent.
fn setup_completed_turn(model: &mut TimelineModel) {
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
}

fn send(key: KeyEvent, shared: &SharedState, editor: &mut TextArea, model: &mut TimelineModel) {
    handle_key(&key, shared, editor, model);
}

#[test]
fn idle_escape_is_inert_with_or_without_a_completed_turn() {
    for completed in [false, true] {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        if completed {
            setup_completed_turn(&mut model);
        }
        send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
        assert!(drain_types(&shared).is_empty(), "single Esc only arms");
        send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "command-submit");
        assert_eq!(actions[0].line.as_deref(), Some("/rewind"));
    }
}

#[test]
fn explicit_rewind_command_is_sent_once_after_idle_escapes() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    setup_completed_turn(&mut model);
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    let _ = shared.sink.lock().unwrap().drain();
    model.apply(&control(
        "commands",
        json!({"commands":[{"name":"rewind","description":"Rewind","submitBare":true}]}),
    ));
    editor.set_text("/rewind");
    send(key(KeyCode::Enter), &shared, &mut editor, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "command-submit");
    assert_eq!(actions[0].line.as_deref(), Some("/rewind"));
}

#[test]
fn escape_cancels_only_once_until_settlement_and_never_rewinds_after_it() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    model.apply(&ev(1, "turn", json!({"turn":1})));
    editor.set_text("next message");
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    assert_eq!(drain_types(&shared), [("cancel".to_owned(), None)]);
    model.apply(&ev(
        2,
        "turn",
        json!({"turn":1,"reason":{"kind":"completed"}}),
    ));
    for _ in 0..2 {
        send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    }
    assert!(drain_types(&shared).is_empty());
    assert_eq!(editor.text(), "next message");
}

#[test]
fn clearing_busy_draft_does_not_stop_the_turn_or_open_rewind() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    model.apply(&ev(1, "turn", json!({"turn":1})));
    editor.set_text("my draft");
    send(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut editor,
        &mut model,
    );
    assert!(drain_types(&shared).is_empty());
    assert!(editor.text().is_empty());
    assert!(model.prompt_history().is_empty());
    assert!(model.has_draft_stash());
    assert!(model.agent_busy());
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    assert_eq!(drain_types(&shared), [("cancel".to_owned(), None)]);
}

#[test]
fn escape_after_a_cancelled_turn_is_inert_even_after_a_prior_completed_turn() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    setup_completed_turn(&mut model);
    model.apply(&ev(3, "turn", json!({"turn":2})));
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    assert_eq!(drain_types(&shared), [("cancel".to_owned(), None)]);
    model.apply(&ev(
        4,
        "turn",
        json!({"turn":2,"reason":{"kind":"cancelled"}}),
    ));
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    assert!(drain_types(&shared).is_empty());
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "command-submit");
    assert_eq!(actions[0].line.as_deref(), Some("/rewind"));
}

#[test]
fn escape_after_new_turn_can_interrupt_again_without_timer_state() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    model.apply(&ev(1, "turn", json!({"turn":1})));
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    model.apply(&ev(
        2,
        "turn",
        json!({"turn":1,"reason":{"kind":"completed"}}),
    ));
    model.apply(&ev(3, "turn", json!({"turn":2})));
    send(key(KeyCode::Esc), &shared, &mut editor, &mut model);
    assert_eq!(
        drain_types(&shared),
        [("cancel".to_owned(), None), ("cancel".to_owned(), None)]
    );
}


#[test]
fn picker_open_esc_closes_picker_not_rewind_open() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    setup_completed_turn(&mut model);
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "t1" }]),
    );
    let mut textarea = TextArea::new();

    // Esc with picker open: closes the picker, does NOT emit rewind-open.
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert!(
        actions.is_empty(),
        "Esc closes picker, no rewind-open emitted"
    );
    assert!(!model.rewind_picker_open(), "picker is closed");
}


#[test]
fn fullscreen_timeline_fork_selected_turn_emits_fork_apply() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "chat_start",
            json!({
                "sessionId": "main", "instance": "source", "generation": 1, "forkAllowed": true
            }),
        )
        .with_control(true),
    );

    // Apply a complete turn (start → body → completed end). 回合导航：
    // start 侧组头「回合 1」默认可见可选；end 侧闭合头（携带 inclusive
    // boundary seq）由折叠隐藏 —— 选中可见组头即武装 fork，boundary 仍取
    // end 头的 seq（合同不变）。
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "user_message", json!({ "content": "hi" })));
    model.apply(&ev(3, "assistant_message", json!({ "content": "hello" })));
    model.apply(&ev(
        5,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" }, "hasFinalAssistantText": true }),
    ));

    // Switch to Fullscreen mode (required for the `f` fork arm).
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    assert_eq!(
        model.screen_mode(),
        dsh_build_tui::fullscreen::ScreenMode::Fullscreen,
        "in Fullscreen mode"
    );

    // Focus the Timeline (default is Composer).
    model.fullscreen_mut().toggle_focus();
    assert_eq!(
        model.fullscreen().focus(),
        FullscreenFocus::Timeline,
        "focus toggled to Timeline"
    );

    // turn headers are hidden; select any node belonging to the completed
    // turn. The hidden end header remains the authoritative fork boundary.
    assert!(model.fullscreen_mut().jump_to_turn_number(1));
    let first_row = model
        .fullscreen_mut()
        .viewport(80, 20)
        .rows
        .iter()
        .find(|row| !row.to_string().trim().is_empty())
        .cloned()
        .unwrap();
    assert!(
        first_row.to_string().contains("hi"),
        "turn content is the visible landing row: {first_row:?}"
    );

    // Any node in the completed turn arms the fork at its END header seq.
    assert_eq!(
        model.fullscreen().fork_selected_turn(),
        Some(5),
        "selected turn content arms the fork at the completed turn's boundary"
    );

    // Real key dispatch: press `f` → sink receives fork-apply with boundary 5.
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Char('f')), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert_eq!(
        actions,
        vec![("fork-apply".into(), Some(5))],
        "f on selected completed turn emits fork-apply with boundary"
    );
}

#[test]
fn fullscreen_timeline_fork_on_open_turn_types_f() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({"sessionId":"source","forkAllowed":true}),
    ));
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));

    // Toggle focus to Timeline.
    model.fullscreen_mut().toggle_focus();

    // The open turn has no durable cut.
    assert!(
        model.fullscreen().fork_selected_turn().is_none(),
        "running turn is not forkable"
    );

    // Press `f`: no emission (guard fails, key falls through to nav arm).
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Char('f')), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert!(actions.is_empty());
    assert_eq!(textarea.text(), "f");
}

#[test]
fn fullscreen_composer_focus_f_key_does_not_emit_fork_apply() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    // Apply a completed turn.
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));

    // Focus is Composer (default). `f` should not emit fork-apply.
    assert_eq!(
        model.fullscreen().focus(),
        FullscreenFocus::Composer,
        "default focus is Composer"
    );

    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Char('f')), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert!(actions.is_empty(), "f in Composer focus emits nothing");
}


#[test]
fn rewind_picker_up_down_stops_at_both_ends() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([
            { "turn": 1, "boundary": 5, "label": "t1" },
            { "turn": 2, "boundary": 11, "label": "t2" },
            { "turn": 3, "boundary": 20, "label": "t3" }
        ]),
    );
    let mut textarea = TextArea::new();

    // Start at cursor 0 (t1).
    assert_eq!(model.rewind_picker().unwrap().cursor, 0);

    // Up at the top stays put (no wrap to the last row).
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(
        model.rewind_picker().unwrap().cursor,
        0,
        "Up at the first row stays put"
    );

    // Down → cursor 1 (t2), then 2 (t3).
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(model.rewind_picker().unwrap().cursor, 1);
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(model.rewind_picker().unwrap().cursor, 2);

    // Down at the last row stays put.
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(
        model.rewind_picker().unwrap().cursor,
        2,
        "Down at the last row stays put"
    );

    // The reverse direction moves immediately (no extra press).
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(model.rewind_picker().unwrap().cursor, 1);
}

#[test]
fn rewind_confirm_arrows_stop_at_yes_and_no() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([
            { "turn": 1, "boundary": 5, "label": "t1" },
            { "turn": 2, "boundary": 11, "label": "t2" }
        ]),
    );
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(
        model
            .rewind_picker()
            .unwrap()
            .confirm
            .as_ref()
            .unwrap()
            .cursor,
        0,
        "confirm opens on yes"
    );

    // Up at yes stays on yes; it must not wrap to no.
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(
        model
            .rewind_picker()
            .unwrap()
            .confirm
            .as_ref()
            .unwrap()
            .cursor,
        0
    );

    // Down → no; Down at no stays put.
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(
        model
            .rewind_picker()
            .unwrap()
            .confirm
            .as_ref()
            .unwrap()
            .cursor,
        1
    );
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(
        model
            .rewind_picker()
            .unwrap()
            .confirm
            .as_ref()
            .unwrap()
            .cursor,
        1,
        "Down at no stays put"
    );

    // Up moves back immediately.
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(
        model
            .rewind_picker()
            .unwrap()
            .confirm
            .as_ref()
            .unwrap()
            .cursor,
        0
    );

    // Enter on yes still applies the selected row's boundary.
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert_eq!(
        actions,
        vec![("rewind-apply".to_string(), Some(5))],
        "clamping the confirm cursor does not change the apply gesture"
    );
}

#[test]
fn rewind_picker_render_lines_include_header_and_footer() {
    let mut model = TimelineModel::new();
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "测试" }]),
    );
    let picker = model.rewind_picker().unwrap();
    let lines = picker
        .render_lines()
        .into_iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        lines.contains("选择 rewind 回退点"),
        "header present: {lines}"
    );
    // 选择相 turn 行走 i18n 键表 —— zh「回合 N」。
    assert!(
        lines.contains("回合 1"),
        "turn row present (zh key table): {lines}"
    );
    assert!(lines.contains("Esc 取消"), "footer present: {lines}");

    // en 态同行换「Turn N」（双语键表；测试线程局部 locale，互不串扰）。
    dsh_build_tui::i18n::set_locale(dsh_build_tui::i18n::Locale::En);
    let en_lines = picker
        .render_lines()
        .into_iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    dsh_build_tui::i18n::set_locale(dsh_build_tui::i18n::Locale::Zh);
    assert!(
        en_lines.contains("Turn 1"),
        "turn row switches with the locale: {en_lines}"
    );
}


/// 合同「确认 action 必须在 TS admission 时重新验证 exact active session、
/// generation」的 Rust 侧前提：`fork-apply`（Timeline contextual `f`）与
/// `rewind-apply`（rewind picker y 确认）在构造点盖上模型当前持有的
/// session id + generation（session_reset 载荷学到的值）。
#[test]
fn fork_and_rewind_apply_carry_surface_identity_stamp() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();

    // Rust 从 session_reset 学到 surface identity（session id + generation）。
    model.apply(&control(
        "session_reset",
        json!({ "sessionId": "session-a", "generation": 3 }),
    ));
    // 真实 TS rebind 批次里 chat_start 跟在 session_reset 后且**不带**
    // generation —— 它不得把刚学到的 generation 清回 None（回归：
    // 清零会让所有 fork/rewind 确认盖章失效、TS admission 全部误拒）。
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "session-a", "cwd": "/w", "forkAllowed": true }),
    ));

    // 一个已完成 turn（fork/rewind 的合法边界行）。
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "user_message", json!({ "content": "hi" })));
    model.apply(&ev(
        5,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" }, "hasFinalAssistantText": true }),
    ));

    // contextual `f`：Fullscreen + Timeline 焦点 + 选中完成 turn。
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    model.fullscreen_mut().toggle_focus();
    model.fullscreen_mut().move_selection(0);
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Char('f')), &shared, &mut textarea, &mut model);
    let forked = shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .next()
        .expect("f emits fork-apply");
    assert_eq!(forked.r#type, "fork-apply");
    assert_eq!(forked.boundary, Some(5));
    assert_eq!(
        forked.session_id.as_deref(),
        Some("session-a"),
        "fork-apply carries the stamped session id"
    );
    assert_eq!(
        forked.generation,
        Some(3),
        "fork-apply carries the stamped generation"
    );
    assert_eq!(
        forked.projection_revision,
        Some(5),
        "fork-apply carries the Rust-visible durable projection revision"
    );

    // rewind picker 键盘确认臂：同章。
    open_rewind_picker(
        &mut model,
        json!([{ "turn": 1, "boundary": 5, "label": "t1" }]),
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('y')), &shared, &mut textarea, &mut model);
    let rewound = shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .next()
        .expect("y emits rewind-apply");
    assert_eq!(rewound.r#type, "rewind-apply");
    assert_eq!(rewound.boundary, Some(5));
    assert_eq!(
        rewound.session_id.as_deref(),
        Some("session-a"),
        "rewind-apply carries the stamped session id"
    );
    assert_eq!(
        rewound.generation,
        Some(3),
        "rewind-apply carries the stamped generation"
    );
    assert_eq!(
        rewound.projection_revision,
        Some(42),
        "rewind-apply echoes the rewind picker projection revision"
    );

    // No published window or access decision: leave f to the composer.
    let bare_shared = SharedState::new();
    let mut bare = TimelineModel::new();
    bare.apply(&ev(1, "turn", json!({ "turn": 1 })));
    bare.apply(&ev(2, "user_message", json!({ "content": "hi" })));
    bare.apply(&ev(
        5,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    bare.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    bare.fullscreen_mut().toggle_focus();
    bare.fullscreen_mut().move_selection(0);
    handle_key(
        &key(KeyCode::Char('f')),
        &bare_shared,
        &mut textarea,
        &mut bare,
    );
    assert!(drain_types(&bare_shared).is_empty());
    assert_eq!(textarea.text(), "f");
}

fn branch_view(reason: &str, text: Option<bool>, allowed: bool, replay: bool) -> TimelineModel {
    let mut model = TimelineModel::new();
    let start = control(
        "chat_start",
        json!({
            "sessionId": "main", "generation": 7, "instance": "source", "forkAllowed": allowed
        }),
    );
    model.apply(&start);
    if replay {
        model.begin_history_batch_fold();
    }
    model.apply(&ev(1, "turn", json!({"turn": 1})));
    model.apply(&ev(2, "user_message", json!({"content":"prompt"})));
    if text == Some(true) {
        model.apply(&ev(3, "assistant_message", json!({"content":"answer"})));
    }
    model.apply(&ev(4, "tool_call", json!({"id":"call", "name":"read"})));
    model.apply(&ev(
        5,
        "tool_result",
        json!({"id":"call", "name":"read", "result":"ok"}),
    ));
    if !reason.is_empty() {
        model.apply(&ev(
            9,
            "turn",
            json!({
                "turn": 1, "reason":{"kind":reason}, "hasFinalAssistantText":text
            }),
        ));
    }
    if replay {
        model.end_history_batch_fold();
        let history = model.take_pure_history();
        model = TimelineModel::new();
        model.apply(&start);
        model.restore_pure_history(history);
    }
    model.apply(&control("screen_mode", json!({"mode": "fullscreen"})));
    assert!(model.fullscreen_mut().jump_to_turn_number(1));
    model
}

#[test]
fn timeline_branch_hint_and_key_share_the_turn_end_in_live_and_restored_history() {
    for replay in [false, true] {
        for (reason, text, allowed, available) in [
            ("completed", Some(true), true, true),
            ("aborted", Some(true), true, true),
            ("error", Some(true), true, true),
            ("max-tokens", Some(true), true, true),
            ("interrupted", Some(true), true, false),
            ("completed", Some(false), true, false),
            ("completed", None, true, false),
            ("completed", Some(true), false, false),
            ("", Some(true), true, false),
        ] {
            let mut model = branch_view(reason, text, allowed, replay);
            let expected = available.then_some(9);
            assert_eq!(
                model.fullscreen().fork_selected_turn(),
                expected,
                "{reason}, replay={replay}"
            );
            for width in [44, 80] {
                let hint = model.bottom_bar_lines(width, true)[0].to_string();
                assert_eq!(
                    hint.contains("f 分支"),
                    available,
                    "{reason} {width}: {hint}"
                );
                assert_eq!(
                    hint.contains("中断恢复的结尾不能分支"),
                    reason == "interrupted",
                    "{hint}"
                );
            }
            let groups =
                dsh_build_tui::shortcuts::ShortcutRegistry::new(model.shortcut_context()).groups();
            let active = groups
                .iter()
                .flat_map(|(_, rows)| rows)
                .any(|(_, action, active)| {
                    *action == dsh_build_tui::i18n::k::SC_TL_FORK && *active
                });
            assert_eq!(active, available, "help {reason}");
            let shared = SharedState::new();
            let mut textarea = TextArea::new();
            handle_key(&key(KeyCode::Char('f')), &shared, &mut textarea, &mut model);
            let actions = shared.sink.lock().unwrap().drain();
            assert_eq!(actions.len(), usize::from(available));
            if available {
                let action = &actions[0];
                assert_eq!(action.r#type, "fork-apply");
                assert_eq!(action.scope.as_deref(), Some("timeline"));
                assert_eq!(action.boundary, expected);
                assert_eq!(action.session_id.as_deref(), Some("main"));
                assert_eq!(action.generation, Some(7));
                assert_eq!(action.projection_revision, model.applied_seq());
                assert_eq!(textarea.text(), "");
            } else {
                assert_eq!(textarea.text(), "f");
                assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
            }
        }
    }
}

#[test]
fn access_is_live_window_state_and_old_snapshots_cannot_reactivate_it() {
    let mut model = branch_view("completed", Some(true), true, true);
    for (revision, allowed, expected) in [(3, false, None), (2, true, None), (4, true, Some(9))] {
        model.apply(&control(
            "status_snapshot",
            json!({
                "revision":revision, "asOfSeq":9, "values":{"forkAllowed":allowed}
            }),
        ));
        assert_eq!(model.fullscreen().fork_selected_turn(), expected);
    }
    let history = model.take_pure_history();
    let mut other = TimelineModel::new();
    other.apply(&control(
        "chat_start",
        json!({"sessionId": "main", "instance": "replacement"}),
    ));
    other.restore_pure_history(history);
    assert!(other.fullscreen_mut().jump_to_turn_number(1));
    assert_eq!(other.fullscreen().fork_selected_turn(), None);
}

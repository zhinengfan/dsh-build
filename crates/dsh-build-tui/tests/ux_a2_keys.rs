//! grok 键位约定 acceptance tests: Enter sends / Shift+Enter
//! newline / Ctrl+M multiline toggle, Ctrl+C clear-first-then-cancel,
//! Ctrl+Q double-press quit, idle Esc 2× clear, blocking-card Esc park +
//! Tab return and the card Ctrl+C contracts. All through `handle_key` so the
//! real dispatch order is covered.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::tui::{TimelineModel, handle_key};
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn shift_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

fn drain_types(shared: &SharedState) -> Vec<String> {
    shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|a| a.r#type)
        .collect()
}

#[test]
fn enter_sends_and_shift_enter_newlines() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut model = TimelineModel::new();
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["submit"], "bare Enter sends");
    assert_eq!(textarea.text(), "");
    assert!(
        model.prompt_history().is_empty(),
        "history starts after delivery"
    );

    // Shift+Enter inserts a newline and never submits.
    textarea.set_text("line1");
    handle_key(
        &shift_key(KeyCode::Enter),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        drain_types(&shared).is_empty(),
        "Shift+Enter must not submit"
    );
    assert!(
        textarea.text().contains('\n'),
        "newline inserted: {:?}",
        textarea.text()
    );
    assert!(
        model.prompt_history().is_empty(),
        "newline never records history"
    );
}

#[test]
fn ctrl_m_toggles_multiline_mode_reversing_enter() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.multiline_mode(), "Ctrl+M toggles multiline on");

    // In multiline mode bare Enter inserts a newline…
    textarea.set_text("line2");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty());
    assert!(
        textarea.text().contains('\n'),
        "newline inserted: {:?}",
        textarea.text()
    );
    // …and Shift+Enter sends.
    handle_key(
        &shift_key(KeyCode::Enter),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(drain_types(&shared), vec!["submit"]);
    assert_eq!(textarea.text(), "");
    // Ctrl+M toggles back off.
    handle_key(
        &KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.multiline_mode());
}

#[test]
fn ctrl_c_clears_the_draft_without_cancelling_the_running_turn() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    assert!(model.agent_busy());

    // Running + non-empty draft: first Ctrl+C clears, keeps the turn.
    textarea.set_text("half-typed");
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "", "draft cleared");
    assert!(drain_types(&shared).is_empty(), "no action on clear-first");
    assert!(model.agent_busy(), "turn still running");

    // Running + empty draft: second Ctrl+C has no effect.
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn ctrl_c_idle_clears_once_and_empty_is_a_noop() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("draft");
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "", "idle Ctrl+C clears");
    assert!(drain_types(&shared).is_empty());
    // Idle + empty draft: no-op (quit moved to Ctrl+Q).
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        drain_types(&shared).is_empty(),
        "idle empty Ctrl+C must not quit"
    );
}

#[test]
fn ctrl_q_double_press_confirms_quit_within_window() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    handle_key(&q, &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty(), "first press only arms");
    assert!(model.quit_confirm_armed());
    handle_key(&q, &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["quit"]);
    assert!(
        !shared
            .quit_requested
            .load(std::sync::atomic::Ordering::SeqCst)
    );
}

#[test]
fn ctrl_q_arms_expire_and_other_keys_disarm() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    handle_key(&q, &shared, &mut textarea, &mut model);
    assert!(model.quit_confirm_armed());
    // Any other key disarms the confirmation.
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert!(!model.quit_confirm_armed());
}

#[test]
fn idle_esc_does_not_clear_or_add_to_history() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("long text");
    let mut model = TimelineModel::new();
    for _ in 0..2 {
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    }
    assert_eq!(textarea.text(), "long text");
    assert!(model.prompt_history().is_empty());
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn idle_esc_leaves_typing_available() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("text");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('a')), &shared, &mut textarea, &mut model);
    assert!(model.notice_line().is_none(), "other key disarms");
    assert!(
        textarea.text().contains("text"),
        "draft untouched by the clear arm"
    );

    assert!(drain_types(&shared).is_empty());
}

#[test]
fn approval_card_ctrl_c_clears_draft_and_keeps_request() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-7", "reason": "rm -rf" }),
    ).with_control(true));
    assert!(model.card_keyboard());
    textarea.set_text("approval draft");
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(drain_types(&shared).is_empty());
    assert!(textarea.text().is_empty());
    assert!(
        model.has_pending_approval(),
        "request stays pending until DSH settles it"
    );
}

#[test]
fn approval_card_ctrl_f_expands_without_submitting_then_ctrl_c_clears_without_cancelling() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "c-8",
            "view": { "card": "terminal", "title": "rm -rf build/", "description": "删除构建目录" },
            "arguments": "{\"command\":\"rm -rf build/\",\"description\":\"删除构建目录\",\"timeoutMs\":60000}",
        }),
    ));
    model.apply(&ev(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-8", "reason": "rm -rf" }),
    ).with_control(true));
    assert!(model.card_keyboard());

    // Ctrl+F goes through the real dispatch order (blocking card before the
    // composer) and emits nothing — it neither answers nor cancels.
    handle_key(
        &KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        drain_types(&shared).is_empty(),
        "Ctrl+F must be display-only"
    );
    let text = model
        .blocking_lines()
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("\"timeoutMs\": 60000") && text.contains("Ctrl+F 收起完整参数"),
        "expanded card visible: {text}"
    );
    assert!(model.has_pending_approval());
    assert_eq!(textarea.text(), "", "Ctrl+F never types into the draft");

    // Ctrl+C stashes the chat draft and leaves every approval pending.
    textarea.set_text("approval draft");
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(drain_types(&shared).is_empty());
    assert!(textarea.text().is_empty());
    assert!(model.has_pending_approval());
}

#[test]
fn approval_card_scroll_keys_are_display_only_and_keep_ctrl_c() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "c-9",
            "view": { "card": "terminal", "title": "printf …", "description": "长参数" },
            "arguments": "{\"command\":\"printf …\",\"items\":[0,1,2,3,4,5,6,7,8,9]}",
        }),
    ));
    model.apply(&ev(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-9", "reason": "runs a command" }),
    ).with_control(true));
    assert!(model.card_keyboard());

    handle_key(
        &KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(drain_types(&shared).is_empty(), "Ctrl+F is display-only");

    // The real dispatch order routes every scroll key to the card, never to
    // the composer or the timeline; none of them answers, parks or cancels.
    for scroll in [
        key(KeyCode::PageDown),
        key(KeyCode::PageUp),
        key(KeyCode::End),
        key(KeyCode::Home),
        shift_key(KeyCode::Down),
        shift_key(KeyCode::Up),
    ] {
        handle_key(&scroll, &shared, &mut textarea, &mut model);
        assert!(
            drain_types(&shared).is_empty(),
            "{scroll:?} is display-only"
        );
        assert!(!model.blocking_parked(), "{scroll:?} never parks");
        assert!(model.has_pending_approval(), "{scroll:?} never answers");
        assert_eq!(textarea.text(), "", "{scroll:?} never edits the draft");
    }

    // Tab still owns option walking: from Allow, one Tab then Enter denies.
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty(), "Tab only walks");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let answered = shared.sink.lock().unwrap().drain();
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0].r#type, "deny");
    assert_eq!(answered[0].approval_key.as_deref(), Some("c-9"));
}

#[test]
fn question_card_ctrl_c_with_empty_draft_keeps_the_turn() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(
        &ev(
            u32::MAX,
            "question",
            json!({ "revision":1,"phase":"blocking","requestId": "q", "questions": [{ "id": "x", "question": "Continue?" }] }),
        )
        .with_control(true),
    );
    assert!(model.card_keyboard());
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(drain_types(&shared).is_empty());
    assert!(model.blocking_parked());
}

#[test]
fn parked_card_keyboard_types_at_composer_and_tab_returns() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    // A real timeline so mouse-wheel browsing still has content to scroll.
    model.apply(&ev(1, "user_message", json!({ "content": "first" })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "answer", "thinking": "reason" }),
    ));
    model.apply(
        &ev(
            3,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-9" }),
        )
        .with_control(true),
    );
    // Esc parks the keyboard.
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    // supersede: every key but Tab reaches the DRAFT — parking
    // must land somewhere typeable in both screen modes (timeline-nav no
    // longer captures keystrokes; wheel scrolling remains available).
    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "h", "parked keyboard must type");
    // Tab hands the keyboard back to the card (and never inserts a tab).
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert!(!model.blocking_parked());
    assert_eq!(
        textarea.text(),
        "h",
        "Tab is reserved for the return gesture"
    );
    assert!(
        model.has_pending_approval(),
        "card state preserved through the park"
    );
}

#[test]
fn park_from_timeline_focus_lands_composer_owner_repro() {
    // regression: a real-profile approval
    // arrived while the keyboard was on the Timeline; the old park routed
    // keys to timeline navigation and typing went nowhere until Tab cycled
    // back through the card. Park must force Composer focus.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "browse me" })));
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    model.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-x" }),
        )
        .with_control(true),
    );
    assert!(
        model.card_keyboard(),
        "arrival keeps ownership from any focus"
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked(), "card-Esc parks even mid-browse");
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "parked keyboard lands on the composer"
    );
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "x", "typing works immediately after park");
}

#[test]
fn parked_card_enter_submits_draft_grok_parity() {
    // after the park fix, typed text still
    // could not SEND — the parked arm swallowed Enter into the textarea. grok
    // parity: park = the prompt keeps working; the send routes through the
    // normal submit action and DSH owns mid-turn queueing.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-q" }),
        )
        .with_control(true),
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    textarea.set_text("queued follow-up");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert!(
        actions.contains(&"submit".to_string()),
        "parked Enter submits: {actions:?}"
    );
    assert_eq!(textarea.text(), "", "draft cleared on submit");
    assert!(model.blocking_parked(), "card keeps the keyboard parked");
    assert!(
        model.has_pending_approval(),
        "approval untouched by the queued send"
    );
}

#[test]
fn parked_card_composer_keys_behave_like_idle() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-r" }),
        )
        .with_control(true),
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    textarea.set_text("line1");
    handle_key(
        &shift_key(KeyCode::Enter),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        textarea.text().contains('\n'),
        "Shift+Enter newlines while parked"
    );
    handle_key(
        &KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.multiline_mode(), "Ctrl+M toggles while parked");
}

#[test]
fn running_esc_cancels_once_and_keeps_the_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    assert!(model.agent_busy());
    textarea.set_text("half-typed thought");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["cancel"]);
    assert_eq!(textarea.text(), "half-typed thought");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn esc_closes_the_viewer_before_parking_the_card() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "browse me" })));
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        model.fullscreen().viewer().is_some(),
        "precondition: viewer open"
    );
    model.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-v" }),
        )
        .with_control(true),
    );
    assert!(
        model.card_keyboard(),
        "card takes ownership over the viewer"
    );
    // The viewer owns the first Esc even with a pending card.
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "parking Esc must never cancel"
    );
    assert!(
        model.fullscreen().viewer().is_none(),
        "park closes the modal"
    );
    assert!(!model.blocking_parked());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    assert!(drain_types(&shared).is_empty());
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "focus lands on the composer"
    );
    // The keyboard really is back on a typeable surface.
    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "h", "parked keyboard types");
}

#[test]
fn parked_esc_cancels_a_pending_turn() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-w" }),
        )
        .with_control(true),
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    assert!(model.fullscreen().viewer().is_none(), "no modal on screen");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["cancel"]);
    assert!(model.agent_busy(), "the turn keeps running");
    assert!(model.blocking_parked(), "the card stays parked");
}

#[test]
fn parked_controls_survive_log_boundaries_but_not_their_own_receipts() {
    // parking on turn A must not leak into turn B —
    // a stale `blocking_parked` downgraded the next approval card (typing +
    // Enter queued a follow-up instead of answering) and the bottom bar kept
    // advertising "Tab 返回卡片" for a card that no longer owned the
    // keyboard.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-3" }),
        )
        .with_control(true),
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    model.apply(&ev(2, "turn", json!({ "turn": 1, "reason": "cancelled" })));
    assert!(
        model.blocking_parked(),
        "turn/end is not a callback receipt"
    );
    model.apply(
        &ev(
            u32::MAX,
            "approval_decided",
            json!({
                "requestId":"ap-test","revision":1,"callId":"c-3","outcome":"cancelled"
            }),
        )
        .with_control(true),
    );
    assert!(
        !model.blocking_parked(),
        "the matching withdrawal ends the park"
    );
    // Turn B: a fresh approval card owns the keyboard again.
    model.apply(
        &ev(
            3,
            "approval_request",
            json!({"revision":1, "requestId": "r4", "toolName": "bash", "callId": "c-4" }),
        )
        .with_control(true),
    );
    assert!(model.card_keyboard(), "fresh card is answerable");
    assert!(model.has_pending_approval());
    assert!(
        !model
            .blocking_lines()
            .iter()
            .any(|line| line.to_string().contains("Tab 返回卡片"))
    );
    // The card owns Enter — a draft + Enter answers the card, it must NOT
    // submit a follow-up (the stale-park failure mode this test locks out).
    textarea.set_text("follow-up");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert!(
        actions.contains(&"approve".to_string()),
        "card owns the keyboard: Enter answers the card: {actions:?}"
    );
    assert!(
        !actions.contains(&"submit".to_string()),
        "Enter must not queue a follow-up while the card owns the keyboard: {actions:?}"
    );
    assert_eq!(
        textarea.text(),
        "follow-up",
        "draft untouched by card-Enter"
    );

    // (upgraded to BLOCK): the lifecycle holds mid-turn
    // too — park the fresh card, DSH settles it (approval_decided), and a
    // SECOND approval request in the SAME turn must regrab the keyboard, with
    // Esc parking instead of cancelling.
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked(), "park the fresh card");
    model.apply(
        &ev(
            4,
            "approval_decided",
            json!({"revision":1,"callId":"c-4", "requestId": "r4", "outcome": "allowed-once" }),
        )
        .with_control(true),
    );
    assert!(
        !model.blocking_parked(),
        "settle drops the park with the card"
    );
    model.apply(
        &ev(
            5,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-6" }),
        )
        .with_control(true),
    );
    assert!(
        model.card_keyboard(),
        "second approval mid-turn regrabs the keyboard"
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "Esc parks the new card — never cancels"
    );
    assert!(model.blocking_parked());
    assert!(model.has_pending_approval(), "second card stays pending");
}

#[test]
fn parked_tab_completes_before_returning_to_the_card() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "version": 1, "commands": [{ "name": "display", "description": "d" }] }),
        )
        .with_control(true),
    );
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-m" }),
        )
        .with_control(true),
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    // Typing `/` while parked opens the completion menu (the composer owns
    // text input while parked).
    handle_key(&key(KeyCode::Char('/')), &shared, &mut textarea, &mut model);
    assert!(
        model.command_menu_rows() > 0,
        "precondition: menu open while parked"
    );
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    assert_eq!(textarea.text().trim_end(), "/display");
    assert_eq!(model.command_menu_rows(), 0);
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert!(!model.blocking_parked());
    assert_eq!(textarea.text().trim_end(), "/display");
}

#[test]
fn only_visible_slash_completions_block_double_quit() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "commands": [{ "name": "btw close", "description": "Close side chat" }] }),
        )
        .with_control(true),
    );
    let quit = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    for (draft, visible) in [("/btw c", true), ("/btw SIDE_QUESTION", false)] {
        textarea.set_text(draft);
        model.update_command_menu(draft);
        assert_eq!(model.command_menu_rows() > 0, visible);
        for _ in 0..2 {
            handle_key(&quit, &shared, &mut textarea, &mut model);
        }
        let actions = drain_types(&shared);
        if visible {
            assert!(actions.is_empty());
        } else {
            assert_eq!(actions, ["quit"]);
        }
        assert_eq!(textarea.text(), draft);
    }
}

#[test]
fn key_repeats_neither_arm_nor_confirm_double_press_gestures() {
    // KKP (REPORT_EVENT_TYPES) delivers held-key
    // autorepeat as KeyEventKind::Repeat — a held Ctrl+Q / Esc must neither
    // arm nor confirm the double-press gestures inside their own windows.
    // Classic terminals fold repeats into plain Press events; that limitation
    // stays.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.quit_confirm_armed(), "first press arms");
    let ctrl_q_repeat = KeyEvent::new_with_kind(
        KeyCode::Char('q'),
        KeyModifiers::CONTROL,
        KeyEventKind::Repeat,
    );
    handle_key(&ctrl_q_repeat, &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "held repeat must not confirm quit"
    );
    assert!(
        model.quit_confirm_armed(),
        "repeat neither confirms nor disarms"
    );

    // Escape does not mutate an idle draft, with or without key repeat.
    textarea.set_text("draft");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let esc_repeat =
        KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Repeat);
    handle_key(&esc_repeat, &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "draft");

    // Real double press still quits (the Esc segment disarmed the earlier
    // arm — any non-Ctrl+Q key disarms).
    handle_key(
        &KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        drain_types(&shared),
        vec!["quit"],
        "real double press quits"
    );
}

#[test]
fn backtab_returns_to_the_card_while_parked() {
    // Shift+Tab is the same return gesture in the
    // other direction — kitty protocol (DISAMBIGUATE_ESCAPE_CODES, enabled on
    // the main screen) delivers Tab+SHIFT, legacy parsing delivers BackTab;
    // both must unpark instead of leaking into the textarea.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-5" }),
        )
        .with_control(true),
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    // Legacy shape: bare BackTab.
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(
        !model.blocking_parked(),
        "BackTab (legacy Shift+Tab) returns"
    );
    // Kitty shape: Tab + SHIFT.
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    handle_key(&shift_key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert!(
        !model.blocking_parked(),
        "Tab+SHIFT (kitty Shift+Tab) returns"
    );
    assert!(model.has_pending_approval(), "card untouched by the return");
}

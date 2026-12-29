//! Questions advance to a batch preview. Only a separate confirmation
//! emits an action and only a matching receipt dismisses the card.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, handle_approval_key, handle_question_key};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn approval_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-42", "reason": "runs a command" }),
    ).with_control(true));
    model
}

#[test]
fn approval_tab_walk_and_enter_confirm_the_cursor_option() {
    let mut model = approval_model();
    // Default cursor = 允许一次.
    let approve = handle_approval_key(&key(KeyCode::Enter), &mut model).expect("Enter answers");
    assert_eq!(approve.r#type, "approve");
    assert_eq!(
        approve.approval_key.as_deref(),
        Some("c-42"),
        "callId key echoed"
    );

    // Tab walks to 拒绝 (wrap), Enter denies with the same key.
    let mut model = approval_model();
    assert!(handle_approval_key(&key(KeyCode::Tab), &mut model).is_none());
    let deny = handle_approval_key(&key(KeyCode::Enter), &mut model).expect("Enter answers");
    assert_eq!(deny.r#type, "deny");
    assert_eq!(deny.approval_key.as_deref(), Some("c-42"));
}

#[test]
fn approval_digits_pick_directly_and_arrows_clamp() {
    let mut model = approval_model();
    let approve = handle_approval_key(&key(KeyCode::Char('1')), &mut model).expect("1 allows");
    assert_eq!(approve.r#type, "approve");

    let mut model = approval_model();
    let deny = handle_approval_key(&key(KeyCode::Char('2')), &mut model).expect("2 denies");
    assert_eq!(deny.r#type, "deny");

    // ↑ from the top clamps to 0; ↓ past the end clamps to 1; space confirms.
    let mut model = approval_model();
    assert!(handle_approval_key(&key(KeyCode::Up), &mut model).is_none());
    assert!(handle_approval_key(&key(KeyCode::Down), &mut model).is_none());
    assert!(handle_approval_key(&key(KeyCode::Down), &mut model).is_none());
    let deny = handle_approval_key(&key(KeyCode::Char(' ')), &mut model).expect("Space confirms");
    assert_eq!(deny.r#type, "deny");
}

#[test]
fn approval_y_n_fast_path_is_replaced() {
    // the approval card no longer answers to y/n.
    let mut model = approval_model();
    assert!(handle_approval_key(&key(KeyCode::Char('y')), &mut model).is_none());
    assert!(handle_approval_key(&key(KeyCode::Char('n')), &mut model).is_none());
    // No approval pending → no action either.
    let mut idle = TimelineModel::new();
    assert!(handle_approval_key(&key(KeyCode::Enter), &mut idle).is_none());
}

#[test]
fn approval_esc_parks_keyboard_without_answering() {
    let mut model = approval_model();
    assert!(handle_approval_key(&key(KeyCode::Esc), &mut model).is_none());
    assert!(model.blocking_parked(), "Esc parks the keyboard");
    let card = model.blocking_lines();
    let text = card
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Tab 返回卡片"), "parked hint: {text}");
    // The request is still pending: nothing was answered.
    assert!(handle_approval_key(&key(KeyCode::Enter), &mut model).is_none());
}


fn approval_model_with_arguments() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "c-42",
            "view": {
                "card": "terminal",
                "title": "rm -rf build/",
                "description": "删除构建目录",
            },
            "arguments": "{\"command\":\"rm -rf build/\",\"description\":\"删除构建目录\",\"timeoutMs\":60000}",
        }),
    ));
    model.apply(&ev(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-42", "reason": "runs a command" }),
    ).with_control(true));
    model
}

fn approval_card_text(model: &TimelineModel) -> String {
    model
        .blocking_lines()
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn ctrl_f() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)
}

#[test]
fn approval_ctrl_f_expands_and_collapses_full_arguments_without_answering() {
    let mut model = approval_model_with_arguments();
    let collapsed = approval_card_text(&model);
    assert!(
        collapsed.contains("Ctrl+F 展开完整参数"),
        "collapsed card must advertise the expansion: {collapsed}"
    );
    assert!(
        !collapsed.contains("\"timeoutMs\""),
        "collapsed preview stays the paired summary: {collapsed}"
    );

    assert!(
        handle_approval_key(&ctrl_f(), &mut model).is_none(),
        "Ctrl+F is display-only and never answers the request"
    );
    assert!(model.has_pending_approval(), "the request stays pending");
    let expanded = approval_card_text(&model);
    assert!(
        expanded.contains("\"command\": \"rm -rf build/\"")
            && expanded.contains("\"timeoutMs\": 60000"),
        "expanded card shows the complete raw arguments: {expanded}"
    );
    assert!(
        expanded.contains("Ctrl+F 收起完整参数"),
        "expanded card names the way back: {expanded}"
    );

    assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
    let back = approval_card_text(&model);
    assert!(
        !back.contains("\"timeoutMs\"") && back.contains("Ctrl+F 展开完整参数"),
        "second Ctrl+F collapses again: {back}"
    );
}

#[test]
fn approval_expanded_card_keeps_tab_esc_and_explicit_enter_ladder() {
    let mut model = approval_model_with_arguments();
    assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
    // scroll gestures are display-only and leave the decision
    // cursor at Allow; the following Tab→Enter still denies.
    for scroll in [
        key(KeyCode::PageDown),
        key(KeyCode::PageUp),
        key(KeyCode::End),
        key(KeyCode::Home),
        KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT),
    ] {
        assert!(
            handle_approval_key(&scroll, &mut model).is_none(),
            "{scroll:?} is display-only"
        );
        assert!(!model.blocking_parked(), "{scroll:?} never parks");
    }
    // Tab still walks the decision rows while the arguments are expanded and
    // never answers; the cursor moves from Allow to Deny.
    assert!(handle_approval_key(&key(KeyCode::Tab), &mut model).is_none());
    let deny = handle_approval_key(&key(KeyCode::Enter), &mut model)
        .expect("only an explicit Enter answers while expanded");
    assert_eq!(deny.r#type, "deny", "Tab moved the cursor before Enter");
    assert_eq!(deny.approval_key.as_deref(), Some("c-42"));

    // Esc from the expanded card parks the keyboard (no collapse, no answer).
    let mut parked = approval_model_with_arguments();
    assert!(handle_approval_key(&ctrl_f(), &mut parked).is_none());
    assert!(handle_approval_key(&key(KeyCode::Esc), &mut parked).is_none());
    assert!(parked.blocking_parked(), "Esc parks the expanded card");
    let text = approval_card_text(&parked);
    assert!(text.contains("Tab 返回卡片"), "parked hint: {text}");
    assert!(
        !text.contains("Ctrl+F"),
        "parked card must not advertise a key that belongs to the composer: {text}"
    );
    assert!(
        handle_approval_key(&key(KeyCode::Enter), &mut parked).is_none(),
        "nothing is submitted while parked"
    );
}

#[test]
fn approval_without_paired_arguments_ignores_ctrl_f() {
    let mut model = approval_model();
    assert!(handle_approval_key(&ctrl_f(), &mut model).is_none());
    let text = approval_card_text(&model);
    assert!(
        !text.contains("完整参数"),
        "unpaired card must not advertise a non-existent expansion: {text}"
    );
    // The normal ladder still answers.
    let approve = handle_approval_key(&key(KeyCode::Enter), &mut model).expect("Enter answers");
    assert_eq!(approve.r#type, "approve");
}

#[path = "support/question.rs"]
mod question;
use question::preview_and_submit;

#[test]
fn question_single_select_requires_group_confirmation() {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "question",
            json!({
                "revision":1,"phase":"blocking","requestId": "q-1",
                "questions": [{
                    "id": "dest",
                    "question": "Where to save?",
                    "options": [{ "label": "/tmp" }, { "label": "/repo" }],
                }],
            }),
        )
        .with_control(true),
    );
    let actions = preview_and_submit(&mut model, KeyCode::Char('2'));
    assert_eq!(actions.len(), 1);
    let action = &actions[0];
    assert_eq!(action.r#type, "question-answer");
    assert_eq!(action.request_id.as_deref(), Some("q-1"));
    let answers = action.answers.as_ref().expect("answers present");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].id, "dest");
    assert_eq!(answers[0].selected, vec!["/repo"]);
    assert!(
        model.live_tail().is_empty(),
        "question consumed after answering"
    );
}

#[test]
fn question_multi_select_space_toggles_then_enter_previews_the_selection() {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "question",
            json!({
                "revision":1,"phase":"blocking","requestId": "q-2",
                "questions": [{
                    "id": "files",
                    "question": "Which files?",
                    "multiSelect": true,
                    "options": [{ "label": "a.ts" }, { "label": "b.ts" }, { "label": "c.ts" }],
                }],
            }),
        )
        .with_control(true),
    );
    // Space toggles the cursor option (grok `toggle_option`) and never answers.
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(model.has_pending_questions());
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(model.has_pending_questions());
    // Enter selects the cursored option (already checked here) and, on the
    // last item, opens the whole batch for review.
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().unwrap();
    assert_eq!(answers[0].selected, vec!["a.ts", "c.ts"]);
    assert!(model.live_tail().is_empty());
}

#[test]
fn question_multi_select_digit_selects_and_previews_on_the_last_item() {
    let mut model = question_model("q-multi-digit", true, 3);
    // A digit selects the numbered option and, on the last item, opens the preview.
    let actions = preview_and_submit(&mut model, KeyCode::Char('2'));
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-1"]);
    assert!(!model.has_pending_questions());
}

#[test]
fn question_enter_selects_the_cursor_option_instead_of_confirming_an_empty_set() {
    let mut model = question_model("q-enter-select", true, 3);
    // With nothing checked, Enter includes the focused option in the preview.
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-1"]);
}

#[test]
fn question_single_select_space_toggles_without_answering() {
    let mut model = question_model("q-space-single", false, 2);
    // Space only toggles the single-select choice; it does not answer.
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(model.has_pending_questions());
    let text = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines)
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("1  ●  opt-0"), "space toggles: {text}");
    // Space on the same row clears it again (grok toggle).
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    let text = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines)
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("1  ○  opt-0"), "space untoggles: {text}");
    // Enter includes the focused option in the preview.
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-0"]);
}

#[test]
fn question_multiple_items_advance_and_emit_all_answers() {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "question",
            json!({
                "revision":1,"phase":"blocking","requestId": "q-many",
                "questions": [
                    {
                        "id": "kind",
                        "question": "Which kind?",
                        "options": [{ "label": "one" }, { "label": "two" }],
                    },
                    {
                        "id": "files",
                        "question": "Which files?",
                        "multiSelect": true,
                        "options": [{ "label": "a.ts" }, { "label": "b.ts" }],
                    },
                ],
            }),
        )
        .with_control(true),
    );

    // The first single-select answer advances but does not resolve the
    // request; the second question remains visible and becomes current.
    assert!(handle_question_key(&key(KeyCode::Char('2')), &mut model).is_empty());
    let visible = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines)
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        visible.contains("[2/2] Which files?"),
        "current question: {visible}"
    );

    // The last digit opens the preview. Only confirmation sends the batch.
    let actions = preview_and_submit(&mut model, KeyCode::Char('1'));
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers present");
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0].id, "kind");
    assert_eq!(answers[0].selected, vec!["two"]);
    assert_eq!(answers[1].id, "files");
    assert_eq!(answers[1].selected, vec!["a.ts"]);
    assert!(
        model.live_tail().is_empty(),
        "all questions consumed together"
    );
}

#[test]
fn question_without_options_requires_text_before_enter() {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "question",
            json!({
                "revision":1,"phase":"blocking","requestId": "q-3",
                "questions": [{ "id": "note", "question": "Continue?" }],
            }),
        )
        .with_control(true),
    );
    for code in [
        KeyCode::Enter,
        KeyCode::Char(' '),
        KeyCode::Enter,
        KeyCode::Backspace,
        KeyCode::Char('y'),
    ] {
        assert!(handle_question_key(&key(code), &mut model).is_empty());
        assert!(model.has_pending_questions());
    }
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().unwrap();
    assert_eq!(answers[0].custom.as_deref(), Some("y"));
    assert_eq!(answers[0].selected, Vec::<String>::new());
}

fn question_model(request_id: &str, multi: bool, options: usize) -> TimelineModel {
    let mut model = TimelineModel::new();
    let opts = (0..options)
        .map(|i| json!({ "label": format!("opt-{i}") }))
        .collect::<Vec<_>>();
    model.apply(
        &ev(
            1,
            "question",
            json!({
                "revision":1,"phase":"blocking","requestId": request_id,
                "questions": [{
                    "id": "nav",
                    "question": "Pick one?",
                    "multiSelect": multi,
                    "options": opts,
                }],
            }),
        )
        .with_control(true),
    );
    model
}

#[test]
fn question_single_select_up_down_then_enter_picks_cursor() {
    let mut model = question_model("q-nav-single", false, 3);
    // ↑/↓ move the option cursor without answering.
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    // Enter picks the option under the cursor (index 2 → "opt-2").
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().unwrap();
    assert_eq!(answers[0].selected, vec!["opt-2"]);
    assert!(model.live_tail().is_empty(), "answered and consumed");
}

#[test]
fn question_tab_walks_options_and_wraps() {
    let mut model = question_model("q-nav-tab", false, 3);
    // Tab walks forward and wraps off the last option back to the first.
    for _ in 0..3 {
        assert!(handle_question_key(&key(KeyCode::Tab), &mut model).is_empty());
    }
    // BackTab walks backwards (wraps too — 2 options back from opt-0).
    assert!(handle_question_key(&key(KeyCode::BackTab), &mut model).is_empty());
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    let answers = actions[0].answers.as_ref().unwrap();
    assert_eq!(
        answers[0].selected,
        vec!["opt-2"],
        "wrap: Tab×3 then BackTab"
    );
}

#[test]
fn question_left_right_navigate_questions_without_answering() {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "question",
            json!({
                "revision":1,"phase":"blocking","requestId": "q-nav",
                "questions": [
                    { "id": "a", "question": "First?", "options": [{ "label": "x" }] },
                    { "id": "b", "question": "Second?", "options": [{ "label": "y" }] },
                ],
            }),
        )
        .with_control(true),
    );
    assert!(handle_question_key(&key(KeyCode::Right), &mut model).is_empty());
    let visible = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, l)| l)
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        visible.contains("[2/2] Second?"),
        "→ moved to the second: {visible}"
    );
    assert!(handle_question_key(&key(KeyCode::Left), &mut model).is_empty());
    let visible = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, l)| l)
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(visible.contains("[1/2] First?"), "← moved back: {visible}");
    // Still unanswered: no action was emitted and the request is pending.
    assert!(model.has_pending_questions());
}

#[test]
fn question_esc_parks_without_losing_the_selected_answers() {
    for multi_select in [false, true] {
        let mut model = question_model("q-park", multi_select, 2);
        assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
        assert!(handle_question_key(&key(KeyCode::Esc), &mut model).is_empty());
        assert!(model.blocking_parked());
        assert!(model.has_pending_questions());
        let text = model
            .blocking_lines()
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Tab 返回卡片"), "{text}");
    }
}

#[test]
fn question_card_keeps_digits_radio_markers_and_live_hints() {
    let mut model = question_model("q-nav-render", false, 2);
    let visible = |model: &TimelineModel| {
        model
            .live_tail()
            .into_iter()
            .flat_map(|(_, lines)| lines)
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = visible(&model);
    assert!(
        text.contains("1  ○  opt-0") && text.contains("2  ○  opt-1"),
        "digits stay, hollow circles mean unselected: {text}"
    );
    // One question, two options: the hint names only the keys that are live
    // (no ←→ without another question, no middot stacking). Space toggles;
    // Enter/digits select and preview the last item.
    assert!(
        text.contains("↑↓/Tab 移动  空格切换  Enter/数字 预览  s 跳过  Esc 暂放"),
        "hint: {text}"
    );
    // The keyboard cursor is not drawn into the logical text; it is a
    // whole-row band painted by the windowed renderer, and selection fills the
    // circle instead (tests/question_card_visual.rs covers both on the frame).
    let _ = &mut model;
}

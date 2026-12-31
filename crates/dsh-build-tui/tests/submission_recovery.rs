//! End-to-end input ownership through the real key router and receipt fold.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction};
use dsh_build_tui::tui::{TimelineModel, composer_submit_action, handle_key, handle_paste};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

struct Chat {
    shared: SharedState,
    model: TimelineModel,
    editor: TextArea,
}

impl Chat {
    fn new() -> Self {
        let mut chat = Self {
            shared: SharedState::new(),
            model: TimelineModel::new(),
            editor: TextArea::new(),
        };
        chat.control(
            "session_reset",
            json!({"sessionId":"source","instance":"owner","generation":1}),
        );
        chat
    }

    fn control(&mut self, kind: &str, data: serde_json::Value) {
        self.model
            .apply(&PresentationEvent::new(u32::MAX, kind, data).with_control(true));
    }

    fn key(&mut self, code: KeyCode) {
        self.press(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn ctrl(&mut self, c: char) {
        self.press(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    fn press(&mut self, key: KeyEvent) {
        handle_key(&key, &self.shared, &mut self.editor, &mut self.model);
    }

    fn outgoing(&self) -> Vec<TuiAction> {
        self.shared.sink.lock().unwrap().drain()
    }

    fn prepare(&mut self, body: &str) -> String {
        self.editor.set_text("A 暂存");
        self.editor.set_cursor(1);
        self.editor.set_selection("A 暂存".len(), 1);
        self.ctrl('c');
        assert!(self.model.has_draft_stash());
        self.editor.set_text(body);
        self.editor.set_cursor(body.len());
        let action = composer_submit_action(&mut self.editor, &mut self.model).unwrap();
        self.key(KeyCode::Char('C'));
        assert_eq!(self.editor.text(), "C");
        action.submission_id.unwrap()
    }

    fn text_receipt(&mut self, id: &str, attempt: u32, outcome: &str) {
        self.control("submission-receipt", json!({
            "submissionId":id,"instance":"owner","attempt":attempt,"acceptance":outcome,
            "recipient":"side","messageId":"msg-b","reason":"reason B","restore":outcome != "unknown"
        }));
    }

    fn check_a_c(&mut self) {
        assert_eq!(self.editor.text(), "C");
        self.ctrl('s');
        assert_eq!(self.editor.text(), "A 暂存");
        assert_eq!(self.editor.cursor(), 1);
        assert_eq!(self.editor.selection_range(), Some(1.."A 暂存".len()));
        self.ctrl('s');
        assert_eq!(self.editor.text(), "C");
        assert_eq!(self.editor.cursor(), 1);
        assert!(self.model.has_draft_stash());
    }
}

#[test]
fn enter_in_the_input_menu_never_answers_an_arriving_card() {
    let control = |kind: &str, payload| {
        PresentationEvent::new(u32::MAX, kind, payload)
            .with_session_address("source")
            .with_control(true)
    };
    let approval = control(
        "approval_request",
        json!({"instance":"owner","requestId":"a","revision":1,"toolName":"bash","callId":"c"}),
    );
    let question = control(
        "question",
        json!({"instance":"owner","requestId":"q","revision":1,"phase":"blocking",
            "questions":[{"id":"size","question":"Size?","options":[{"label":"Small"}]}]}),
    );
    let settled = control(
        "question_settled",
        json!({"instance":"owner","requestId":"q","revision":1,"outcome":"interrupted"}),
    );
    for event in [&approval, &question, &settled] {
        let kind = &event.kind;
        let mut chat = Chat::new();
        chat.key(KeyCode::Char('A'));
        chat.ctrl('c');
        chat.key(KeyCode::Char('C'));
        if kind == "question_settled" {
            // Settling a parked question exposes the approval underneath.
            chat.model.apply(&approval);
            chat.model.apply(&question);
            chat.key(KeyCode::Esc);
            assert!(chat.model.blocking_parked());
        }
        chat.ctrl('l');
        chat.model.apply(event);
        chat.key(KeyCode::Enter);
        assert!(chat.outgoing().is_empty(), "{kind}");
        assert_eq!(chat.editor.text(), "A", "{kind}");
        assert!(chat.model.blocking_parked(), "{kind}");
        chat.ctrl('s');
        assert_eq!(chat.editor.text(), "C", "{kind}");
        chat.key(KeyCode::Tab);
        assert!(chat.model.card_keyboard(), "{kind}");
    }
}

#[test]
fn a_stashed_b_rejected_edit_on_its_row_and_retry_without_overwriting_c() {
    let mut chat = Chat::new();
    let id = chat.prepare("B");
    chat.text_receipt(&id, 1, "not-accepted");
    chat.ctrl('l');
    chat.key(KeyCode::Char('e'));
    chat.key(KeyCode::Char('2'));
    assert_eq!(chat.editor.text(), "C");
    chat.key(KeyCode::Enter);
    assert!(chat.outgoing().is_empty(), "save is not send");
    chat.key(KeyCode::Char('r'));
    let sent = chat.outgoing();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text.as_deref(), Some("B2"));
    assert_eq!(sent[0].submission_id.as_ref(), Some(&id));
    assert_eq!(sent[0].attempt, Some(2));
    assert_eq!(sent[0].scope.as_deref(), Some("queue"));
    assert_eq!(sent[0].session_id.as_deref(), Some("source"));
    chat.text_receipt(&id, 1, "accepted");
    chat.text_receipt(&id, 2, "not-accepted");
    chat.ctrl('l');
    chat.key(KeyCode::Char('r'));
    assert_eq!(chat.outgoing()[0].attempt, Some(3));
    chat.text_receipt(&id, 3, "accepted");
    chat.check_a_c();
}

#[test]
fn unknown_only_checks_original_then_acceptance_never_retries() {
    let mut chat = Chat::new();
    let id = chat.prepare("B");
    chat.text_receipt(&id, 1, "unknown");
    chat.ctrl('l');
    chat.key(KeyCode::Char('r'));
    chat.key(KeyCode::Char('e'));
    assert!(chat.outgoing().is_empty());
    chat.key(KeyCode::Char('v'));
    let actions = chat.outgoing();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "submission-check");
    assert_eq!(actions[0].submission_id.as_ref(), Some(&id));
    assert_eq!(actions[0].attempt, Some(1));
    assert!(actions[0].text.is_none());
    chat.control(
        "submission-status",
        json!({
            "submissionId":id,"attempt":1,"instance":"owner","acceptance":"accepted",
            "recipient":"side","messageId":"msg-b","evidence":"user"
        }),
    );
    chat.text_receipt(&id, 1, "not-accepted");
    chat.ctrl('l');
    chat.key(KeyCode::Char('r'));
    chat.key(KeyCode::Esc);
    assert!(chat.outgoing().is_empty());
    chat.check_a_c();
}

#[test]
fn accepted_then_failed_turn_never_offers_a_second_delivery() {
    let mut chat = Chat::new();
    let id = chat.prepare("B");
    chat.text_receipt(&id, 1, "accepted");
    chat.control("screen_mode", json!({"mode":"minimal"}));
    chat.model
        .apply(&PresentationEvent::new(1, "turn", json!({"turn":1})));
    chat.model.apply(&PresentationEvent::new(
        2,
        "user_message",
        json!({"content":"B"}),
    ));
    chat.model.apply(&PresentationEvent::new(
        3,
        "turn",
        json!({"turn":1,
        "reason":{"kind":"error","error":{"message":"model failed"}}}),
    ));
    assert!(chat.model.take_commits(80).iter().any(|block| {
        block.kind == dsh_build_tui::tui::CommittedKind::Error
            && block
                .lines
                .iter()
                .any(|line| line.to_string().contains("model failed"))
    }));
    chat.ctrl('l');
    chat.key(KeyCode::Char('r'));
    chat.key(KeyCode::Esc);
    assert!(chat.outgoing().is_empty());
    chat.check_a_c();
}

#[test]
fn explicit_edit_into_empty_input_restores_fold_selection_cursor_without_running_a_command() {
    let mut chat = Chat::new();
    chat.editor.set_text("/review ");
    chat.editor.set_cursor(8);
    let pasted = "line of code\n".repeat(120);
    handle_paste(&pasted, &mut chat.editor, &mut chat.model);
    let text = chat.editor.text().to_owned();
    assert_eq!(chat.editor.elements().len(), 1);
    chat.editor.set_cursor(3);
    chat.editor.set_selection(6, 3);
    let id = composer_submit_action(&mut chat.editor, &mut chat.model)
        .unwrap()
        .submission_id
        .unwrap();
    chat.text_receipt(&id, 1, "not-accepted");
    chat.ctrl('l');
    assert!(chat.editor.text().is_empty());
    chat.key(KeyCode::Char('e'));
    assert_eq!(chat.editor.text(), text);
    assert_eq!(chat.editor.cursor(), 3);
    assert_eq!(chat.editor.selection_range(), Some(3..6));
    assert_eq!(chat.editor.elements().len(), 1);
    assert!(!chat.editor.can_undo());
    assert!(chat.outgoing().is_empty());
}

fn png(width: u32) -> dsh_build_tui::clipboard::PasteProbeOutcome {
    use dsh_build_tui::clipboard::{PasteProbeOutcome, ProbeImage};
    let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    data.extend(width.to_be_bytes());
    data.extend(12_000u32.to_be_bytes());
    data.extend([8, 6, 0, 0, 0]);
    PasteProbeOutcome::Image(ProbeImage {
        media_type: "image/png".into(),
        data,
    })
}

impl Chat {
    fn chip(&mut self, width: u32) {
        dsh_build_tui::tui::apply_paste_probe(&mut self.editor, &mut self.model, png(width));
    }

    fn menu(&self) -> String {
        self.model
            .completion_menu_lines(120, 8)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn refuse_image(&mut self) -> String {
        self.control("model_detail", json!({"capability":"supported"}));
        self.editor.insert_str("A");
        self.ctrl('c');
        self.editor.insert_str("literal [Image #1] ");
        self.chip(640);
        self.editor.insert_str("caption");
        let first = composer_submit_action(&mut self.editor, &mut self.model).unwrap();
        assert_eq!(first.images.unwrap()[0].token_ordinal, Some(1));
        let id = first.submission_id.unwrap();
        self.key(KeyCode::Char('C'));
        self.control(
            "image-submit-rejected",
            json!({
                "instance":"owner","submissionId":id,"attempt":1,
                "recipient":"side","canSendText":true,"reason":"STORE_UNAVAILABLE","notice":false
            }),
        );
        id
    }
}

#[test]
fn missing_store_requires_a_separate_text_choice_and_keeps_only_the_original_images() {
    let mut chat = Chat::new();
    let id = chat.refuse_image();
    assert!(chat.outgoing().is_empty());
    assert_eq!(
        chat.model.draft_restore_texts(),
        ["literal [Image #1] [Image #1] caption"]
    );
    chat.ctrl('l');
    assert!(chat.menu().contains("STORE_UNAVAILABLE"));
    assert!(chat.menu().contains("只发文字"));
    chat.key(KeyCode::Char('t'));
    let sent = chat.outgoing();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].scope.as_deref(), Some("text-only"));
    assert_eq!(sent[0].submission_id.as_ref(), Some(&id));
    assert_eq!(sent[0].attempt, Some(2));
    let chip = &sent[0].images.as_ref().unwrap()[0];
    assert_eq!(chip.token_ordinal, Some(1));
    assert_eq!(chat.editor.text(), "C");
    chat.control("image-submit-accepted", json!({
        "instance":"owner","submissionId":id,"attempt":2,"recipient":"side","messageId":"sent","retainedImages":true
    }));
    assert_eq!(chat.model.draft_restore_texts(), ["[Image #1]"]);
    chat.ctrl('l');
    assert!(chat.menu().contains("图片保留"));
    chat.key(KeyCode::Char('r'));
    chat.key(KeyCode::Esc);
    assert!(chat.outgoing().is_empty(), "the text has been delivered");
    chat.ctrl('s');
    assert_eq!(chat.editor.text(), "A");
    chat.ctrl('s');
    assert_eq!(chat.editor.text(), "C");
    chat.key(KeyCode::Backspace);
    chat.ctrl('l');
    chat.key(KeyCode::Char('e'));
    assert_eq!(chat.editor.text(), "[Image #1]");
    assert_eq!(chat.model.image_chips()[0].data_b64.as_ref(), chip.data);
    assert_eq!(chat.model.draft_restore_count(), 0);
}

#[test]
fn composer_image_swap_and_menu_fallback_keep_both_payloads_and_explicitly_remove_one() {
    let mut chat = Chat::new();
    chat.chip(640);
    let a = chat.model.image_chips()[0].data_b64.clone();
    chat.ctrl('c');
    chat.editor.insert_str("literal [Image #1] ");
    chat.chip(700);
    let b = chat.model.image_chips()[0].data_b64.clone();
    chat.ctrl('c');
    assert_eq!(chat.model.image_chips()[0].data_b64, b);
    assert!(
        chat.model
            .transient_notice_text()
            .unwrap()
            .contains("Ctrl+S")
    );
    chat.ctrl('l');
    chat.key(KeyCode::Enter);
    assert_eq!(chat.model.image_chips()[0].data_b64, a);
    chat.ctrl('s');
    assert_eq!(chat.model.image_chips()[0].data_b64, b);
    assert!(
        composer_submit_action(&mut chat.editor, &mut chat.model).is_none(),
        "unsupported model"
    );
    chat.ctrl('l');
    chat.key(KeyCode::Char('i'));
    assert!(chat.menu().contains("700×12000"));
    chat.key(KeyCode::Char('d'));
    chat.key(KeyCode::Enter);
    assert_eq!(
        chat.model.image_chips().len(),
        1,
        "default confirmation is back"
    );
    chat.key(KeyCode::Char('d'));
    chat.key(KeyCode::Right);
    chat.key(KeyCode::Enter);
    assert!(chat.model.image_chips().is_empty());
    assert_eq!(
        chat.editor.text(),
        "literal [Image #1]  ",
        "the literal anchor survived"
    );
    chat.ctrl('s');
    assert_eq!(chat.model.image_chips()[0].data_b64, a);
    assert!(chat.outgoing().is_empty());
}

#[test]
fn unknown_discard_warns_and_keeps_a_c_even_with_repeat_release_and_paste() {
    use crossterm::event::KeyEventKind;
    use ratatui::style::Modifier;
    let mut chat = Chat::new();
    let id = chat.prepare("B");
    chat.text_receipt(&id, 1, "unknown");
    chat.ctrl('l');
    assert!(chat.menu().contains("msg-b"));
    chat.key(KeyCode::Char('x'));
    assert!(chat.menu().contains("仍可能执行"));
    for rows in 1..=4 {
        let compact = chat.model.completion_menu_lines(30, rows);
        assert_eq!(compact.len(), rows);
        assert!(
            compact
                .iter()
                .any(|line| line.to_string().contains("仍可能执行"))
        );
    }
    let lines = chat.model.completion_menu_lines(44, 4);
    assert!(lines.iter().all(|line| line.width() <= 44));
    let marker = lines
        .iter()
        .flat_map(|line| &line.spans)
        .find(|span| span.content.contains('▎'))
        .unwrap();
    assert!(!marker.style.add_modifier.contains(Modifier::REVERSED));
    if dsh_build_tui::theme::color_support() == dsh_build_tui::theme::ColorSupport::Mono {
        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .all(|s| !s.style.add_modifier.contains(Modifier::REVERSED))
        );
    }
    chat.key(KeyCode::Right);
    for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
        chat.press(KeyEvent::new_with_kind(
            KeyCode::Enter,
            KeyModifiers::NONE,
            kind,
        ));
    }
    handle_paste("yes\n", &mut chat.editor, &mut chat.model);
    assert!(chat.menu().contains("仍可能执行"));
    chat.key(KeyCode::Enter);
    assert!(chat.outgoing().is_empty());
    chat.text_receipt(&id, 1, "not-accepted");
    chat.ctrl('l');
    assert!(!chat.menu().contains("重试"));
    chat.key(KeyCode::Esc);
    chat.check_a_c();
}

#[test]
fn a_late_replacement_cannot_change_a_reopened_image_or_the_live_composer() {
    use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome};
    struct Source;
    impl ClipboardSource for Source {
        fn probe(&self) -> PasteProbeOutcome {
            png(850)
        }
    }
    let mut chat = Chat::new();
    chat.shared
        .set_clipboard_source(std::sync::Arc::new(Source));
    chat.refuse_image();
    chat.ctrl('l');
    chat.key(KeyCode::Char('i'));
    chat.key(KeyCode::Char('p'));
    chat.ctrl('v');
    let first = chat.shared.paste_probe_rx.lock().unwrap().take().unwrap();
    chat.key(KeyCode::Esc);
    chat.key(KeyCode::Char('p'));
    first.apply(
        &mut chat.editor,
        &mut chat.model,
        first.receiver.recv().unwrap(),
    );
    assert!(chat.menu().contains("640×12000"));
    chat.ctrl('v');
    let second = chat.shared.paste_probe_rx.lock().unwrap().take().unwrap();
    second.apply(
        &mut chat.editor,
        &mut chat.model,
        second.receiver.recv().unwrap(),
    );
    assert!(chat.menu().contains("850×12000"));
    chat.key(KeyCode::Esc);
    chat.key(KeyCode::Char('r'));
    let retried = chat.outgoing();
    assert_eq!(retried[0].attempt, Some(2));
    assert_eq!(
        retried[0].images.as_ref().unwrap()[0].token_ordinal,
        Some(1)
    );
    assert_eq!(chat.editor.text(), "C");
    assert!(chat.model.image_chips().is_empty());
    assert!(chat.model.has_draft_stash());
}

#[test]
fn changing_model_for_a_cross_window_image_keeps_the_original_address() {
    let mut chat = Chat::new();
    let id = chat.refuse_image();
    chat.ctrl('l');
    let menu = chat.menu();
    assert!(menu.lines().next().unwrap().contains("#1"));
    assert!(menu.contains("STORE_UNAVAILABLE"));
    chat.key(KeyCode::Char('m'));
    let actions = chat.outgoing();
    assert_eq!(actions.len(), 1);
    let picker = &actions[0];
    assert_eq!(picker.r#type, "submission-model");
    assert_eq!(picker.submission_id.as_ref(), Some(&id));
    assert_eq!(picker.attempt, Some(1));
    assert!(picker.request_id.is_some() && picker.request_id.as_ref() != Some(&id));
    assert!(picker.line.is_none());
    assert_eq!(chat.model.draft_restore_count(), 1);
    assert_eq!(chat.editor.text(), "C");
    chat.ctrl('s');
    assert_eq!(chat.editor.text(), "A");
    chat.ctrl('s');
    assert_eq!(chat.editor.text(), "C");
}

#[test]
fn editing_a_failed_command_cannot_retarget_it_or_execute_on_save() {
    let mut chat = Chat::new();
    let id = chat.prepare("/btw B");
    chat.text_receipt(&id, 1, "not-accepted");
    chat.ctrl('l');
    chat.key(KeyCode::Char('e'));
    chat.key(KeyCode::Home);
    chat.key(KeyCode::Char('!'));
    chat.key(KeyCode::Enter);
    assert!(chat.menu().contains("保留原命令名"));
    chat.key(KeyCode::Esc);
    assert!(chat.outgoing().is_empty());
    chat.key(KeyCode::Char('r'));
    let retry = chat.outgoing();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].line.as_deref(), Some("/btw B"));
    assert_eq!(retry[0].attempt, Some(2));
    chat.check_a_c();
}

#[test]
fn retry_uses_current_command_focus_without_typing_into_c() {
    let mut chat = Chat::new();
    let id = chat.prepare("/resume");
    chat.text_receipt(&id, 1, "not-accepted");
    chat.control(
        "commands",
        json!({"version": 1, "commands": [
            {"name":"resume","description":"resume","takesOverInput":true}
        ]}),
    );
    chat.ctrl('l');
    chat.key(KeyCode::Char('r'));
    let retry = chat.outgoing();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].line.as_deref(), Some("/resume"));
    assert_eq!(retry[0].attempt, Some(2));
    chat.key(KeyCode::Char('z'));
    assert_eq!(chat.editor.text(), "C");
    chat.control("resume_picker", json!({"sessions":[]}));
    assert_eq!(chat.model.take_pending_picker_query().as_deref(), Some("z"));
    assert!(chat.model.has_draft_stash());
}

#[test]
fn rejected_shell_does_not_claim_a_new_image_with_the_same_number() {
    let mut chat = Chat::new();
    chat.editor.insert_str("A");
    chat.ctrl('c');
    chat.editor.insert_str("!ls ");
    chat.chip(640);
    let submitted = composer_submit_action(&mut chat.editor, &mut chat.model).unwrap();
    assert_eq!(submitted.command.as_deref(), Some("ls"));
    assert_eq!(chat.editor.text(), "[Image #1] ");
    let original = chat.model.image_chips()[0].data_b64.clone();
    chat.editor.set_text("");
    chat.model.clear_image_chips();
    chat.chip(800);
    let newer = chat.model.image_chips()[0].data_b64.clone();
    assert_ne!(newer, original);
    assert_eq!(chat.editor.text(), "[Image #1] ");
    chat.control("shell-submit-rejected", json!({
        "submissionId":submitted.submission_id, "attempt":1, "instance":"owner", "reason":"denied"
    }));
    assert!(!chat.model.consume_draft_restore(&mut chat.editor));
    assert_eq!(chat.model.image_chips()[0].data_b64, newer);
    assert_eq!(chat.model.draft_restore_count(), 1);
    chat.ctrl('s');
    assert_eq!(chat.editor.text(), "A");
    chat.ctrl('s');
    assert_eq!(chat.model.image_chips()[0].data_b64, newer);
}

#[test]
fn rejected_shell_retains_the_real_anchor_selection_and_fold_without_running_it() {
    let mut chat = Chat::new();
    chat.editor.insert_str("!echo '[Image #1]' ");
    handle_paste(&"lines\n".repeat(120), &mut chat.editor, &mut chat.model);
    chat.chip(30);
    let text = chat.editor.text().to_owned();
    let ranges = chat
        .editor
        .elements()
        .iter()
        .map(|e| e.range.clone())
        .collect::<Vec<_>>();
    assert_eq!(ranges.len(), 2);
    chat.editor.set_cursor(2);
    chat.editor.set_selection(4, 2);
    let submitted = composer_submit_action(&mut chat.editor, &mut chat.model).unwrap();
    assert!(
        submitted
            .command
            .as_deref()
            .unwrap()
            .contains("'[Image #1]'")
    );
    chat.control("shell-submit-rejected", json!({
        "submissionId":submitted.submission_id, "attempt":1, "instance":"owner", "reason":"denied"
    }));
    assert!(chat.model.consume_draft_restore(&mut chat.editor));
    assert_eq!(chat.editor.text(), text);
    assert_eq!(
        chat.editor
            .elements()
            .iter()
            .map(|e| e.range.clone())
            .collect::<Vec<_>>(),
        ranges
    );
    assert_eq!(chat.editor.selection_range(), Some(2..4));
    assert_eq!(chat.editor.cursor(), 2);
    assert!(chat.outgoing().is_empty());
}

#[test]
fn two_refusals_settle_out_of_order_and_retry_keeps_each_original_row() {
    let mut chat = Chat::new();
    let first = chat.prepare("first");
    let second = composer_submit_action(&mut chat.editor, &mut chat.model)
        .unwrap()
        .submission_id
        .unwrap();
    chat.key(KeyCode::Char('D'));
    chat.text_receipt(&second, 1, "not-accepted");
    chat.text_receipt(&first, 1, "not-accepted");
    chat.ctrl('l');
    assert!(chat.menu().lines().any(|line| line == "C"));
    chat.key(KeyCode::Down);
    assert!(chat.menu().lines().any(|line| line == "first"));
    chat.key(KeyCode::Char('r'));
    let sent = chat.outgoing();
    assert_eq!(sent[0].submission_id.as_ref(), Some(&first));
    chat.text_receipt(&first, 2, "not-accepted");
    chat.ctrl('l');
    let same = chat.menu();
    assert!(same.starts_with("1/3"), "{same}");
    assert!(same.lines().any(|line| line == "C"));
    chat.key(KeyCode::Down);
    let next = chat.menu();
    assert!(next.starts_with("2/3"), "{next}");
    assert!(next.lines().any(|line| line == "first"));
    chat.key(KeyCode::Esc);
    assert_eq!(chat.editor.text(), "D");
    assert!(chat.model.has_draft_stash());
}

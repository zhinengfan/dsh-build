//! repair regressions.
//!
//! durable human messages supply recall. Receipts settle or restore drafts.
//! a body `/` or `$` token under the cursor owns a skills-only menu even
//! after a head command/skill token, and only that body token is replaced.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use std::sync::Arc;

use dsh_build_tui::SharedState;
use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome, ProbeImage};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{
    TimelineModel, command_menu_enter, command_menu_tab, composer_submit_action, handle_key,
};

fn ev(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn catalog(model: &mut TimelineModel) {
    model.apply(&ev(
        "commands",
        json!({ "version": 1, "commands": [
            { "name": "goal", "description": "goal cmd", "input": { "hint": "objective" } },
            { "name": "config", "description": "settings" }
        ]}),
    ));
    model.apply(&ev(
        "skills",
        json!({ "version": 1, "skills": [
            { "name": "review", "description": "评审改动" },
            { "name": "demo", "description": "技能 demo" }
        ]}),
    ));
}

fn menu_text(model: &TimelineModel) -> String {
    model
        .command_menu_lines(12)
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn submit_command(text: &str) -> (TimelineModel, xai_ratatui_textarea::TextArea, String) {
    let mut model = TimelineModel::new();
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str(text);
    model.update_command_menu(textarea.text());
    let action = composer_submit_action(&mut textarea, &mut model).expect("command submit");
    assert_eq!(action.r#type, "command-submit");
    let id = action.submission_id.expect("submission id");
    (model, textarea, id)
}

fn receipt(acceptance: &str, id: &str, submitted: bool, restore: bool) -> PresentationEvent {
    ev(
        "submission-receipt",
        json!({
            "submissionId": id,
            "acceptance": acceptance,
            "reason": "lookup failed",
            "restore": restore,
            "submitted": submitted,
        }),
    )
}

#[test]
fn delivered_skill_prompt_is_recallable_and_commands_are_not() {
    // The inbox receipt can precede delivery, including for a native skill.
    let (mut model, _textarea, id) = submit_command("/review");
    assert!(
        model.prompt_history().is_empty(),
        "not recorded before receipt"
    );
    model.apply(&receipt("accepted", &id, true, false));
    assert!(model.prompt_history().is_empty());
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "/review" }),
    ));
    assert_eq!(model.prompt_history(), ["/review"]);
    assert_eq!(model.history_open_newest().as_deref(), Some("/review"));

    // Duplicate receipt cannot duplicate history (pending copy is consumed).
    model.apply(&receipt("accepted", &id, true, false));
    assert_eq!(model.prompt_history(), ["/review"]);

    // A true registered command only settles the receipt.
    let (mut model, _textarea, id) = submit_command("/config");
    model.apply(&receipt("accepted", &id, false, false));
    assert!(model.prompt_history().is_empty());

    // A true unknown command is not a prompt either.
    let (mut model, _textarea, id) = submit_command("/nope");
    model.apply(&receipt("unknown", &id, false, true));
    assert!(model.prompt_history().is_empty());
}

#[test]
fn lookup_failure_restores_only_into_the_original_empty_draft() {
    let (mut model, mut textarea, id) = submit_command("/reviewer");
    model.apply(&receipt("not-accepted", &id, true, true));
    // The user already started a newer draft before the receipt was consumed.
    textarea.set_text("newer draft");
    model.sync_composer_after_edit(&textarea);
    let before = textarea.text().to_string();
    assert!(
        !model.consume_text_submit_restore(&mut textarea),
        "newer draft is never overwritten"
    );
    assert_eq!(textarea.text(), before, "newer draft kept");
    assert!(model.prompt_history().is_empty());

    // The empty-composer path still restores the exact original draft.
    let (mut model, mut textarea, id) = submit_command("/reviewer");
    model.apply(&receipt("not-accepted", &id, true, true));
    assert!(model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "/reviewer");
}

#[test]
fn image_skill_receipts_settle_the_draft_without_recording_history() {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(24, 12),
        }),
    ])));
    let mut model = TimelineModel::new();
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    textarea.set_cursor(0);
    textarea.insert_str("/review ");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let action =
        composer_submit_action(&mut textarea, &mut model).expect("command submit with image");
    assert_eq!(action.r#type, "command-submit");
    let id = action.submission_id.expect("id");
    assert_eq!(model.pending_image_submit_count(), 1);
    assert!(model.prompt_history().is_empty());

    model.apply(&ev(
        "image-submit-accepted",
        json!({ "submissionId": id, "submitted": true }),
    ));
    assert_eq!(model.pending_image_submit_count(), 0);
    assert!(model.prompt_history().is_empty());

    // A newer draft still wins over the rejected draft and chip restore.
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(24, 12),
        }),
    ])));
    let mut model = TimelineModel::new();
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    textarea.set_cursor(0);
    textarea.insert_str("/review ");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let action = composer_submit_action(&mut textarea, &mut model).expect("submit");
    let id = action.submission_id.unwrap();
    model.apply(&ev(
        "image-submit-rejected",
        json!({ "submissionId": id, "reason": "lookup unavailable" }),
    ));
    assert!(model.prompt_history().is_empty());
    textarea.set_text("newer draft");
    model.sync_composer_after_edit(&textarea);
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "newer draft");
    assert!(model.history_open_newest().is_none());
}

#[test]
fn image_receipt_restore_false_settles_without_restoring_the_draft() {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(16, 8),
        }),
    ])));
    let mut model = TimelineModel::new();
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    textarea.set_cursor(0);
    textarea.insert_str("/review ");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let action = composer_submit_action(&mut textarea, &mut model).expect("submit");
    let id = action.submission_id.unwrap();
    assert_eq!(model.pending_image_submit_count(), 1);
    model.apply(&ev(
        "image-submit-rejected",
        json!({ "submissionId": id, "reason": "redacted", "restore": false }),
    ));
    assert_eq!(model.pending_image_submit_count(), 0);
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "restore:false must not put the raw pending text back"
    );
    assert!(textarea.text().is_empty());
}

#[test]
fn body_sigil_after_head_command_owns_the_skills_only_menu() {
    let mut model = TimelineModel::new();
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/goal 请用 /rev");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let text = menu_text(&model);
    assert!(model.menu_open(), "{text}");
    assert!(text.contains("/review"), "body / offers skills: {text}");
    assert!(
        !text.contains("/goal"),
        "head command is not the menu target: {text}"
    );

    // Tab replaces only the body token; head text and UTF-8 survive, no send.
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/goal 请用 /review");
    assert_eq!(textarea.cursor(), "/goal 请用 /review".len());
    assert!(!model.menu_open());

    // Enter submits the command as typed. Tab is the body completion action.
    let mut model = TimelineModel::new();
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/goal 请用 /rev");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let action = command_menu_enter(&mut textarea, &mut model).expect("command submits");
    assert_eq!(action.line.as_deref(), Some("/goal 请用 /rev"));
}

#[test]
fn body_dollar_and_head_skill_keep_the_head_token_intact() {
    for head in ["$demo", "/review"] {
        let mut model = TimelineModel::new();
        catalog(&mut model);
        let mut textarea = xai_ratatui_textarea::TextArea::new();
        textarea.insert_str(&format!("{head} 请用 $rev 好"));
        let cursor = head.len() + " 请用 $rev".len();
        textarea.set_cursor(cursor);
        model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
        assert!(model.menu_open(), "head={head}");
        let text = menu_text(&model);
        assert!(text.contains("/review"), "head={head}: {text}");
        assert!(!text.contains("/demo"), "head={head}: {text}");

        command_menu_tab(&mut textarea, &mut model);
        assert_eq!(
            textarea.text(),
            format!("{head} 请用 /review 好"),
            "$ inserts /name and leaves prefix/suffix"
        );
        assert_eq!(textarea.cursor(), head.len() + " 请用 /review".len());
    }
}

#[test]
fn cursor_on_head_opens_completion_but_ordinary_arguments_do_not() {
    let mut model = TimelineModel::new();
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/goal 请用 /rev");
    // Cursor inside the head command token.
    textarea.set_cursor(3);
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let text = menu_text(&model);
    assert!(text.contains("/goal"), "head command menu: {text}");
    assert!(!text.contains("/review"), "body skill not targeted: {text}");

    // Cursor on ordinary argument text (before the body sigil).
    textarea.set_cursor("/goal 请用".len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let text = menu_text(&model);
    assert!(!model.menu_open(), "no menu in arguments: {text}");
    assert!(!text.contains("/review"), "body skill not targeted: {text}");

    // Enter on the head path keeps the established command-submit behavior.
    textarea.set_cursor(5);
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let action = command_menu_enter(&mut textarea, &mut model);
    let action = action.expect("head command submit");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/goal 请用 /rev"));
}

#[test]
fn body_token_after_head_stays_tight_and_url_safe() {
    let mut model = TimelineModel::new();
    catalog(&mut model);
    for text in [
        "/goal 请用/rev",
        "/goal https://example.test",
        "/goal 请用 $",
    ] {
        model.update_command_menu_at_cursor(text, text.len());
        let dump = menu_text(&model);
        // Tight `/` is not a body token; URL slash is not a token; a bare body
        // `$` is a body token and therefore a skills-only menu.
        if text.ends_with('$') {
            assert!(
                dump.contains("/review") && !dump.contains("/goal"),
                "{text}: {dump}"
            );
        } else {
            assert!(!model.menu_open(), "{text}: {dump}");
        }
    }
}


struct FixedClipboardSource {
    outcomes: std::sync::Mutex<Vec<PasteProbeOutcome>>,
}

impl FixedClipboardSource {
    fn new(outcomes: Vec<PasteProbeOutcome>) -> Self {
        Self {
            outcomes: std::sync::Mutex::new(outcomes),
        }
    }
}

impl ClipboardSource for FixedClipboardSource {
    fn probe(&self) -> PasteProbeOutcome {
        let mut outcomes = self.outcomes.lock().unwrap();
        if outcomes.is_empty() {
            PasteProbeOutcome::Empty
        } else {
            outcomes.remove(0)
        }
    }
}

fn press_ctrl_v(
    shared: &SharedState,
    textarea: &mut xai_ratatui_textarea::TextArea,
    model: &mut TimelineModel,
) {
    handle_key(
        &KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
        shared,
        textarea,
        model,
    );
    let rx = shared
        .paste_probe_rx
        .lock()
        .unwrap()
        .take()
        .expect("Ctrl+V spawns a probe");
    let outcome = rx.receiver.recv().expect("fixture probe answers");
    rx.apply(textarea, model, outcome);
}

fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D]);
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    bytes
}

//
// A command-shaped native-skill image submission records no history at submit
// time; its receipt is the history source. Once the authoritative
// session identity changes, that unowned old-session pending copy must not be
// settled into the new session: neither a marked accept (history) nor a
// marked reject (history + draft restore). Same-identity receipts keep their
// existing semantics (covered by the tests above).

fn chat_start(session_id: &str) -> PresentationEvent {
    ev(
        "chat_start",
        json!({ "sessionId": session_id, "cwd": "/tmp/w" }),
    )
}

fn session_reset(session_id: &str) -> PresentationEvent {
    ev(
        "session_reset",
        json!({ "sessionId": session_id, "generation": 2 }),
    )
}

fn submit_command_in(
    session_id: &str,
    text: &str,
) -> (TimelineModel, xai_ratatui_textarea::TextArea, String) {
    let mut model = TimelineModel::new();
    model.apply(&chat_start(session_id));
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str(text);
    model.update_command_menu(textarea.text());
    let action = composer_submit_action(&mut textarea, &mut model).expect("command submit");
    assert_eq!(action.r#type, "command-submit");
    let id = action.submission_id.expect("submission id");
    (model, textarea, id)
}

fn submit_skill_image(
    session_id: &str,
) -> (
    TimelineModel,
    xai_ratatui_textarea::TextArea,
    String,
    String,
) {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(24, 12),
        }),
    ])));
    let mut model = TimelineModel::new();
    model.apply(&chat_start(session_id));
    catalog(&mut model);
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    textarea.set_cursor(0);
    textarea.insert_str("/review ");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let raw = textarea.text().to_string();
    let action =
        composer_submit_action(&mut textarea, &mut model).expect("command submit with image");
    assert_eq!(action.r#type, "command-submit");
    let id = action.submission_id.expect("submission id");
    assert!(model.prompt_history().is_empty());
    (model, textarea, id, raw)
}

#[test]
fn text_receipt_replay_after_session_switch_is_a_noop() {
    let (mut model, mut textarea, id) = submit_command_in("s1", "/review");
    model.apply(&session_reset("s2"));
    model.apply(&receipt("accepted", &id, true, false));
    assert!(
        model.prompt_history().is_empty(),
        "a pre-switch text receipt must not seed the new session's history"
    );
    assert!(
        !model.consume_text_submit_restore(&mut textarea),
        "a pre-switch text receipt must not restore the old draft"
    );
    assert_eq!(textarea.text(), "");
}

#[test]
fn late_image_accept_after_session_switch_does_not_seed_new_history() {
    let (mut model, _textarea, id, raw) = submit_skill_image("s1");
    model.apply(&session_reset("s2"));
    model.apply(&ev("image-submit-accepted", json!({ "submissionId": id })));
    assert!(
        model.prompt_history().is_empty(),
        "accepted old-session image receipt leaked {:?} into the new session (raw={raw:?})",
        model.prompt_history()
    );
    assert_eq!(model.pending_image_submit_count(), 0);
}

#[test]
fn image_reject_queued_before_session_switch_waits_for_its_owner() {
    let (mut model, mut textarea, id, raw) = submit_skill_image("s1");
    // The reject settles while s1 is still current and queues an editable
    // recovery; the switch lands before the frame-top restore consumes it.
    model.apply(&ev(
        "image-submit-rejected",
        json!({ "submissionId": id, "reason": "lookup unavailable" }),
    ));
    model.apply(&session_reset("s2"));
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "a pre-switch reject must not rebuild the old draft in the new session"
    );
    assert_eq!(textarea.text(), "");
    assert!(model.prompt_history().is_empty());
    assert_eq!(model.pending_image_submit_count(), 0);

    // The queued recovery is addressed to s1, so returning to the source
    // applies it instead of silently losing the user's editable draft.
    model.apply(&session_reset("s1"));
    assert!(
        model.consume_draft_restore(&mut textarea),
        "returning to the owner session applies its queued recovery"
    );
    assert_eq!(textarea.text(), raw);
    assert_eq!(model.image_chips().len(), 1);
}

#[test]
fn same_session_image_reject_restore_still_rebuilds_immediately() {
    let (mut model, mut textarea, id, raw) = submit_skill_image("s1");
    model.apply(&ev(
        "image-submit-rejected",
        json!({ "submissionId": id, "reason": "lookup unavailable" }),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), raw);
    assert_eq!(model.image_chips().len(), 1);
    assert!(model.prompt_history().is_empty());
}

#[test]
fn late_image_reject_after_session_switch_does_not_restore_or_record() {
    let (mut model, mut textarea, id, raw) = submit_skill_image("s1");
    model.apply(&session_reset("s2"));
    model.apply(&ev(
        "image-submit-rejected",
        json!({ "submissionId": id, "reason": "lookup unavailable" }),
    ));
    let restored = model.consume_draft_restore(&mut textarea);
    assert!(
        !restored && model.prompt_history().is_empty(),
        "old-session image reject must not restore/record: restored={restored} text={:?} history={:?} raw={raw:?}",
        textarea.text(),
        model.prompt_history()
    );
    assert_eq!(textarea.text(), "");
    assert_eq!(model.pending_image_submit_count(), 0);
}

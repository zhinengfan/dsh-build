//! History- TUI fixes:
//!
//! a rejected submission's restore copy survives a `session_reset`
//!   (same batch and reverse order), is addressed to its source session, and
//!   never overwrites a newer draft or leaks into the other session;
//! a rejected `!command` restores the whole draft (text + image chip
//!   metadata) even though the shell submit deliberately left the chips in
//!   the composer; genuine new input still wins;
//! entering Minimal closes an invisible Block Viewer and gives the
//!   keyboard back to the composer.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome, ProbeImage};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{SharedState, TimelineModel, handle_key};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn line_text(line: &ratatui::text::Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn event(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn drain_actions(shared: &SharedState) -> Vec<dsh_build_tui::TuiAction> {
    shared.sink.lock().unwrap().drain()
}

fn enter_session(model: &mut TimelineModel, session: &str, generation: u64) {
    model.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    ));
}

/// Submit the current composer as a text prompt and return the submission id
/// the host would echo back.
fn submit_text(
    shared: &SharedState,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    text: &str,
) -> String {
    textarea.set_text(text);
    model.sync_composer_after_edit(textarea);
    handle_key(&key(KeyCode::Enter), shared, textarea, model);
    let actions = drain_actions(shared);
    assert_eq!(actions.len(), 1, "one submit action for {text:?}");
    actions[0]
        .submission_id
        .clone()
        .expect("text/image submits carry a submissionId")
}

fn text_receipt(model: &mut TimelineModel, submission_id: &str, acceptance: &str, reason: &str) {
    model.apply(&control(
        kind::SUBMISSION_RECEIPT,
        json!({
            "submissionId": submission_id,
            "acceptance": acceptance,
            "reason": reason,
        }),
    ));
}

/// Minimal PNG header (signature + IHDR); enough for the paste dimension probe.
fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D]);
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&width.to_be_bytes());
    v.extend_from_slice(&height.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    v
}

#[derive(Default)]
struct FixedClipboardSource {
    outcomes: std::sync::Mutex<Vec<PasteProbeOutcome>>,
}

impl FixedClipboardSource {
    fn new(outcomes: Vec<PasteProbeOutcome>) -> Arc<Self> {
        Arc::new(Self {
            outcomes: std::sync::Mutex::new(outcomes),
        })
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

fn press_ctrl_v(shared: &SharedState, textarea: &mut TextArea, model: &mut TimelineModel) {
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
        .expect("Ctrl+V must spawn a probe");
    let outcome = rx.receiver.recv().expect("fixture probe must answer");
    rx.apply(textarea, model, outcome);
}

fn set_capability(model: &mut TimelineModel, capability: &str) {
    model.apply(&control(
        kind::MODEL_DETAIL,
        json!({ "capability": capability }),
    ));
}

fn image_enabled(shared: &mut SharedState, model: &mut TimelineModel) {
    set_capability(model, "supported");
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        },
    )]));
}


#[test]
fn text_receipt_and_session_reset_keep_the_draft_for_switch_back() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    let id = submit_text(&shared, &mut model, &mut textarea, "hello world");
    assert_eq!(textarea.text(), "");
    // Same-batch order: receipt first, then the reset that changes sessions.
    text_receipt(
        &mut model,
        &id,
        "not-accepted",
        "session switch in progress",
    );
    enter_session(&mut model, "s2", 2);

    assert!(
        !model.consume_text_submit_restore(&mut textarea),
        "the source session's copy must not land in the new session"
    );
    assert_eq!(textarea.text(), "");

    enter_session(&mut model, "s1", 3);
    assert!(
        model.consume_text_submit_restore(&mut textarea),
        "switching back must restore the rejected source draft"
    );
    assert_eq!(textarea.text(), "hello world");
}

#[test]
fn reset_before_receipt_still_keeps_the_pending_copy_for_switch_back() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    let id = submit_text(&shared, &mut model, &mut textarea, "reverse order");
    // Reverse order: the reset is applied before the late receipt.
    enter_session(&mut model, "s2", 2);
    text_receipt(&mut model, &id, "not-accepted", "late rejection");
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "");

    enter_session(&mut model, "s1", 3);
    assert!(model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "reverse order");
}

#[test]
fn late_side_question_waits_for_its_source_editor_to_be_empty() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    let line = "/btw original question";
    let id = submit_text(&shared, &mut model, &mut textarea, line);
    enter_session(&mut model, "s2", 2);
    model.apply(&control(
        kind::SUBMISSION_RECEIPT,
        json!({ "submissionId": id, "acceptance": "not-accepted" }),
    ));
    assert!(!model.consume_draft_restore(&mut textarea));
    enter_session(&mut model, "s1", 3);
    textarea.set_text("my newer draft");
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "my newer draft");
    textarea.set_text("");
    handle_key(
        &KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        textarea.text().is_empty(),
        "only the owner can explicitly move the line"
    );
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), line);
    assert!(!model.consume_draft_restore(&mut textarea));
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert!(
        drain_actions(&shared).is_empty(),
        "restoring /btw never sends it"
    );
}

#[test]
fn same_session_reset_does_not_invalidate_the_rejected_draft() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    let id = submit_text(&shared, &mut model, &mut textarea, "rollback draft");
    text_receipt(&mut model, &id, "not-accepted", "residual action");
    // A rollback announces the same session id; it must not push the draft
    // revision past the pending copy.
    enter_session(&mut model, "s1", 2);
    assert!(model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "rollback draft");
}

#[test]
fn newer_draft_is_never_overwritten_by_a_cross_session_restore() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    let id = submit_text(&shared, &mut model, &mut textarea, "old rejected draft");
    text_receipt(&mut model, &id, "not-accepted", "switch");
    enter_session(&mut model, "s2", 2);
    textarea.set_text("newer draft in s2");
    model.sync_composer_after_edit(&mut textarea);

    enter_session(&mut model, "s1", 3);
    assert!(
        !model.consume_text_submit_restore(&mut textarea),
        "the newer draft wins over the parked copy"
    );
    assert_eq!(textarea.text(), "newer draft in s2");
}

#[test]
fn accepted_receipt_after_a_switch_never_restores_or_writes_the_new_session() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    let id = submit_text(&shared, &mut model, &mut textarea, "accepted earlier");
    enter_session(&mut model, "s2", 2);
    text_receipt(&mut model, &id, "accepted", "");
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "");

    enter_session(&mut model, "s1", 3);
    assert!(
        !model.consume_text_submit_restore(&mut textarea),
        "an accepted submission has nothing to restore"
    );
    assert_eq!(textarea.text(), "");
}

#[test]
fn input_freeze_defers_a_restore_until_the_lock_releases() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    let id = submit_text(&shared, &mut model, &mut textarea, "frozen draft");
    model.apply(&control(
        "input_lock",
        json!({ "requestId": "freeze-1", "reason": "switch" }),
    ));
    text_receipt(&mut model, &id, "not-accepted", "switch");
    assert!(
        !model.consume_text_submit_restore(&mut textarea),
        "a frozen composer is owned by the transition"
    );
    assert_eq!(textarea.text(), "");

    model.apply(&control("input_unlock", json!({ "requestId": "freeze-1" })));
    assert!(model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "frozen draft");
}


#[test]
fn image_receipt_and_session_reset_restore_text_and_chips_on_switch_back() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("see ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 1);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0]
        .submission_id
        .clone()
        .expect("image submit carries an id");
    assert_eq!(textarea.text(), "");
    assert_eq!(model.image_chips().len(), 0, "submit drains the chips");

    // Reset before the rejection, then reject: the source copy waits.
    enter_session(&mut model, "s2", 2);
    model.apply(&control(
        kind::IMAGE_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "rejected: switch" }),
    ));
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "");

    enter_session(&mut model, "s1", 3);
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "see [Image #1] ");
    let chips = model.image_chips();
    assert_eq!(chips.len(), 1, "chip metadata is rebuilt, not literal text");
    assert_eq!(chips[0].display_number, 1);
    assert_eq!(chips[0].media_type, "image/png");
    assert!(!chips[0].data_b64.is_empty());
}

#[test]
fn chip_only_late_receipt_restores_only_chips_on_switch_back() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("see ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0]
        .submission_id
        .clone()
        .expect("image submit carries an id");

    // Reset (and a switch) before the degraded rejection: the source copy must
    // survive and stay addressed to s1.
    enter_session(&mut model, "s2", 2);
    model.apply(&control(
        kind::IMAGE_SUBMIT_REJECTED,
        json!({
            "submissionId": id,
            "reason": "attachments store unavailable",
            "restoreText": false,
            "notice": false,
        }),
    ));
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "");

    enter_session(&mut model, "s1", 3);
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "[Image #1]",
        "only the unsent chip anchors come back; sent prose does not"
    );
    assert_eq!(model.image_chips().len(), 1, "chip metadata is rebuilt");
    assert!(model.paste_notice_text().is_none(), "no duplicate notice");
}

#[test]
fn shell_rejection_and_reset_keep_the_draft_for_the_source_session() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    textarea.set_text("!ls -la");
    model.sync_composer_after_edit(&mut textarea);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0]
        .submission_id
        .clone()
        .expect("shell submit carries an id");
    assert_eq!(textarea.text(), "");

    model.apply(&control(
        kind::SHELL_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "rejected: switch" }),
    ));
    enter_session(&mut model, "s2", 2);
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "");

    enter_session(&mut model, "s1", 3);
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "!ls -la");
}

#[test]
fn rejected_shell_restores_the_full_draft_with_preserved_image_chips() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("!ls ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "!ls [Image #1] ");
    assert_eq!(model.image_chips().len(), 1);

    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "shell-execute");
    let id = actions[0].submission_id.clone().expect("shell id");
    // keeps the chip-only remainder in the composer.
    assert_eq!(textarea.text(), "[Image #1] ");
    assert_eq!(model.image_chips().len(), 1);

    model.apply(&control(
        kind::SHELL_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "rejected: duplicate command" }),
    ));
    assert!(
        model.consume_draft_restore(&mut textarea),
        "the preserved chip leftover is the same draft, not newer input"
    );
    assert_eq!(textarea.text(), "!ls [Image #1] ");
    assert_eq!(textarea.elements().len(), 1, "the chip is rebuilt once");
    let chips = model.image_chips();
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].display_number, 1);
    assert_eq!(chips[0].media_type, "image/png");
}

#[test]
fn rejected_shell_keeps_new_input_and_its_attachment() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("!cat file ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0].submission_id.clone().expect("shell id");

    model.apply(&control(
        kind::SHELL_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "rejected" }),
    ));
    // The user starts a genuinely new draft next to the preserved chip.
    handle_key(&key(KeyCode::Char('n')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('o')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('t')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    let newer = textarea.text().to_string();
    assert!(newer.contains("note"), "new input landed: {newer:?}");
    assert_eq!(model.image_chips().len(), 1, "the attachment is kept");

    assert!(
        !model.consume_draft_restore(&mut textarea),
        "the rejected shell draft must not overwrite the newer input"
    );
    assert_eq!(textarea.text(), newer);
    assert_eq!(model.image_chips().len(), 1, "chip metadata is untouched");
}


#[test]
fn minimal_switch_closes_an_open_block_viewer_and_restores_typing() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    model.apply(&event(
        1,
        kind::USER_MESSAGE,
        json!({ "text": "viewer source" }),
    ));
    model.fullscreen_mut().toggle_focus();
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    assert!(model.presentation().viewer().is_some());
    assert!(model.modal_overlay_open());

    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));

    assert!(
        model.presentation().viewer().is_none(),
        "Minimal cannot render the Viewer; it must not keep keyboard ownership"
    );
    assert!(!model.modal_overlay_open(), "no invisible modal survives");
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "x", "the composer gets the keyboard back");
}

// shell + preserved chip across reset/switch, and honest discard

#[test]
fn shell_with_preserved_chip_restores_across_switch_in_both_receipt_orders() {
    for reject_before_switch in [true, false] {
        let mut shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        enter_session(&mut model, "s1", 1);
        image_enabled(&mut shared, &mut model);

        textarea.set_text("!ls ");
        textarea.set_cursor(textarea.text().len());
        model.sync_composer_after_edit(&mut textarea);
        press_ctrl_v(&shared, &mut textarea, &mut model);
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        let actions = drain_actions(&shared);
        assert_eq!(actions[0].r#type, "shell-execute");
        let id = actions[0]
            .submission_id
            .clone()
            .expect("shell submit carries an id");
        assert_eq!(
            textarea.text(),
            "[Image #1] ",
            "shell submit keeps the chip leftover"
        );

        if reject_before_switch {
            model.apply(&control(
                kind::SHELL_SUBMIT_REJECTED,
                json!({ "submissionId": id, "reason": "rejected: test" }),
            ));
        }
        enter_session(&mut model, "s2", 2);
        if !reject_before_switch {
            model.apply(&control(
                kind::SHELL_SUBMIT_REJECTED,
                json!({ "submissionId": id, "reason": "rejected: test" }),
            ));
        }
        assert!(
            !model.consume_draft_restore(&mut textarea),
            "s2 must not receive s1's preserved-chip shell draft"
        );

        enter_session(&mut model, "s1", 3);
        assert!(
            model.consume_draft_restore(&mut textarea),
            "switch back restores the complete shell draft despite the reset ({reject_before_switch})"
        );
        assert_eq!(textarea.text(), "!ls [Image #1] ");
        assert_eq!(model.image_chips().len(), 1, "chip metadata is rebuilt");
        assert_eq!(
            textarea.elements().len(),
            1,
            "exactly one live image element"
        );

        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        let actions = drain_actions(&shared);
        assert_eq!(
            actions[0].r#type, "shell-execute",
            "the restored draft must be a shell command, not a phantom text submit"
        );
    }
}

#[test]
fn same_id_rollback_restores_shell_with_preserved_chip_in_both_receipt_orders() {
    for reject_before_reset in [true, false] {
        let mut shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        enter_session(&mut model, "s1", 1);
        image_enabled(&mut shared, &mut model);

        textarea.set_text("!ls ");
        textarea.set_cursor(textarea.text().len());
        model.sync_composer_after_edit(&mut textarea);
        press_ctrl_v(&shared, &mut textarea, &mut model);
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        let actions = drain_actions(&shared);
        let id = actions[0]
            .submission_id
            .clone()
            .expect("shell submit carries an id");

        if reject_before_reset {
            model.apply(&control(
                kind::SHELL_SUBMIT_REJECTED,
                json!({ "submissionId": id, "reason": "rejected: rollback" }),
            ));
        }
        // Same authoritative identity: a fork/rewind-style reset.
        enter_session(&mut model, "s1", 2);
        if !reject_before_reset {
            model.apply(&control(
                kind::SHELL_SUBMIT_REJECTED,
                json!({ "submissionId": id, "reason": "rejected: rollback" }),
            ));
        }

        assert!(
            model.consume_draft_restore(&mut textarea),
            "same-id rollback restores the shell draft with its chip"
        );
        assert_eq!(textarea.text(), "!ls [Image #1] ");
        assert_eq!(model.image_chips().len(), 1);
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        assert_eq!(drain_actions(&shared)[0].r#type, "shell-execute");
    }
}

#[test]
fn dead_chip_from_another_session_cannot_be_submitted_as_literal_text() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("!ls ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0]
        .submission_id
        .clone()
        .expect("shell submit carries an id");

    enter_session(&mut model, "s2", 2);
    assert_eq!(
        model.image_chips().len(),
        0,
        "genuine switch clears metadata"
    );
    assert_eq!(textarea.elements().len(), 1, "textarea element remains");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        drain_actions(&shared).is_empty(),
        "a dead chip must not become a literal [Image #N] text submit"
    );
    assert!(
        model
            .paste_notice_text()
            .is_some_and(|notice| notice.contains("图片草稿尚未恢复")),
        "the refusal is visible and localized"
    );
    model.apply(&control(
        kind::SHELL_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "late reject" }),
    ));

    enter_session(&mut model, "s1", 3);
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "!ls [Image #1] ");
}

#[test]
fn same_id_reset_keeps_an_unsubmitted_chip_draft_live() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("see ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 1);

    enter_session(&mut model, "s1", 2);
    // Real hosts re-push model_detail after a reset; the capability gate is
    // not the subject of this metadata-consistency test.
    set_capability(&mut model, "supported");
    assert_eq!(
        model.image_chips().len(),
        1,
        "same-id rollback keeps the live chip metadata"
    );
    assert_eq!(textarea.elements().len(), 1);

    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions[0].r#type, "submit");
    assert!(
        actions[0]
            .images
            .as_ref()
            .is_some_and(|images| images.len() == 1),
        "the live chip travels with the submit"
    );
}

#[test]
fn cross_session_new_draft_does_not_promise_up_history_recovery() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    let id = submit_text(&shared, &mut model, &mut textarea, "original draft");
    text_receipt(&mut model, &id, "not-accepted", "late rejection");
    enter_session(&mut model, "s2", 2);
    enter_session(&mut model, "s1", 3);

    textarea.set_text("newer draft");
    model.sync_composer_after_edit(&mut textarea);
    assert!(!model.consume_text_submit_restore(&mut textarea));
    let hint = line_text(&model.command_hint_line().expect("diverged restore hint"));
    assert!(
        hint.contains("原文未恢复"),
        "cross-session hint must not promise a missing ↑ history: {hint}"
    );
    assert!(
        !hint.contains("可从 ↑ 历史取回"),
        "same-session-only recovery claim leaked across the switch: {hint}"
    );
}

#[test]
fn late_image_reject_held_for_new_draft_is_visible() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("see ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0]
        .submission_id
        .clone()
        .expect("image submit carries an id");

    enter_session(&mut model, "s2", 2);
    model.apply(&control(
        kind::IMAGE_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "late reject" }),
    ));
    enter_session(&mut model, "s1", 3);
    textarea.set_text("newer draft");
    model.sync_composer_after_edit(&mut textarea);

    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "newer draft");
    assert!(
        model
            .paste_notice_text()
            .is_some_and(|notice| notice.contains("未回填")),
        "a deferred late image draft must be visible: {:?}",
        model.paste_notice_text()
    );
}


#[test]
fn shell_restore_does_not_overwrite_whitespace_only_new_input() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);

    textarea.set_text("!echo hi");
    model.sync_composer_after_edit(&mut textarea);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0]
        .submission_id
        .clone()
        .expect("shell submit carries an id");
    model.apply(&control(
        kind::SHELL_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "rejected: test" }),
    ));
    assert_eq!(model.draft_restore_count(), 1);

    for _ in 0..3 {
        handle_key(&key(KeyCode::Char(' ')), &shared, &mut textarea, &mut model);
    }
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "a whitespace-only draft is still the user's new input"
    );
    assert_eq!(
        textarea.text(),
        "   ",
        "whitespace is preserved byte-for-byte"
    );
    assert_eq!(
        model.draft_restore_count(),
        1,
        "the shell copy waits for an empty composer"
    );

    textarea.set_text("");
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "!echo hi");
}

#[test]
fn legacy_image_restore_does_not_overwrite_whitespace_only_new_input() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    enter_session(&mut model, "s1", 1);
    image_enabled(&mut shared, &mut model);

    textarea.set_text("see ");
    textarea.set_cursor(textarea.text().len());
    model.sync_composer_after_edit(&mut textarea);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    let id = actions[0]
        .submission_id
        .clone()
        .expect("image submit carries an id");
    model.apply(&control(
        kind::IMAGE_SUBMIT_REJECTED,
        json!({ "submissionId": id, "reason": "rejected: test" }),
    ));
    assert_eq!(model.draft_restore_count(), 1);

    for _ in 0..3 {
        handle_key(&key(KeyCode::Char(' ')), &shared, &mut textarea, &mut model);
    }
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "a whitespace-only draft wins over the legacy image copy"
    );
    assert_eq!(textarea.text(), "   ", "whitespace is preserved");
    assert_eq!(model.image_chips().len(), 0, "the old image is not rebuilt");
    assert_eq!(
        model.draft_restore_count(),
        1,
        "the rejected original still owns its image"
    );
    textarea.set_text("");
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(model.image_chips().len(), 1);
    assert_eq!(textarea.text(), "see [Image #1] ");
    assert_eq!(model.draft_restore_count(), 0);
}

#[test]
fn failed_target_switch_rollback_restores_the_source_draft_without_a_target_stash() {
    let mut model = TimelineModel::new();
    enter_session(&mut model, "source", 1);
    let mut textarea = TextArea::new();
    textarea.set_text("源会话草稿");
    model.sync_composer_after_edit(&mut textarea);

    // resume-apply captures the outgoing draft under the source session.
    model.capture_session_draft_for_switch(&textarea);

    // The target has no stash entry: the authoritative swap clears the
    // composer and manufactures nothing for the target.
    model.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": "target", "generation": 2, "sessionSwitch": true }),
    ));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "", "target session has no draft");

    // A failed target switch is repaired by the host rebinding to the source
    // with the same `sessionSwitch` flag: it must pop the source stash, not a
    // target one, and restore the original draft unchanged.
    model.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": "source", "generation": 2, "sessionSwitch": true }),
    ));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "源会话草稿",
        "rollback restores the original source draft"
    );
    assert!(
        !model.consume_switch_draft_restore(&mut textarea),
        "one authoritative swap per reset"
    );
}

//! native skill completion + head/body routing.
//!
//! Rust owns presentation only: the `skills` control event fills candidate
//! rows, but every head slash submit stays `command-submit` (with images when
//! present). The TS host resolves current commands first, then the current
//! user-invocable native skill, otherwise unknown.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use std::sync::Arc;

use dsh_build_tui::SharedState;
use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome, ProbeImage};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{
    TimelineModel, command_menu_enter, command_menu_tab, composer_submit_action, handle_key,
};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn commands_control(version: u64, commands: serde_json::Value) -> PresentationEvent {
    ev(
        u32::MAX,
        "commands",
        json!({ "version": version, "commands": commands }),
    )
    .with_control(true)
}

fn skills_control(version: u64, skills: serde_json::Value) -> PresentationEvent {
    ev(
        u32::MAX,
        "skills",
        json!({ "version": version, "skills": skills }),
    )
    .with_control(true)
}

fn menu_text(model: &TimelineModel) -> String {
    model
        .command_menu_lines(12)
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn head_slash_offers_commands_and_skills_and_a_command_wins_a_name_collision() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "config", "description": "设置" },
            { "name": "demo", "description": "命令 demo" },
        ]),
    ));
    model.apply(&skills_control(
        1,
        json!([
            { "name": "demo", "description": "技能 demo" },
            { "name": "review", "description": "评审改动" },
        ]),
    ));

    model.update_command_menu("/");
    let text = menu_text(&model);
    assert!(text.contains("/config"), "{text}");
    assert!(text.contains("/demo"), "{text}");
    assert!(text.contains("/review"), "{text}");
    assert!(text.contains("评审改动"), "skill description shown: {text}");
    assert!(
        text.contains("命令 demo") && !text.contains("技能 demo"),
        "registered command wins the duplicate name: {text}"
    );
    assert_eq!(
        text.matches("/demo").count(),
        1,
        "one row for the name: {text}"
    );
    assert_eq!(model.command_menu_rows(), 3);
}

#[test]
fn body_slash_and_dollar_offer_skills_only() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "config", "description": "设置" }]),
    ));
    model.apply(&skills_control(
        1,
        json!([{ "name": "review", "description": "评审改动" }]),
    ));

    model.update_command_menu("/");
    assert!(
        menu_text(&model).contains("/config"),
        "head / keeps commands"
    );

    model.update_command_menu("please /");
    let text = menu_text(&model);
    assert!(text.contains("/review"), "{text}");
    assert!(
        !text.contains("/config"),
        "no ordinary command mid-sentence: {text}"
    );

    model.update_command_menu("$");
    let text = menu_text(&model);
    assert!(text.contains("/review"), "head $ offers skills: {text}");
    assert!(
        !text.contains("/config"),
        "head $ never offers commands: {text}"
    );

    model.update_command_menu("please $");
    let text = menu_text(&model);
    assert!(text.contains("/review"), "body $ offers skills: {text}");
    assert!(
        !text.contains("/config"),
        "body $ never offers commands: {text}"
    );

    // Whitespace boundary: a spaced sigil wakes, a tightly attached one does
    // not. `//` and word/URL slashes stay ordinary text.
    for (text, expected) in [
        ("请用 /", true),
        ("请用 $", true),
        ("请用/", false),
        ("请用$", false),
        ("foo/bar", false),
        ("//config", false),
        ("https://example.test", false),
    ] {
        model.update_command_menu(text);
        assert_eq!(
            model.menu_open(),
            expected,
            "menu state for {text:?}: {}",
            menu_text(&model)
        );
    }

    // A skills-only trigger with no catalog does not open an empty menu that
    // would swallow the next Enter.
    let mut empty = TimelineModel::new();
    empty.update_command_menu("please /");
    assert!(!empty.menu_open());
}

#[test]
fn dollar_selection_replaces_only_the_cursor_token_and_preserves_utf8() {
    let mut model = TimelineModel::new();
    model.apply(&skills_control(
        1,
        json!([{ "name": "review", "description": "评审改动" }]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.set_text("请说 $rev 好");
    textarea.set_cursor("请说 $rev".len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    assert!(model.menu_open(), "body $ opens the skill menu");
    assert!(menu_text(&model).contains("/review"));
    assert!(
        model.slash_ghost(textarea.text()).is_none(),
        "$ ghost would show $skill while inserting /skill"
    );

    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "请说 /review 好");
    assert_eq!(textarea.cursor(), "请说 /review".len());
    assert!(!model.menu_open(), "skill acceptance closes the menu");
    let action = composer_submit_action(&mut textarea, &mut model).expect("ordinary submit");
    assert_eq!(action.r#type, "submit");
    assert_eq!(action.text.as_deref(), Some("请说 /review 好"));

    // Head `$` inserts the native `/name` form too; the next Enter is ordinary.
    let mut model = TimelineModel::new();
    model.apply(&skills_control(
        1,
        json!([{ "name": "review", "description": "评审改动" }]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("$rev");
    model.update_command_menu(textarea.text());
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/review");
    // Head `/name` stays a command-submit: the TS host resolves current
    // commands first, then the current native skill, otherwise unknown.
    let action = composer_submit_action(&mut textarea, &mut model).expect("host decides");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/review"));
}

#[test]
fn skill_row_enter_accepts_only_then_the_next_enter_submits() {
    let mut model = TimelineModel::new();
    model.apply(&skills_control(
        1,
        json!([{ "name": "review", "description": "评审改动" }]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/rev");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());

    assert!(
        command_menu_enter(&mut textarea, &mut model).is_none(),
        "accepting a skill never dispatches"
    );
    assert_eq!(textarea.text(), "/review");
    assert!(!model.menu_open());

    let action = composer_submit_action(&mut textarea, &mut model).expect("next Enter submits");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/review"));
}

#[test]
fn rust_keeps_command_submit_authority_for_collisions_and_unknown_names() {
    // The Rust cache is completion data only: a registered head command still
    // submits as a command, and a name it cannot classify stays a command
    // submit for the host's current command-first resolution.
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "demo", "description": "命令 demo" }]),
    ));
    model.apply(&skills_control(
        1,
        json!([{ "name": "demo", "description": "技能 demo" }]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/demo");
    model.update_command_menu(textarea.text());
    let action = command_menu_enter(&mut textarea, &mut model).expect("command submits");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/demo"));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/not-a-skill");
    model.update_command_menu(textarea.text());
    let action = composer_submit_action(&mut textarea, &mut model).expect("host decides");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/not-a-skill"));
}

#[test]
fn catalog_replacement_across_identities_replaces_old_rows() {
    let mut model = TimelineModel::new();
    model.apply(&skills_control(
        1,
        json!([{ "name": "alpha", "description": "旧目录" }]),
    ));
    model.update_command_menu("/");
    assert!(menu_text(&model).contains("/alpha"));

    // Same-Agent cwd / new-Agent scope arrives as a full replacement.
    model.apply(&skills_control(
        2,
        json!([{ "name": "beta", "description": "新目录" }]),
    ));
    let text = menu_text(&model);
    assert!(
        !text.contains("/alpha"),
        "old identity rows cleared: {text}"
    );
    assert!(text.contains("/beta"), "{text}");

    // An empty catalog is a real identity result: body skills-only menu closes.
    model.apply(&skills_control(3, json!([])));
    model.update_command_menu("please /");
    assert!(!model.menu_open());
}

#[test]
fn command_submit_with_an_image_chip_is_recoverable_until_the_host_decides() {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    ])));
    let mut model = TimelineModel::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 1);
    assert!(textarea.text().contains("[Image #1]"));

    // Put the command-shaped line before the chip.
    textarea.set_cursor(0);
    textarea.insert_str("/demo ");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let action = composer_submit_action(&mut textarea, &mut model).expect("command submit");
    assert_eq!(action.r#type, "command-submit");
    let submission_id = action.submission_id.clone().expect("image handshake id");
    assert_eq!(action.images.as_ref().map(Vec::len), Some(1));
    assert_eq!(model.image_chips().len(), 0, "draft chips drained");
    assert_eq!(
        model.pending_image_submit_count(),
        1,
        "the exact draft+chip is recoverable"
    );

    // Host reports unknown: the existing image rejection restores text+chip.
    model.apply(
        &ev(
            u32::MAX,
            "image-submit-rejected",
            json!({ "submissionId": submission_id, "reason": "未知命令" }),
        )
        .with_control(true),
    );
    assert_eq!(model.pending_image_submit_count(), 0);
    assert!(
        model.consume_draft_restore(&mut textarea),
        "rejected command draft is restored"
    );
    assert!(textarea.text().contains("/demo"), "{}", textarea.text());
    assert!(
        textarea.text().contains("[Image #1]"),
        "{}",
        textarea.text()
    );
    assert_eq!(model.image_chips().len(), 1, "chip metadata restored");

    // Accepted (a registered command or a skill sent through the host): the
    // pending copy is cleared without a draft restore.
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    ])));
    let mut model = TimelineModel::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    textarea.set_cursor(0);
    textarea.insert_str("/demo ");
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    let action = composer_submit_action(&mut textarea, &mut model).expect("command submit");
    let submission_id = action.submission_id.expect("id");
    model.apply(
        &ev(
            u32::MAX,
            "image-submit-accepted",
            json!({ "submissionId": submission_id }),
        )
        .with_control(true),
    );
    assert_eq!(model.pending_image_submit_count(), 0);
    assert!(!model.consume_draft_restore(&mut textarea));
}

#[test]
fn command_submit_text_carries_a_restorable_pending_copy() {
    let mut model = TimelineModel::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/demo");
    model.update_command_menu(textarea.text());
    let action = composer_submit_action(&mut textarea, &mut model).expect("command submit");
    assert_eq!(action.r#type, "command-submit");
    let submission_id = action.submission_id.clone().expect("text handshake id");
    assert!(action.images.is_none());
    assert_eq!(model.pending_image_submit_count(), 0);

    // A real skill lookup failure is not an unknown command: the host's
    // not-accepted receipt restores this exact text.
    model.apply(
        &ev(
            u32::MAX,
            "submission-receipt",
            json!({
                "submissionId": submission_id,
                "acceptance": "not-accepted",
                "reason": "技能暂不可读取",
                "restore": true,
            }),
        )
        .with_control(true),
    );
    assert!(
        model.consume_text_submit_restore(&mut textarea),
        "text-only command failure is restorable"
    );
    assert_eq!(textarea.text(), "/demo");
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

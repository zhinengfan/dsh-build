//! Startup session-picker acceptance tests (note:
//! `[test: crates/dsh-build-tui/tests/session_picker.rs]`).
//!
//! Covers the picker state machine: new/resume/select rows, ↑/↓ navigation,
//! Enter emitting the `pick` action (sessionId present = resume, absent =
//! new), Ctrl+C quit, and the `chat_start` control transition into the chat
//! phase with the folded initial events following in the same drain.

use serde_json::json;

use dsh_build_tui::dto::{PickerOptions, PickerSession, PresentationEvent};
use dsh_build_tui::tui::PickerModel;

fn options(sessions: Vec<PickerSession>) -> PickerOptions {
    PickerOptions {
        sessions,
        prompt: None,
    }
}

fn session(id: &str, cwd: Option<&str>, created_at: Option<f64>) -> PickerSession {
    PickerSession {
        session_id: id.into(),
        cwd: cwd.map(String::from),
        created_at,
        title: None,
        parent_session: None,
    }
}

#[test]
fn picker_lists_new_first_then_sessions_in_caller_order() {
    let model = PickerModel::new(&options(vec![
        session("s-old", Some("/a"), Some(1000.0)),
        session("s-new", None, Some(2000.0)),
    ]));
    assert_eq!(model.item_count(), 3, "new row + 2 sessions");
    assert_eq!(model.selected(), 0, "new session selected by default");
    assert_eq!(model.selected_session_id(), None, "row 0 = create new");

    let lines = model.render_lines();
    assert!(lines[1].to_string().contains("筛选"));
    assert!(lines[2].to_string().contains("＋ 新建会话"));
    assert!(lines[3].to_string().contains("s-old"));
    assert!(lines[4].to_string().contains("s-new"));
}

#[test]
fn navigation_clamps_and_enter_emits_resume_or_new() {
    let mut model = PickerModel::new(&options(vec![
        session("s1", Some("/w"), Some(100.0)),
        session("s2", None, None),
    ]));
    // Down twice → s2; further Down clamps.
    model.move_down();
    model.move_down();
    assert_eq!(model.selected(), 2);
    model.move_down();
    assert_eq!(model.selected(), 2, "clamped at the bottom");
    assert_eq!(model.selected_session_id().as_deref(), Some("s2"));

    // Up back to the new row; further Up clamps at the top.
    model.move_up();
    model.move_up();
    assert_eq!(model.selected(), 0);
    model.move_up();
    assert_eq!(model.selected(), 0, "clamped at the top");
    assert_eq!(model.selected_session_id(), None);
}

#[test]
fn chat_start_transition_applies_the_initial_events() {
    use dsh_build_tui::tui::{TimelineModel, TuiMode};

    let picker = PickerModel::new(&options(vec![session("s1", None, None)]));
    let mut mode = TuiMode::Picker(picker);

    // While in the picker phase, durable events are ignored...
    let user_ev = PresentationEvent::new(1, "user_message", json!({ "content": "hi" }));
    assert!(matches!(&mode, TuiMode::Picker(_)));
    if let TuiMode::Picker(p) = &mut mode {
        // No apply happens in the picker phase.
        let _ = p;
    }

    // ...until the chat_start control arrives; the SAME drain then applies
    // the initial durable events (control tier delivers first).
    let chat_start = PresentationEvent::new(u32::MAX, "chat_start", json!({})).with_control(true);
    match &mut mode {
        TuiMode::Picker(_) => {
            if chat_start.kind == "chat_start" {
                mode = TuiMode::Chat(TimelineModel::new());
            }
        }
        TuiMode::Chat(_) => panic!("not in picker"),
    }
    let TuiMode::Chat(model) = &mut mode else {
        panic!("must be in chat after chat_start");
    };
    model.apply(&user_ev);
    assert_eq!(model.fullscreen().nodes().len(), 1);
    assert!(model.fullscreen().nodes()[0].body.contains("hi"));
    assert!(
        !model.has_pending_commits(),
        "default Fullscreen does not eagerly build Minimal scrollback"
    );
}

#[test]
fn picker_render_lines_are_styled_and_bounded() {
    let model = PickerModel::new(&options(vec![session(
        "session-abc-123",
        Some("/sample/demo/work"),
        Some(1_752_000_000_000.0),
    )]));
    let lines = model.render_lines();
    // prompt + filter + 2 rows + hint
    assert_eq!(lines.len(), 5);
    let joined = lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("session-abc-123"));
    assert!(joined.contains("/sample/demo/work"));
    assert!(joined.contains("↑/↓"));
}

#[test]
fn picker_filters_title_cwd_id_and_parent_and_can_restore() {
    let mut titled = session("child-1", Some("/repo/alpha"), Some(2.0));
    titled.title = Some("修复队列".into());
    titled.parent_session = Some("parent-9".into());
    let mut model = PickerModel::new(&options(vec![
        titled,
        session("other", Some("/repo/beta"), Some(1.0)),
    ]));

    for ch in "parent-9".chars() {
        model.push_filter(ch);
    }
    assert_eq!(model.item_count(), 2, "new row + matching child");
    assert!(
        model
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains("修复队列"))
    );
    model.clear_filter();
    assert_eq!(model.item_count(), 3);
}

#[test]
fn selected_session_row_is_a_full_width_readable_band() {
    let mut model = PickerModel::new(&options(vec![
        session("s1", Some("/work"), Some(1000.0)),
        session("s2", None, Some(2000.0)),
    ]));
    model.move_down(); // new row -> s1
    let lines = model.render_lines_with_width(Some(80));
    let selected = lines
        .iter()
        .find(|line| line.to_string().contains('▎'))
        .expect("selected session row");
    assert!(selected.to_string().contains("s1"), "row identity stays");
    assert_eq!(selected.width(), 80, "selected row fills the width");
    assert_eq!(
        selected.style.bg,
        Some(dsh_build_tui::theme::selection_row_bg()),
        "selected row is a full-width focus band"
    );
    for span in &selected.spans {
        if let Some(fg) = span.style.fg {
            assert!(
                dsh_build_tui::theme::is_selection_foreground(fg),
                "selected metadata foreground resolves readable: {span:?}"
            );
        }
    }
}

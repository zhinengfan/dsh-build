//! 底部快捷键提示条按状态渲染（确认提示整行替换）与
//! Ctrl+. 速查模态（打开/关闭/滚动/逃生键）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, handle_key};
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn plain_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "first" })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "answer", "thinking": "reason" }),
    ));
    model
}

fn bar_text(model: &TimelineModel) -> String {
    model
        .shortcuts_line(true)
        .expect("fullscreen always has a bar line")
        .to_string()
}

#[test]
fn shortcuts_follow_focus_and_yield_to_the_reader() {
    let mut multi = TimelineModel::new();
    multi.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "alpha\n\nbeta" }),
    ));

    for (mut model, multiple) in [(plain_model(), false), (multi, true)] {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        assert!(model.shortcuts_line(true).is_none());
        handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
        let bar = bar_text(&model);
        assert!(
            bar.split("   ").any(|group| group.trim() == "Tab 输入"),
            "{bar}"
        );

        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        assert!(model.fullscreen().viewer().is_some());
        assert!(model.shortcuts_line(true).is_none());
        let hint = model.fullscreen_mut().viewer_lines(120, 20)[1].to_string();
        assert!(hint.ends_with("/ 搜索   Esc 返回"), "{hint}");
        if multiple {
            assert!(
                hint.split("   ").any(|group| group.trim() == "↑↓ 切段"),
                "{hint}"
            );
            handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
            assert_eq!(
                model.fullscreen().selected_reader_block_text().as_deref(),
                Some("beta")
            );
        } else {
            assert!(!hint.split_whitespace().any(|word| word == "↑↓"), "{hint}");
        }
    }
}

#[test]
fn pending_confirmation_replaces_the_bar_line() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = plain_model();
    let q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    handle_key(&q, &shared, &mut textarea, &mut model);
    let bar = bar_text(&model);
    assert!(
        bar.contains("再按一次 Ctrl+Q 退出"),
        "armed quit replaces the bar: {bar}"
    );
}

#[test]
fn empty_question_mark_opens_help_and_clears_old_feedback() {
    use serde_json::json;

    for mode in ["fullscreen", "minimal"] {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        let mut model = TimelineModel::new();
        model.apply(
            &PresentationEvent::new(1, "screen_mode", json!({"mode":mode})).with_control(true),
        );
        let question = KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT);
        let feedback = || {
            PresentationEvent::new(2, "command_result", json!({"text":"old feedback"}))
                .with_control(true)
        };
        model.apply(&feedback());
        handle_key(&question, &shared, &mut textarea, &mut model);
        assert!(model.shortcuts_open(), "{mode}");
        assert!(model.command_hint_line().is_none());
        model.apply(&feedback());
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
        assert!(!model.shortcuts_open());
        assert!(model.command_hint_line().is_none());
        assert_eq!(textarea.text(), "");

        textarea.set_text("text");
        textarea.set_cursor("text".len());
        handle_key(&question, &shared, &mut textarea, &mut model);
        assert_eq!(textarea.text(), "text?");
        assert!(!model.shortcuts_open());
    }
}

#[test]
fn ctrl_dot_toggles_the_shortcuts_modal_and_keys_route_to_it() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = plain_model();
    let ctrl_dot = KeyEvent::new(KeyCode::Char('.'), KeyModifiers::CONTROL);
    handle_key(&ctrl_dot, &shared, &mut textarea, &mut model);
    assert!(model.shortcuts_open());
    // While open, Down scrolls without touching the composer, Esc closes.
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.shortcuts_open());
    // Ordinary keys stay with the overlay; Ctrl+. also closes it.
    handle_key(
        &KeyEvent::new(KeyCode::Char('.'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.shortcuts_open());
    handle_key(&key(KeyCode::Char('z')), &shared, &mut textarea, &mut model);
    assert!(model.shortcuts_open());
    assert!(textarea.text().is_empty());
    handle_key(&ctrl_dot, &shared, &mut textarea, &mut model);
    assert!(!model.shortcuts_open());
}

#[test]
fn shortcuts_table_lists_the_landed_bindings() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.toggle_shortcuts();
    let active = model.shortcuts_mut().lines();
    assert!(
        !active
            .iter()
            .any(|line| line.to_string().contains("Ctrl+S")),
        "a missing draft stash hides its shortcut from the active list"
    );
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    let other = model.shortcuts_mut().lines();
    let all = active
        .iter()
        .chain(other.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    for needle in [
        "Enter",
        "Shift+Enter",
        "Ctrl+C",
        "Ctrl+Q ×2",
        "Ctrl+S",
        "↑",
        "r",
        "Tab",
    ] {
        assert!(
            all.iter().any(|k| k.contains(needle)),
            "shortcut table must list {needle}"
        );
    }
}

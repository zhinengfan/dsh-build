//! Slash-command registry acceptance tests (note:
//! `[test: crates/dsh-build-tui/tests/commands_registry.rs]`).
//!
//! The TUI consumes the DSH `ctx.commands` registry view dynamically — no
//! hardcoded business command subset:
//! - discovery: the `commands` control event fills the menu;
//! - autocomplete: name-prefix filtering; Tab accepts the highlighted command
//!   (token completion + cursor to the end of the name, no execute, no cycle);
//!   ↑/↓ (and Ctrl+P / Ctrl+N) move the highlight without editing the input;
//! - execute: Enter submits typed commands or explicitly selected rows; the
//!   host resolves commands and required-input metadata keeps drafts editable;
//! - registry refresh: a new `commands` control replaces the view;
//! - unknown commands surface a hint and are never submitted as messages.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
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

#[test]
fn typed_commands_execute_as_written_and_required_input_stays_editable() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            {"name":"copy", "description":"copy", "input":{"hint":"[N]"}},
            {"name":"rename", "description":"rename", "input":{"hint":"<title>"}, "requiresInput":true},
            {"name":"custom", "description":"dynamic", "input":{"hint":"<optional by host>"}},
            {"name":"copy-extra", "description":"other"}
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/copy");
    model.update_command_menu(textarea.text());
    assert_eq!(
        command_menu_enter(&mut textarea, &mut model)
            .unwrap()
            .line
            .as_deref(),
        Some("/copy")
    );
    textarea.insert_str("/rename ");
    model.update_command_menu(textarea.text());
    assert!(composer_submit_action(&mut textarea, &mut model).is_none());
    assert_eq!(textarea.text(), "/rename ");
    assert!(model.command_hint_line().is_some());
    textarea.set_text("/custom");
    model.update_command_menu(textarea.text());
    assert_eq!(
        command_menu_enter(&mut textarea, &mut model)
            .unwrap()
            .line
            .as_deref(),
        Some("/custom")
    );
    textarea.set_text("/copz");
    model.update_command_menu(textarea.text());
    assert_eq!(
        command_menu_enter(&mut textarea, &mut model)
            .unwrap()
            .line
            .as_deref(),
        Some("/copz")
    );
}

#[test]
fn recognized_alias_is_not_replaced_by_a_skill_prefix() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            {"name":"plan", "description":"plan", "aliases":["计划"]}
        ]),
    ));
    model.apply(&skills_control(
        1,
        json!([
            {"name":"计划工程", "description":"skill"}
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/计划");
    model.update_command_menu(textarea.text());
    assert_eq!(
        command_menu_enter(&mut textarea, &mut model)
            .unwrap()
            .line
            .as_deref(),
        Some("/计划")
    );
}

fn menu_text(model: &TimelineModel) -> String {
    model
        .command_menu_lines(8)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn discovery_fills_the_menu_from_the_registry_view() {
    let mut model = TimelineModel::new();
    assert!(model.command_menu_lines(8).is_empty());
    model.apply(&commands_control(
        1,
        json!([
            { "name": "compact", "description": "压缩当前会话" },
            { "name": "exit", "description": "退出 TUI" },
            { "name": "model", "description": "切换模型", "input": { "hint": "model-id" } },
        ]),
    ));
    // The menu opens once the user types `/`.
    model.update_command_menu("/");
    let text = menu_text(&model);
    assert!(text.contains("/compact"), "{text}");
    assert!(text.contains("/exit"), "{text}");
    assert!(text.contains("/model"), "{text}");
    assert!(
        text.contains("压缩当前会话"),
        "descriptions come from the registry: {text}"
    );
    assert_eq!(model.command_menu_rows(), 3);
}

#[test]
fn inline_slash_completion_replaces_only_the_token_and_never_executes_the_sentence() {
    let mut model = TimelineModel::new();
    // a body `/` offers user-invocable skills only — no ordinary command
    // candidates. The token replacement contract itself is unchanged.
    model.apply(&commands_control(
        1,
        json!([{ "name": "config", "description": "设置" }]),
    ));
    model.apply(&skills_control(
        1,
        json!([
            { "name": "settings", "description": "设置" },
            { "name": "search", "description": "搜索" },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.set_text("please /set now");
    let token_cursor = "please /set".len();
    textarea.set_cursor(token_cursor);
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    assert!(
        model.menu_open(),
        "a slash after whitespace opens inline skill completion"
    );
    assert!(
        !menu_text(&model).contains("/config"),
        "ordinary commands are not offered mid-sentence: {}",
        menu_text(&model)
    );

    // Enter on a skill row accepts/closes the token only; it cannot execute
    // the surrounding sentence through the command-submit lane.
    assert!(command_menu_enter(&mut textarea, &mut model).is_none());
    assert_eq!(textarea.text(), "please /settings now");
    assert_eq!(textarea.cursor(), "please /settings".len());
    assert!(!model.menu_open());

    let action = composer_submit_action(&mut textarea, &mut model).expect("second Enter submits");
    assert_eq!(action.r#type, "submit");
    assert_eq!(action.text.as_deref(), Some("please /settings now"));
}

#[test]
fn handle_key_refreshes_inline_slash_menu_at_the_real_cursor() {
    let mut model = TimelineModel::new();
    model.apply(&skills_control(
        1,
        json!([
            { "name": "settings", "description": "设置" },
            { "name": "search", "description": "搜索" },
        ]),
    ));
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    // Two spaces leave a real token boundary when the cursor is moved into a
    // complete sentence. The non-ASCII prefix also proves all replacement
    // ranges remain UTF-8 byte boundaries.
    textarea.set_text("请说  now");
    textarea.set_cursor(textarea.text().len());
    for _ in 0..4 {
        handle_key(
            &KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    assert_eq!(textarea.cursor(), "请说 ".len());

    for ch in ['/', 's', 'e', 't'] {
        handle_key(
            &KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    assert_eq!(textarea.text(), "请说 /set now");
    assert!(model.menu_open(), "middle /set opens through handle_key");

    handle_key(
        &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "请说 /settings now");
    assert_eq!(textarea.cursor(), "请说 /settings".len());
    assert!(
        !model.menu_open(),
        "Tab accepts a skill reference and closes (no second selection step)"
    );

    // The next Enter submits the whole sentence as an ordinary user prompt —
    // never a command-submit.
    handle_key(
        &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "");
    assert!(!model.menu_open());
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "exactly one submit");
    assert_eq!(actions[0].r#type, "submit");
    assert_eq!(actions[0].text.as_deref(), Some("请说 /settings now"));
}

#[test]
fn slash_token_boundaries_include_bare_middle_slash_but_reject_urls_words_and_double_slash() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "settings", "description": "设置" }]),
    ));
    model.apply(&skills_control(
        1,
        json!([{ "name": "review", "description": "评审" }]),
    ));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.set_text("please / now");
    textarea.set_cursor("please /".len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    assert!(
        model.menu_open(),
        "bare middle slash opens the skill-only catalog"
    );
    assert!(
        !menu_text(&model).contains("/settings") && menu_text(&model).contains("/review"),
        "body slash offers skills, never ordinary commands: {}",
        menu_text(&model)
    );

    textarea.set_text("foo/bar");
    textarea.set_cursor(textarea.text().len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    assert!(
        !model.menu_open(),
        "slash embedded in a word is ordinary text"
    );

    textarea.set_text("https://example.test");
    textarea.set_cursor(textarea.text().len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    assert!(!model.menu_open(), "URL slash is ordinary text");

    textarea.set_text("//settings");
    textarea.set_cursor(textarea.text().len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    assert!(!model.menu_open(), "double slash is not a command token");
}

#[test]
fn double_slash_settings_is_a_plain_prompt_while_single_slash_remains_a_command() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "settings", "description": "设置" }]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.set_text("//settings");
    model.update_command_menu(textarea.text());
    assert!(!model.menu_open());
    let action = composer_submit_action(&mut textarea, &mut model).expect("plain prompt");
    assert_eq!(action.r#type, "submit");
    assert_eq!(action.text.as_deref(), Some("//settings"));

    textarea.set_text("/settings");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    let action = command_menu_enter(&mut textarea, &mut model).expect("registry command");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/settings"));
}

#[test]
fn autocomplete_filters_by_name_prefix() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "compact", "description": "压缩" },
            { "name": "exit", "description": "退出" },
            { "name": "model", "description": "模型" },
        ]),
    ));
    model.update_command_menu("/mo");
    let lines = model.command_menu_lines(8);
    assert_eq!(lines.len(), 1, "only /model matches /mo");
    assert!(lines[0].to_string().contains("/model"));

    model.update_command_menu("/");
    assert_eq!(
        model.command_menu_lines(8).len(),
        3,
        "menu open with all commands"
    );

    // selected_line returns the full command line (with input hint).
    model.apply(&commands_control(
        2,
        json!([{ "name": "model", "description": "模型", "input": { "hint": "deepseek-v4" } }]),
    ));
    model.update_command_menu("/");
    assert_eq!(
        model.menu_selected_line().as_deref(),
        Some("/model deepseek-v4"),
        "input hint completes after the name"
    );
}

#[test]
fn tab_accepts_the_highlighted_command_and_stops() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/ex");
    model.update_command_menu(textarea.text());
    // Tab accepts /exit (first match) and completes the token.
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "/exit",
        "token completed: {}",
        textarea.text()
    );
    assert!(!model.menu_open());
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/exit");
}

#[test]
fn tab_completes_a_single_candidate_without_cycling() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "exit", "description": "退出" }]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/e");
    model.update_command_menu(textarea.text());
    // One candidate: Tab completes instead of "cycling with no visual change".
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/exit");
    assert!(!model.menu_open());
}

#[test]
fn tab_completion_moves_cursor_to_end_of_the_command_name() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
        ]),
    ));
    // No trailing text: cursor lands at the end of `/exit`.
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/ex");
    model.update_command_menu(textarea.text());
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/exit");
    assert_eq!(
        textarea.cursor(),
        textarea.text().len(),
        "cursor at end of /exit"
    );

    // Trailing text is preserved; cursor lands after the name, before the rest.
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/ex foo");
    textarea.set_cursor("/ex".len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/exit foo", "rest preserved");
    assert_eq!(
        textarea.cursor(),
        "/exit".len(),
        "cursor at end of the command name"
    );
}

#[test]
fn arrows_navigate_the_menu_without_editing_the_input() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
            { "name": "model", "description": "模型" },
        ]),
    ));
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/e");
    model.update_command_menu(textarea.text());
    assert!(
        menu_text(&model).contains("▎ /exit"),
        "first match highlighted: {}",
        menu_text(&model)
    );

    // ↓ moves the highlight; the input text is untouched.
    handle_key(
        &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "/e", "Down never edits the input");
    assert!(
        menu_text(&model).contains("▎ /explain"),
        "highlight moved down: {}",
        menu_text(&model)
    );

    // ↑ moves it back.
    handle_key(
        &KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "/e", "Up never edits the input");
    assert!(
        menu_text(&model).contains("▎ /exit"),
        "highlight moved back up"
    );

    // Ctrl+N / Ctrl+P are the Down / Up chords.
    handle_key(
        &KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        menu_text(&model).contains("▎ /explain"),
        "Ctrl+N moves down"
    );
    handle_key(
        &KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(menu_text(&model).contains("▎ /exit"), "Ctrl+P moves up");
}

#[test]
fn menu_move_stops_at_both_ends() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
            { "name": "model", "description": "模型" },
        ]),
    ));
    model.update_command_menu("/");
    assert!(
        menu_text(&model).contains("▎ /exit"),
        "starts on the first match"
    );
    model.menu_move(-1);
    assert!(
        menu_text(&model).contains("▎ /exit"),
        "Up on the first match stays put"
    );
    model.menu_move(1);
    assert!(menu_text(&model).contains("▎ /explain"));
    model.menu_move(1);
    assert!(menu_text(&model).contains("▎ /model"));
    model.menu_move(1);
    assert!(
        menu_text(&model).contains("▎ /model"),
        "Down on the last match stays put"
    );
    // The reverse direction moves immediately after hitting the end.
    model.menu_move(-1);
    assert!(menu_text(&model).contains("▎ /explain"));
}

#[test]
fn menu_filter_change_returns_to_the_first_match_and_arrows_stay_bounded() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
            { "name": "model", "description": "模型" },
        ]),
    ));
    model.update_command_menu("/");
    model.menu_move(1);
    assert!(menu_text(&model).contains("▎ /explain"));
    // A narrower query keeps only one row; selection resets to it and further
    // arrows cannot leave the list.
    model.update_command_menu("/mod");
    assert!(
        menu_text(&model).contains("▎ /model"),
        "filter change selects the first surviving row"
    );
    model.menu_move(1);
    assert!(menu_text(&model).contains("▎ /model"));
    model.menu_move(-1);
    assert!(menu_text(&model).contains("▎ /model"));
}

#[test]
fn slash_menu_arrow_keys_stop_at_both_ends() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
            { "name": "model", "description": "模型" },
        ]),
    ));
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/");
    model.update_command_menu(textarea.text());
    handle_key(
        &KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        menu_text(&model).contains("▎ /exit"),
        "Up on the first match stays put"
    );
    handle_key(
        &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(menu_text(&model).contains("▎ /model"));
    handle_key(
        &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        menu_text(&model).contains("▎ /model"),
        "Down on the last match stays put"
    );
    handle_key(
        &KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(menu_text(&model).contains("▎ /explain"));
    assert_eq!(textarea.text(), "/", "arrows never edit the draft");
}

#[test]
fn narrow_menu_keeps_the_selected_match_visible_and_within_the_width() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
            { "name": "model", "description": "模型" },
            { "name": "settings", "description": "设置" },
        ]),
    ));
    model.update_command_menu("/");
    for _ in 0..3 {
        model.menu_move(1);
    }
    assert!(menu_text(&model).contains("▎ /settings"));
    let lines = model.command_menu_lines_width(24, 2);
    assert_eq!(lines.len(), 2, "the menu window keeps its row budget");
    assert!(
        lines.iter().all(|line| line.width() <= 24),
        "every row fits the narrow width: {:?}",
        lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
    );
    let text = lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("▎ /settings"),
        "the selection-following window keeps the last match visible: {text}"
    );
}

#[test]
fn enter_with_menu_open_emits_command_submit_and_closes() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "exit", "description": "退出" }]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/exit");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());

    let action = command_menu_enter(&mut textarea, &mut model).expect("enter executes");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/exit"));
    assert!(!model.menu_open(), "menu closes after executing");
    assert!(textarea.text().is_empty(), "input cleared");
}

#[test]
fn full_and_fullscreen_both_complete_and_submit_from_the_same_registry_view() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "fullscreen", "description": "切换到 Fullscreen 时间线（当前会话）" },
            { "name": "full", "description": "切换到 Fullscreen 时间线（当前会话）" },
        ]),
    ));

    // `/full` is both a complete token and a prefix of `/fullscreen`: the menu
    // offers the two names, ranks the exact token first, and Enter submits the
    // highlighted token unchanged (the host executes the shared handler).
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/full");
    model.update_command_menu(textarea.text());
    assert_eq!(
        model.command_menu_rows(),
        2,
        "both Fullscreen names are offered"
    );
    assert_eq!(model.menu_selected_line().as_deref(), Some("/full"));
    let action = command_menu_enter(&mut textarea, &mut model).expect("full executes");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/full"));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/fullscreen");
    model.update_command_menu(textarea.text());
    assert_eq!(
        model.command_menu_rows(),
        1,
        "`/fullscreen` matches only itself"
    );
    let action = command_menu_enter(&mut textarea, &mut model).expect("fullscreen executes");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/fullscreen"));
}

#[test]
fn enter_accepts_the_highlighted_command_before_submitting() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
        ]),
    ));
    // An automatically highlighted row does not replace the typed prefix.
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/e");
    model.update_command_menu(textarea.text());
    let action = command_menu_enter(&mut textarea, &mut model).expect("enter executes");
    assert_eq!(action.line.as_deref(), Some("/e"));
    assert!(!model.menu_open());
    assert!(textarea.text().is_empty());

    // After ↑/↓ navigation, Enter submits the newly highlighted command.
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/e");
    model.update_command_menu(textarea.text());
    model.menu_move(1);
    let action = command_menu_enter(&mut textarea, &mut model).expect("enter executes");
    assert_eq!(
        action.line.as_deref(),
        Some("/explain"),
        "highlighted command submitted"
    );
    assert!(!model.menu_open());
    assert!(textarea.text().is_empty());
}

#[test]
fn tab_then_enter_executes_the_completed_command() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "exit", "description": "退出" },
            { "name": "explain", "description": "解释" },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/ex");
    model.update_command_menu(textarea.text());
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/exit");
    assert_eq!(textarea.cursor(), "/exit".len());
    // Enter after Tab executes the completed command.
    let action = command_menu_enter(&mut textarea, &mut model).expect("enter executes");
    assert_eq!(action.line.as_deref(), Some("/exit"));
    assert!(!model.menu_open());
    assert!(textarea.text().is_empty());
}

#[test]
fn registry_refresh_replaces_the_view() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "old", "description": "旧" }]),
    ));
    model.update_command_menu("/");
    assert!(model.command_menu_lines(8)[0].to_string().contains("/old"));
    // commands/change → the bridge pushes a new view (version bumps).
    model.apply(&commands_control(
        2,
        json!([{ "name": "new", "description": "新" }]),
    ));
    model.update_command_menu("/");
    let text = menu_text(&model);
    assert!(text.contains("/new"), "refreshed view: {text}");
    assert!(!text.contains("/old"), "stale commands gone: {text}");
}

#[test]
fn unknown_command_hint_shows_and_typing_clears_it() {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "command_result",
            json!({ "text": "未知命令 /nope（已解析命令不会发送给模型）" }),
        )
        .with_control(true),
    );
    let hint = model.command_hint_line().expect("hint shown");
    assert!(hint.to_string().contains("未知命令 /nope"));
    // Any keystroke (menu update) clears the transient hint.
    model.update_command_menu("hello");
    assert!(model.command_hint_line().is_none());
}

#[test]
fn esc_closes_the_menu_keeping_the_input() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "exit", "description": "退出" }]),
    ));
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/e");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    handle_key(
        &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.menu_open(), "Esc closes the menu");
    assert_eq!(textarea.text(), "/e", "input text preserved");
}

#[test]
fn menu_enter_is_noop_on_empty_input() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([{ "name": "exit", "description": "退出" }]),
    ));
    model.update_command_menu("/");
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    assert!(command_menu_enter(&mut textarea, &mut model).is_none());
    let _ = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
}

/// A typed bare command is submitted even when it has an input hint and
/// `submitBare` metadata.
#[test]
fn r1_submit_bare_submits_the_bare_line_on_enter() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "permission", "description": "权限", "input": { "hint": "preset" }, "submitBare": true },
            { "name": "exit", "description": "退出" },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/permission");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());

    // Enter on the EXACT bare token submits the bare line (no trailing space).
    let action = command_menu_enter(&mut textarea, &mut model).expect("bare submit");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/permission"));
    assert!(!model.menu_open(), "menu closes after submit");
    assert!(textarea.text().is_empty(), "input cleared");
}

/// the `submitBare` command still chains a trailing space on Tab — Tab
/// completion and argument input are driven by the input hint, unchanged.
#[test]
fn r1_submit_bare_tab_still_chains_the_trailing_space() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "permission", "description": "权限", "input": { "hint": "preset" }, "submitBare": true },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/permission");
    model.update_command_menu(textarea.text());
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "/permission ",
        "Tab still chains the trailing space"
    );
    assert!(!model.menu_open(), "Tab closes the menu");
}

/// A typed command with arguments submits the line as written.
#[test]
fn r1_submit_bare_with_arguments_keeps_the_chain() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "permission", "description": "权限", "input": { "hint": "preset" }, "submitBare": true },
        ]),
    ));
    // Typed: `/permission workspace-write` (argument text present).
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/permission workspace-write");
    model.update_command_menu(textarea.text());
    assert!(!model.menu_open());
    // The host receives the complete argument line.
    let action = command_menu_enter(&mut textarea, &mut model).expect("argument submit");
    assert_eq!(action.line.as_deref(), Some("/permission workspace-write"));
    assert!(!model.menu_open());
    assert!(textarea.text().is_empty());
}

/// Bare `/login` submits once so the host can open the login list. A provider
/// argument is submitted as part of the same command line.
#[test]
fn bare_login_token_submits_the_list_on_enter() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "login", "description": "登录", "input": { "hint": "[provider]" }, "submitBare": true, "takesOverInput": true },
            { "name": "logout", "description": "登出" },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/login");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    let action = command_menu_enter(&mut textarea, &mut model).expect("bare /login submits");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/login"));
    assert!(!model.menu_open(), "menu closes after submit");
    assert!(textarea.text().is_empty(), "input cleared");

    // 带参形态仍按常规路径提交整行（快捷入口不变）。
    textarea.insert_str("/login deepseek");
    model.update_command_menu(textarea.text());
    let action = command_menu_enter(&mut textarea, &mut model).expect("argument line submits");
    assert_eq!(action.line.as_deref(), Some("/login deepseek"));
}

/// A complete typed command is submitted even when its payload has no
/// `submitBare` field; the host decides whether it accepts the bare form.
#[test]
fn typed_command_without_submit_bare_reaches_host() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "permission", "description": "权限", "input": { "hint": "preset" } },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/permission");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    let action = command_menu_enter(&mut textarea, &mut model).unwrap();
    assert_eq!(action.line.as_deref(), Some("/permission"));
}

/// 缺陷修复 （取证）：registry 视图缺失/暂未到达（直启竞态，
/// 场景）时，尾带空格的完整命令 token 在旧实现里静默 no-op —— 零候选
/// 分支直接 `return None`，用户按 Enter 无任何反馈。修复后：去尾空格交
/// `command-submit`，host 仍裁决（未知命令给 ✗ 提示；`/jump` 打开输入态
/// 浮层）。 不变：Rust 不持本地命令子集，只转发命令形输入。
#[test]
fn d5_empty_registry_view_still_submits_a_command_shaped_trailing_space_line() {
    let mut model = TimelineModel::new();
    // 直启竞态下的空 registry 视图（取证态）。
    model.apply(&commands_control(1, json!([])));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/jump ");
    model.update_command_menu(textarea.text());
    assert!(!model.menu_open());

    let action = command_menu_enter(&mut textarea, &mut model).expect("dead-end submit");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(
        action.line.as_deref(),
        Some("/jump"),
        "trailing space trimmed"
    );
    assert!(!model.menu_open());
    assert!(textarea.text().is_empty());
}

/// A trailing space on a command reaches the host; a bare slash is not a
/// command and does not submit from the menu.
#[test]
fn d5_non_command_trailing_space_input_still_stays_in_the_chain() {
    // An input hint alone does not make the argument required.
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "model", "description": "切换模型", "input": { "hint": "model-id" } },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/model ");
    model.update_command_menu(textarea.text());
    assert!(!model.menu_open());
    assert_eq!(
        composer_submit_action(&mut textarea, &mut model)
            .unwrap()
            .line
            .as_deref(),
        Some("/model")
    );

    // 裸斜杠 + 尾空格：零候选、非命令形 → 不提交。
    let mut empty = TimelineModel::new();
    empty.apply(&commands_control(1, json!([])));
    let mut slash = xai_ratatui_textarea::TextArea::new();
    slash.insert_str("/ ");
    empty.update_command_menu(slash.text());
    assert!(
        command_menu_enter(&mut slash, &mut empty).is_none(),
        "bare slash never submits"
    );
}

/// Explicitly selecting a command with required input keeps its completed draft
/// and displays the input hint.
#[test]
fn g_f1_argument_chain_wait_sets_a_visible_neutral_hint() {
    let mut model = TimelineModel::new();
    model.apply(&commands_control(
        1,
        json!([
            { "name": "model", "description": "切换模型", "input": { "hint": "<model-id>" }, "requiresInput": true },
        ]),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/model");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    model.menu_move(0);
    // Explicit selection of a command requiring input keeps the completed draft.
    assert!(command_menu_enter(&mut textarea, &mut model).is_none());
    assert_eq!(
        textarea.text(),
        "/model ",
        "token completed with trailing space"
    );
    let line = model.command_hint_line().expect("chain-wait hint visible");
    let text = line.to_string();
    assert!(
        text.contains("model-id"),
        "hint names the input hint, got: {text}"
    );
    assert!(
        text.contains("Enter"),
        "hint names the gesture, got: {text}"
    );
}

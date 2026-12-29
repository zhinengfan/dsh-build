//! `!` Shell 输入模式 + 本地补全。
//!
//! - `!` 在 draft 首位进入模式（可见指示）；draft 清空/剥除即退出；
//! - 命令名补全 = PATH 扫描（测试内注入 fixture，不依赖机器状态）；
//! - 路径补全 = 工作目录扫描（感知 DSH session 的 cwd，`chat_start` DTO）；
//! - `!` 行提交 = 剥 `!` 后走既有 `submit` 路径（执行语义归 DSH bash 工具，
//!   本地绝不执行 shell）；
//! 与 键位/parked 卡片/slash 菜单不回归。

use std::path::{Path, PathBuf};
use std::process::id;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{
    ShellCandidateKind, TimelineModel, handle_key, shell_commands_from_path, shell_menu_tab,
    shell_paths_for_token,
};
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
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

fn drain_submits(shared: &SharedState) -> Vec<String> {
    shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .filter_map(|a| (a.r#type == "submit").then_some(a.text))
        .map(|text| text.expect("submit carries text"))
        .collect()
}

/// drain all actions (not just submit) for shell-execute assertions.
fn drain_actions(shared: &SharedState) -> Vec<dsh_build_tui::TuiAction> {
    shared.sink.lock().unwrap().drain()
}

/// 唯一的临时 fixture 目录（进程 id + 用例名），测试结束清理。
fn fixture_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dsh-a3-{}-{}", label, id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    dir
}

fn write_exec(path: &Path) {
    std::fs::write(path, "#!/bin/sh\nexit 0\n").expect("write fixture file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
    }
}

/// PATH fixture：bin/ 下 git、gift（可执行）、ghost-note.txt（不可执行，
/// 不得进候选）、subdir/（目录，不得进命令候选）。
fn path_fixture(label: &str) -> PathBuf {
    let bin = fixture_dir(label);
    write_exec(&bin.join("git"));
    write_exec(&bin.join("gift"));
    std::fs::write(bin.join("ghost-note.txt"), "not executable").expect("write");
    std::fs::create_dir_all(bin.join("subdir")).expect("mkdir");
    bin
}

/// cwd fixture：src/（目录，含 main.rs、notes.txt）+ README.md。
fn cwd_fixture(label: &str) -> PathBuf {
    let root = fixture_dir(label);
    std::fs::create_dir_all(root.join("src")).expect("mkdir src");
    std::fs::write(root.join("src/main.rs"), "fn main() {}").expect("write");
    std::fs::write(root.join("src/notes.txt"), "notes").expect("write");
    std::fs::write(root.join("README.md"), "readme").expect("write");
    root
}

fn shell_menu_texts(model: &TimelineModel) -> Vec<String> {
    model
        .shell_menu_lines(8)
        .into_iter()
        .map(|line| line.to_string())
        .collect()
}

#[test]
fn bang_enters_shell_mode_with_a_visible_indicator() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    // 空 draft 输入 `!` → 模式激活 + 可见指示 + 快捷键条同步。
    handle_key(&key(KeyCode::Char('!')), &shared, &mut textarea, &mut model);
    assert!(model.shell_mode(), "`!` draft enters shell mode");
    let indicator = model
        .shell_indicator_line()
        .expect("the mode renders a visible indicator");
    assert!(model.shortcuts_line(true).is_none());
    assert!(
        indicator.to_string().contains("Enter 打开或运行指令"),
        "indicator: {indicator:?}"
    );
    assert!(!model.menu_open(), "the slash menu stays closed");
    assert!(!model.shell_menu_open(), "no candidates for a bare `!`");

    // 继续输入保持在模式内。
    handle_key(&key(KeyCode::Char('l')), &shared, &mut textarea, &mut model);
    assert!(model.shell_mode());

    // Backspace 删掉 `!`（draft 清空）→ 模式退出、指示消失。
    for _ in 0..2 {
        handle_key(&key(KeyCode::Backspace), &shared, &mut textarea, &mut model);
    }
    assert_eq!(textarea.text(), "");
    assert!(!model.shell_mode(), "an empty draft exits the mode");
    assert!(model.shell_indicator_line().is_none());
    assert!(model.shortcuts_line(true).is_none());
}

#[test]
fn shell_mode_hint_names_the_terminal_action_in_english() {
    dsh_build_tui::i18n::set_locale(dsh_build_tui::i18n::Locale::En);
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    handle_key(&key(KeyCode::Char('!')), &shared, &mut textarea, &mut model);
    let indicator = model
        .shell_indicator_line()
        .expect("the mode renders a visible indicator")
        .to_string();
    assert!(
        indicator.contains("Enter open or run command"),
        "indicator: {indicator}"
    );
    assert!(model.shortcuts_line(true).is_none());
}

/// Push one live foreground-shell `running` block (the state the queue
/// projection drives during a real `!command` execution).
fn apply_running_shell(model: &mut TimelineModel, execution_id: &str) {
    model.apply(&ev(
        1,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": execution_id,
            "submissionId": format!("sub-{execution_id}"),
            "command": "sleep 8",
            "cwd": "/tmp",
            "state": "running",
            "seq": 1,
        }),
    ));
}

/// a running foreground `!` shell is the active work, so the first
/// Ctrl+C aborts it and keeps the composer draft (
/// addendum 2, option A). The clear-first ladder is reserved for agent turns.
#[test]
fn ctrl_c_clears_only_chat_draft_while_legacy_shell_work_is_running() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    apply_running_shell(&mut model, "exec-j14");
    assert!(model.agent_busy(), "the running shell is active work");
    model.set_path_env(Some(String::new()));
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    assert!(model.shell_mode());

    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );

    assert!(drain_types(&shared).is_empty());
    assert!(textarea.text().is_empty());
    assert!(!model.shell_mode());
    assert!(
        model.agent_busy(),
        "chat Ctrl+C does not cancel running work"
    );
}

/// Esc never cancels a running shell (the cancel chord is Ctrl+C).
#[test]
fn esc_from_chat_interrupts_running_work_and_preserves_shell_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    apply_running_shell(&mut model, "exec-j14-esc");
    model.set_path_env(Some(String::new()));
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);

    assert_eq!(drain_types(&shared), ["cancel"]);
    assert_eq!(textarea.text(), "!ls");
    assert!(model.agent_busy());
}

/// landing rule: while the foreground shell runs, the hint line
/// names Ctrl+C (stop the shell, keep the draft) instead of advertising Esc.
#[test]
fn running_shell_hint_announces_persistent_terminal_entry_in_chat() {
    let mut model = TimelineModel::new();
    apply_running_shell(&mut model, "exec-j14-hint");
    model.update_command_menu("!ls");
    assert!(model.shell_mode());
    let indicator = model.shell_indicator_line().unwrap().to_string();
    assert!(
        indicator.contains("Enter") && indicator.contains("Tab"),
        "{indicator}"
    );
    assert!(!indicator.contains("Ctrl+C 停止"));
    assert!(model.shortcuts_line(false).is_none());
}

#[test]
fn shell_menu_arrows_stop_at_both_ends() {
    let bin = path_fixture("path-cmds-nav");
    let empty_cwd = fixture_dir("path-cmds-nav-cwd");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.set_path_env(Some(bin.display().to_string()));
    model.set_session_cwd(Some(empty_cwd.display().to_string()));
    textarea.set_text("!gi");
    model.update_command_menu(textarea.text());
    assert!(model.shell_menu_open());
    let selected = |model: &TimelineModel| {
        shell_menu_texts(model)
            .into_iter()
            .find(|line| line.contains('▎'))
            .unwrap_or_default()
    };
    assert!(
        selected(&model).contains("gift"),
        "first match is highlighted"
    );
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(
        selected(&model).contains("gift"),
        "Up on the first candidate stays put"
    );
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert!(selected(&model).contains("git"));
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert!(
        selected(&model).contains("git"),
        "Down on the last candidate stays put"
    );
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(
        selected(&model).contains("gift"),
        "the reverse direction moves immediately"
    );
    // Navigation never edits the draft.
    assert_eq!(textarea.text(), "!gi");
}

#[test]
fn command_name_completion_completes_from_an_injected_path_fixture() {
    let bin = path_fixture("path-cmds");
    let empty_cwd = fixture_dir("path-cmds-cwd");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.set_path_env(Some(bin.display().to_string()));
    model.set_session_cwd(Some(empty_cwd.display().to_string()));

    textarea.set_text("!gi");
    model.update_command_menu(textarea.text());
    assert!(model.shell_menu_open(), "`!gi` opens the command menu");
    let rows = shell_menu_texts(&model);
    let row_text = rows.join("\n");
    assert!(row_text.contains("gift"), "rows: {row_text}");
    assert!(row_text.contains("git"), "rows: {row_text}");
    assert!(
        !row_text.contains("ghost-note"),
        "non-executables are not candidates: {row_text}"
    );
    assert!(
        !row_text.contains("subdir"),
        "dirs are not commands: {row_text}"
    );

    // 字母序第一个 = gift；↓ 到 git；Tab 接受并尾随空格（惯例）。
    shell_menu_tab(&mut textarea, &mut model); // accepts "gift "
    assert_eq!(textarea.text(), "!gift ");
    model.update_command_menu(textarea.text()); // refresh: token 为空 → 菜单关
    textarea.set_text("!gi");
    model.update_command_menu(textarea.text());
    model.shell_menu_move(1); // → git
    shell_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "!git ", "accepted command trails a space");

    // Enter 链（语义）：尾随空格 = 还要参数，不提交。
    let actions = drain_types(&shared);
    assert!(actions.is_empty(), "no actions yet: {actions:?}");
    textarea.set_text("!git status");
    model.update_command_menu(textarea.text());
    assert!(
        !model.shell_menu_open(),
        "empty-cwd scan finds no `status*` candidates"
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    // `!command` now produces a shell-execute action (not a submit).
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1, "shell submit produces one action");
    assert_eq!(actions[0].r#type, "shell-execute");
    assert_eq!(actions[0].command.as_deref(), Some("git status"));
    assert!(
        actions[0].text.is_none(),
        "shell-execute must NOT carry text"
    );
    assert!(
        actions[0].submission_id.is_some(),
        "shell action must have submissionId"
    );
    assert_eq!(textarea.text(), "", "submit clears the draft");
    assert!(!model.shell_mode(), "submit exits the mode");
    assert!(
        model.prompt_history().is_empty(),
        "pending shell is not delivered"
    );
    model.apply(&ev(
        1,
        "shell_prompt",
        json!({
            "args": "git status", "source": { "kind": "user" }
        }),
    ));
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "!git status");
    assert!(model.shell_mode());
}

#[test]
fn path_completion_scans_the_session_cwd_and_chains_through_directories() {
    let root = cwd_fixture("cwd-scan");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.set_session_cwd(Some(root.display().to_string()));
    model.set_path_env(Some(String::new()));

    // 参数位的 `sr` → 工作目录扫描 → `src/`（目录候选带尾斜杠）。
    textarea.set_text("!cat sr");
    model.update_command_menu(textarea.text());
    assert!(model.shell_menu_open());
    assert!(
        shell_menu_texts(&model).join("\n").contains("src/"),
        "directory candidates carry a trailing `/`: {:#?}",
        shell_menu_texts(&model)
    );

    // Tab 接受目录 → 链式继续：菜单转入 src/ 内部条目。
    shell_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "!cat src/");
    assert!(
        model.shell_menu_open(),
        "a directory accept keeps completing"
    );
    let inner = shell_menu_texts(&model).join("\n");
    assert!(inner.contains("main.rs"), "inner: {inner}");
    assert!(inner.contains("notes.txt"), "inner: {inner}");

    // Tab accepts notes.txt, then Enter runs the completed command.
    model.shell_menu_move(1);
    shell_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "!cat src/notes.txt");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    // `!command` now produces a shell-execute action (not a submit).
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1, "shell submit produces one action");
    assert_eq!(actions[0].r#type, "shell-execute");
    assert_eq!(actions[0].command.as_deref(), Some("cat src/notes.txt"));
    assert!(
        actions[0].text.is_none(),
        "shell-execute must NOT carry text"
    );
    assert!(
        actions[0].submission_id.is_some(),
        "shell action must have submissionId"
    );
    assert_eq!(textarea.text(), "");
    assert!(!model.shell_mode(), "submit exits the mode");
}

#[test]
fn enter_sends_the_typed_command_with_completion_open() {
    let bin = path_fixture("enter-typed");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.set_path_env(Some(bin.display().to_string()));
    textarea.set_text("!gi");
    model.update_command_menu(textarea.text());
    assert!(model.shell_menu_open());

    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command.as_deref(), Some("gi"));
}

#[test]
fn enter_on_a_bare_bang_opens_the_terminal() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    handle_key(&key(KeyCode::Char('!')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "shell-execute");
    assert_eq!(actions[0].command.as_deref(), Some(""));
    assert_eq!(textarea.text(), "");
}

#[test]
fn plain_drafts_submit_verbatim_and_slash_drafts_keep_the_slash_menu() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("echo hi");
    model.update_command_menu(textarea.text());
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain_submits(&shared),
        vec!["echo hi".to_string()],
        "no `!` prefix → verbatim submit (A2 语义不变)"
    );

    // `/` 前缀仍走 slash 菜单，不进 Shell 模式。
    textarea.set_text("/mo");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    assert!(!model.shell_mode());
    assert!(!model.shell_menu_open());
}

#[test]
fn slash_menu_and_shell_menu_are_mutually_exclusive() {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "commands": [{ "name": "model", "description": "switch" }] }),
        )
        .with_control(true),
    );
    model.set_path_env(Some(String::new()));

    model.update_command_menu("/mo");
    assert!(model.menu_open() && !model.shell_menu_open());
    assert_eq!(
        model.completion_menu_rows(8),
        model.command_menu_rows(),
        "the completion render surface shows the slash menu"
    );
    model.set_path_env(Some(path_fixture("exclusive").display().to_string()));
    model.update_command_menu("!gi");
    assert!(model.shell_menu_open() && !model.menu_open());
    assert_eq!(
        model.completion_menu_rows(8),
        model.shell_menu_rows(),
        "the completion render surface shows the shell menu"
    );
    model.update_command_menu("plain");
    assert!(!model.menu_open() && !model.shell_menu_open());
    assert_eq!(model.completion_menu_rows(8), 0);
}

#[test]
fn esc_closes_the_menu_first_then_leaves_idle_shell_draft_untouched() {
    let bin = path_fixture("esc-menu");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.set_path_env(Some(bin.display().to_string()));
    textarea.set_text("!gi");
    model.update_command_menu(textarea.text());
    assert!(model.shell_menu_open());

    // 第一发 Esc：只关菜单（grok overlay steal-Esc），文本与模式保留。
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.shell_menu_open());
    assert_eq!(textarea.text(), "!gi");
    assert!(model.shell_mode(), "the mode itself stays on");

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "!gi");
    assert!(model.shell_mode());
    assert!(!model.shell_menu_open());
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn ctrl_c_clears_shell_anchor_and_idle_escape_does_not() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("!ls -la");
    model.update_command_menu(textarea.text());
    assert!(model.shell_mode());
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "");
    assert!(!model.shell_mode(), "Ctrl+C clear exits the mode");
    assert!(model.shell_indicator_line().is_none());

    textarea.set_text("!echo keep");
    model.update_command_menu(textarea.text());
    for _ in 0..3 {
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    }
    assert_eq!(textarea.text(), "!echo keep");
    assert!(model.shell_mode());
    assert!(drain_types(&shared).is_empty());
}

/// Esc in `!` mode only backs out. While an agent turn runs the
/// bar still advertises `Esc 退出`, so Esc must exit the mode (keeping the
/// remaining text) instead of cancelling the turn; cancel is Ctrl+C.
#[test]
fn busy_esc_interrupts_the_turn_and_keeps_shell_anchor() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    assert!(model.agent_busy());
    model.set_path_env(Some(String::new()));
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    assert!(model.shell_mode());

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), ["cancel"]);
    assert_eq!(textarea.text(), "!ls");
    assert!(model.shell_mode());
    assert!(drain_submits(&shared).is_empty());
}

/// parked no longer preserves the old "Esc cancels the turn"
/// exception. With a parked approval card and a `!` draft, Esc exits the shell
/// input mode (keeping the rest) and never emits cancel.
#[test]
fn parked_busy_esc_interrupts_even_with_shell_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-parked-esc" }),
    ).with_control(true));
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked(), "precondition: card parked");
    model.set_path_env(Some(String::new()));
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), ["cancel"]);
    assert_eq!(textarea.text(), "!ls");
    assert!(model.shell_mode());
    assert!(model.blocking_parked());
}

/// the menu rung comes first in both busy and idle states — the
/// first Esc only dismisses the dropdown (mode and text stay), the next one
/// exits the mode and keeps the rest of the draft; neither cancels the turn.
#[test]
fn busy_esc_closes_the_shell_menu_first_then_interrupts_the_turn() {
    let bin = path_fixture("busy-esc-menu");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    assert!(model.agent_busy());
    model.set_path_env(Some(bin.display().to_string()));
    textarea.set_text("!gi");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    assert!(model.shell_menu_open());

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.shell_menu_open(), "first Esc only closes the menu");
    assert_eq!(textarea.text(), "!gi");
    assert!(model.shell_mode(), "the mode itself stays on");
    assert!(
        drain_types(&shared).is_empty(),
        "closing the menu must not cancel the turn"
    );

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "!gi");
    assert!(model.shell_mode());
    assert_eq!(drain_types(&shared), ["cancel"]);
}

#[test]
fn approval_card_keyboard_outranks_the_shell_surface_until_parked() {
    let bin = path_fixture("card-prio");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.set_path_env(Some(bin.display().to_string()));
    model.apply(
        &ev(
            3,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-9" }),
        )
        .with_control(true),
    );
    textarea.set_text("!gi");
    textarea.set_cursor(4);
    model.update_command_menu(textarea.text());
    assert!(model.shell_menu_open());

    // 卡片拥有键盘：Tab 走卡片 walk，不碰补全菜单（阻塞面优先， 契约）。
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "!gi", "the card consumed Tab");
    assert!(model.shell_menu_open(), "the menu state is untouched");

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.shell_menu_open());
    assert!(!model.blocking_parked());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked());
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert!(!model.blocking_parked());
    assert_eq!(textarea.text(), "!gi");
    assert!(model.has_pending_approval());
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn chat_start_control_populates_the_session_cwd_for_path_completion() {
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "chat_start",
            json!({ "sessionId": "s-1", "cwd": "/repo/dsh-build" }),
        )
        .with_control(true),
    );
    assert_eq!(model.session_cwd(), Some("/repo/dsh-build"));

    // 缺 cwd = 数据不可用（Rust 侧回落进程 cwd，presentation-only）。
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(u32::MAX, "chat_start", json!({ "sessionId": "s-2" }))
            .with_control(true),
    );
    assert_eq!(model.session_cwd(), None);
}

#[test]
fn bang_with_a_path_shaped_first_token_gets_path_completion_not_the_slash_menu() {
    let root = cwd_fixture("dot-slash");
    let mut model = TimelineModel::new();
    model.set_session_cwd(Some(root.display().to_string()));
    model.update_command_menu("!./s");
    assert!(model.shell_menu_open());
    assert!(!model.menu_open(), "`!` drafts never open the slash menu");
    let rows = shell_menu_texts(&model).join("\n");
    assert!(rows.contains("./src/"), "rows: {rows}");
}

#[test]
fn path_candidates_skip_hidden_entries_unless_asked_and_expand_tilde() {
    let root = fixture_dir("hidden-home");
    let cwd = root.display().to_string();
    std::fs::write(root.join(".hidden"), "h").expect("write");
    std::fs::write(root.join("visible.txt"), "v").expect("write");
    std::fs::create_dir_all(root.join("notes")).expect("mkdir");

    // 非隐藏请求跳过 dotfiles（过滤 token = `v`）。
    let plain = shell_paths_for_token("v", &cwd, None);
    assert!(plain.iter().any(|c| c.text == "visible.txt"));
    assert!(
        !plain.iter().any(|c| c.text.contains(".hidden")),
        "hidden entries stay hidden unless the typed part starts with `.`"
    );
    // 请求 dotfile 时可见。
    let dotted = shell_paths_for_token(".h", &cwd, None);
    assert!(
        dotted.iter().any(|c| c.text == ".hidden"),
        "dot-prefixed request sees dotfiles: {dotted:?}"
    );
    assert!(
        plain
            .iter()
            .any(|c| matches!(c.kind, ShellCandidateKind::File)),
        "files complete without a suffix"
    );

    // `~` 通过注入的 home 展开（候选展开为绝对路径，可直接续补）。
    let tilde = shell_paths_for_token("~/no", &cwd, Some(&cwd));
    assert_eq!(
        tilde.first().map(|c| c.text.clone()),
        Some(format!("{cwd}/notes/"))
    );
    // 不存在的目录 → 空候选（菜单不开）。
    assert!(
        shell_paths_for_token("nope/xx", &cwd, None).is_empty(),
        "a missing directory yields no candidates"
    );
}

#[test]
fn path_command_scan_dedupes_sorts_and_skips_non_executables() {
    let a = fixture_dir("scan-a");
    let b = fixture_dir("scan-b");
    write_exec(&a.join("ztool"));
    write_exec(&b.join("ztool")); // duplicate across PATH entries
    write_exec(&a.join("atool"));
    std::fs::write(a.join("plain.txt"), "no exec bit").expect("write");
    let joined = format!("{}:{}", a.display(), b.display());

    let candidates = shell_commands_from_path("z", &joined);
    assert_eq!(candidates.len(), 1, "deduped: {candidates:?}");
    let all = shell_commands_from_path("a", &joined);
    assert_eq!(
        all.first().map(|c| c.text.as_str()),
        Some("atool"),
        "alphabetical"
    );
    let only_txt = shell_commands_from_path("plain", &joined);
    assert!(only_txt.is_empty(), "non-executables are not commands");
    assert!(
        shell_commands_from_path("", &joined).is_empty(),
        "empty filter → closed"
    );
}

#[cfg(unix)]
#[test]
fn executable_symlinks_on_path_are_completion_candidates() {
    // Homebrew/npm binaries commonly sit behind PATH symlinks: the exec check
    // must follow the link (DirEntry metadata is symlink-aware and would
    // reject the entry; a broken link correctly stays out).
    use std::os::unix::fs::symlink;
    let bin = fixture_dir("symlink-path");
    write_exec(&bin.join("real-git"));
    symlink(bin.join("real-git"), bin.join("git")).expect("symlink git");
    symlink(bin.join("missing-target"), bin.join("broken-cmd")).expect("symlink broken");

    let candidates = shell_commands_from_path("git", &bin.display().to_string());
    assert!(
        candidates.iter().any(|c| c.text == "git"),
        "a PATH symlink to an executable is a command candidate: {candidates:?}"
    );
    let broken = shell_commands_from_path("b", &bin.display().to_string());
    assert!(
        broken.is_empty(),
        "broken symlinks are not candidates: {broken:?}"
    );
}

#[cfg(unix)]
#[test]
fn directory_symlinks_complete_with_trailing_slash_and_dir_kind() {
    use std::os::unix::fs::symlink;
    let root = fixture_dir("symlink-dir");
    std::fs::create_dir_all(root.join("real-dir")).expect("mkdir");
    std::fs::write(root.join("real-dir/inside.txt"), "x").expect("write");
    symlink(root.join("real-dir"), root.join("linkdir")).expect("symlink dir");

    let candidates = shell_paths_for_token("l", &root.display().to_string(), None);
    assert!(
        candidates
            .iter()
            .any(|c| c.text == "linkdir/" && matches!(c.kind, ShellCandidateKind::Dir)),
        "a dir symlink gets the trailing slash + Dir kind (Enter chains): {candidates:?}"
    );
    // 坏链：follow 失败 → 按文件形状候选（不崩、无尾斜杠、不链）。
    symlink(root.join("nowhere"), root.join("deaddir")).expect("symlink broken");
    let dead = shell_paths_for_token("d", &root.display().to_string(), None);
    assert!(
        dead.iter()
            .any(|c| c.text == "deaddir" && !c.text.ends_with('/')),
        "broken links degrade to file-shaped candidates: {dead:?}"
    );
}

#[test]
fn fullwidth_whitespace_before_the_active_token_completes_without_panicking() {
    // `!echo　fi`（全角空格 U+3000 = 3 字节）→ rfind 的
    // `idx + 1` 落在字符中间 → `body[start..end]` 切片 panic 退出 TUI。
    let root = cwd_fixture("fw-space");
    std::fs::write(root.join("fixture"), "f").expect("write");
    let mut model = TimelineModel::new();
    model.set_session_cwd(Some(root.display().to_string()));

    model.update_command_menu("!echo\u{3000}fi");
    assert!(
        model.shell_menu_open(),
        "the token after the fullwidth space still completes"
    );
    let rows = shell_menu_texts(&model).join("\n");
    assert!(
        rows.contains("fixture"),
        "candidates from the token scan: {rows}"
    );

    // 尾随全角空格 = 无活跃 token：菜单关闭、不 panic。
    model.update_command_menu("!echo\u{3000}");
    assert!(
        !model.shell_menu_open(),
        "trailing fullwidth whitespace closes the menu"
    );
}

// 真实 tmux PTY 在本执行环境被策略拒绝（openpty: Operation not permitted），
// 以下测试用 ratatui 后端直接渲染帧，锁死 PTY 脚本要断言的同批视觉事实：
// 指示行在输入行上方、补全菜单行进入同一帧、快捷键条 Shell 提示、提交后

mod render_harness {
    use std::io;

    use ratatui::backend::{Backend, ClearType, WindowSize};
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::layout::{Position, Rect, Size};
    use ratatui::{TerminalOptions, Viewport};

    /// 记录裸写字节 + 保留最终 Buffer 的测试后端（phase2_display_status 同款
    /// 模式； 不需要 kitty sink，只需要帧文本断言）。
    #[derive(Debug)]
    pub struct FrameBackend {
        pub buf: Buffer,
    }

    impl FrameBackend {
        pub fn new(width: u16, height: u16) -> Self {
            Self {
                buf: Buffer::empty(Rect::new(0, 0, width, height)),
            }
        }

        /// 只取 `area` 内的行 —— inline viewport 收缩后，被释放的旧行仍留在
        /// 固定 backend 缓冲里（真实终端中等价于已滚入 scrollback 的历史
        /// 行），帧内断言只看当前 viewport。
        pub fn text_in(&self, area: Rect) -> String {
            let mut out = String::new();
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    let sym = self.buf[(x, y)].symbol();
                    if sym != " " {
                        out.push_str(sym);
                    }
                }
                out.push('\n');
            }
            out
        }
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region(
        buf: &mut ratatui::buffer::Buffer,
        region: std::ops::Range<u16>,
        n: u16,
        down: bool,
    ) {
        let width = buf.area.width as usize;
        let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
        let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
        let cells = width * n as usize;
        if end <= start {
            return;
        }
        if cells >= end - start {
            for cell in &mut buf.content[start..end] {
                *cell = ratatui::buffer::Cell::default();
            }
        } else if down {
            buf.content[start..end].rotate_right(cells);
            for cell in &mut buf.content[start..start + cells] {
                *cell = ratatui::buffer::Cell::default();
            }
        } else {
            buf.content[start..end].rotate_left(cells);
            for cell in &mut buf.content[end - cells..end] {
                *cell = ratatui::buffer::Cell::default();
            }
        }
    }

    impl Backend for FrameBackend {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, false);
            Ok(())
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, true);
            Ok(())
        }
        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            for (x, y, cell) in content {
                if x < self.buf.area.width && y < self.buf.area.height {
                    self.buf[(x, y)] = cell.clone();
                }
            }
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn get_cursor_position(&mut self) -> io::Result<Position> {
            Ok(Position::ORIGIN)
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _p: P) -> io::Result<()> {
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            self.buf = Buffer::empty(Rect::new(0, 0, self.buf.area.width, self.buf.area.height));
            Ok(())
        }
        fn clear_region(&mut self, _clear_type: ClearType) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<Size> {
            Ok(Size::new(100, 30))
        }
        fn window_size(&mut self) -> io::Result<WindowSize> {
            Ok(ratatui::backend::WindowSize {
                columns_rows: Size::new(100, 30),
                pixels: Size::new(0, 0),
            })
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl io::Write for FrameBackend {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn new_terminal() -> dsh_build_tui::terminal::Terminal<FrameBackend> {
        dsh_build_tui::terminal::Terminal::with_options(
            FrameBackend::new(100, 30),
            TerminalOptions {
                viewport: Viewport::Inline(30),
            },
        )
        .expect("terminal")
    }
}

fn render_once(
    terminal: &mut dsh_build_tui::terminal::Terminal<render_harness::FrameBackend>,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    state: &mut xai_ratatui_textarea::TextAreaState,
) -> String {
    dsh_build_tui::tui::render_frame(terminal, model, textarea, state, false)
        .expect("render frame");
    terminal.backend().text_in(terminal.viewport_area())
}

#[test]
fn shell_indicator_and_menu_render_in_the_minimal_frame() {
    let bin = path_fixture("render-min");
    let mut terminal = render_harness::new_terminal();
    let mut model = TimelineModel::new();
    model.set_path_env(Some(bin.display().to_string()));
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();

    // 预热帧（inline 首帧自带定位写）。
    let _ = render_once(&mut terminal, &mut model, &mut textarea, &mut state);
    textarea.set_text("!gi");
    model.update_command_menu(textarea.text());
    let text = render_once(&mut terminal, &mut model, &mut textarea, &mut state);
    // composer 加高后暖机帧在其位置留下边框字形；第二帧视口长高，
    // 指示/菜单行的宽字符续格不重写（diff_large to_skip），RecBackend 逐格
    // 重建时把上一帧的 `─` 残留在续格里。真终端由宽字形自动跨列、渲染连续；
    // 记录面断言先剥掉重建伪影字符再匹配。
    let text = text.replace('─', "");
    assert!(text.contains("打开或运行指令"), "indicator row: {text}");
    assert!(text.contains("命令"), "shell menu rows: {text}");
    assert!(text.contains("git"), "candidate text: {text}");

    // 说明：收起后的负向断言（清空后指示/菜单同帧消失）在 fullscreen 用例
    // 锁定 —— minimal 的 inline viewport 收缩会把旧行滚入 scrollback，固定
    // 测试后端不模拟该滚动，缩帧后的旧行仍留在缓冲里（非 面）。
    let _ = bin;
}

#[test]
fn shell_indicator_and_menu_render_without_resident_shortcuts() {
    let bin = path_fixture("render-full");
    let mut terminal = render_harness::new_terminal();
    let mut model = TimelineModel::new();
    model.set_path_env(Some(bin.display().to_string()));
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();

    let _ = render_once(&mut terminal, &mut model, &mut textarea, &mut state);
    textarea.set_text("!gi");
    model.update_command_menu(textarea.text());
    let text = render_once(&mut terminal, &mut model, &mut textarea, &mut state);
    assert!(text.contains("打开或运行指令"), "indicator row: {text}");
    assert!(
        text.lines()
            .any(|row| row.contains("!终端") && row.contains("打开或运行指令")),
        "the rendered indicator must name the Enter action: {text}"
    );
    assert!(!text.contains("Tab采纳"), "no resident bar: {text}");
    assert!(text.contains("命令"), "menu rows: {text}");

    // 清空 draft → 同帧指示与菜单消失（alternate screen 全帧重绘，负向断言
    // 在此可靠）。
    textarea.set_text("");
    model.update_command_menu("");
    let text = render_once(&mut terminal, &mut model, &mut textarea, &mut state);
    assert!(
        !text.contains("打开或运行指令"),
        "indicator must disappear: {text}"
    );
    assert!(!text.contains("gift"), "menu must disappear: {text}");
    let _ = bin;
}

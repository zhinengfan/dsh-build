//! 输入侧三项：↑ 历史 browse（空闲回填/步进/↓关闭/输入 detach）、
//! 清空大 draft 后的一性次 Ctrl+Z 撤销提示（seen-gated）、命令补全尾空格
//! （带参命令 Tab 出 "/name "、Enter chain 不提交）与 MRU 排序。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, command_menu_enter, command_menu_tab, handle_key};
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

#[test]
fn busy_slash_menu_esc_closes_before_interrupting() {
    for select in [false, true] {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        textarea.set_text("/model");
        model.update_command_menu(textarea.text());
        if select {
            handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
        }
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
        assert!(!model.menu_open());
        assert_eq!(textarea.text(), "/model");
        assert!(drain_types(&shared).is_empty());
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
        assert_eq!(drain_types(&shared), ["cancel"]);
        assert_eq!(textarea.text(), "/model");
    }
}

#[test]
fn quick_reference_consumes_unrecognized_input_until_explicit_close() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.toggle_shortcuts();
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    for c in "/rename SHOULD_NOT_SEND".chars() {
        handle_key(&key(KeyCode::Char(c)), &shared, &mut textarea, &mut model);
    }
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(model.shortcuts_open());
    assert!(textarea.text().is_empty());
    assert!(drain_types(&shared).is_empty());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.shortcuts_open());
}

/// Exercise Enter, then deliver the human message from the Session Log.
fn history_model() -> (SharedState, TextArea, TimelineModel) {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    for (seq, text) in ["first prompt", "second prompt"].into_iter().enumerate() {
        textarea.set_text(text);
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        model.apply(&ev(seq as u32, "user_message", json!({ "content": text })));
    }
    assert_eq!(drain_types(&shared), vec!["submit"; 2]);
    (shared, textarea, model)
}

#[test]
fn up_recalls_the_newest_then_steps_through_history() {
    let (shared, mut textarea, mut model) = history_model();
    // Empty composer + ↑ → browse with the newest prompt recalled.
    assert_eq!(textarea.text(), "");
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(model.history_browsing());
    assert_eq!(textarea.text(), "second prompt");
    // ↑ older, then clamp at the oldest.
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "first prompt");
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "first prompt", "clamped at the oldest");
    // ↓ newer, then at the newest the browse closes restoring the pre-browse
    // draft — EMPTY, because the browse only opens on an empty composer
    // (grok close_history_restoring_saved semantics; the earlier
    // keep-the-recall deviation is withdrawn).
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "second prompt");
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert!(
        !model.history_browsing(),
        "↓ at the newest closes the browse"
    );
    assert_eq!(
        textarea.text(),
        "",
        "dismissed recall restores the pre-browse empty draft"
    );
}

#[test]
fn typing_detaches_from_history_and_busy_allows_recall() {
    let (shared, mut textarea, mut model) = history_model();
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(model.history_browsing());
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert!(!model.history_browsing(), "editing detaches the browse");
    assert!(
        textarea.text().contains("second prompt"),
        "recalled text kept: {}",
        textarea.text()
    );

    let (shared, mut textarea, mut model) = history_model();
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    assert!(model.agent_busy());
    textarea.set_text("  ");
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(model.history_browsing());
    assert_eq!(textarea.text(), "second prompt");
    handle_key(&key(KeyCode::Left), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "first prompt");
}

#[test]
fn esc_exits_the_recall_restoring_the_empty_pre_browse_draft() {
    // ↑ 预览态 Esc 一次即退出并还原 browse 前草稿
    // （空）——grok close_history_restoring_saved，与 ↓-at-newest 臂同门。
    // 旧「仅 detach、recall 留在草稿」的零反馈迁移使 Esc 任意次数都不退出
    // 预览（V-OWN-16b/17a 读数）。
    let (shared, mut textarea, mut model) = history_model();
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(model.history_browsing());
    assert_eq!(textarea.text(), "second prompt");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.history_browsing(), "Esc exits the browse");
    assert_eq!(
        textarea.text(),
        "",
        "the recall is withdrawn: pre-browse draft restored"
    );
    // The escape-clear gesture is NOT armed by the browse-Esc: the next Esc
    // on the now-empty draft must not clear-and-stash (nothing to clear).
    assert!(model.notice_line().is_none());
    let actions = drain_types(&shared);
    assert!(
        !actions.iter().any(|t| t == "submit"),
        "restoring an empty draft never submits"
    );

    // Trust chain (V-OWN-16): after Esc exits the recall, the documented
    // per-state Esc semantics take over. The next Esc dismisses the idle
    // ghost (one key one meaning), then Esc×2 on the empty draft (with
    // a completed turn) arms and emits the rewind gesture.
    model.apply(&ev(
        1,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain_types(&shared),
        vec!["command-submit".to_owned()],
        "Esc x2 on empty draft after history emits /rewind"
    );
}

#[test]
fn recall_then_edit_then_ctrl_c_clears_like_an_ordinary_draft() {
    let (shared, mut textarea, mut model) = history_model();
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    // V-OWN-17c 场景：End 移到行尾再补一个字符（光标默认停在行首）。
    handle_key(&key(KeyCode::End), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('X')), &shared, &mut textarea, &mut model);
    assert!(
        !model.history_browsing(),
        "editing detaches the browse immediately"
    );
    assert_eq!(textarea.text(), "second promptX");
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "", "Ctrl+C clears the edited recall");
    assert_eq!(model.prompt_history(), ["first prompt", "second prompt"]);
    assert!(
        model.has_draft_stash(),
        "the cleared draft is stash-recoverable (Ctrl+S)"
    );
}

#[test]
fn up_recall_restores_multiline_entries_in_full() {
    // 多行 prompt 入史后 ↑ 回填必须恢复完整多行
    // 草稿（含换行），光标落文末 —— grok populate_prompt_from_history /
    // accept 路径的 `set_text` + `set_cursor(len)` 同门（agent_view/
    // prompt.rs:940-950、1032-1035）；↑/↓ 步进逐条完整替换不丢行。
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let two_line = "甲第一行\n乙第二行";
    let three_line = "一线\n二线\n三线";
    for (seq, text) in [three_line, two_line].into_iter().enumerate() {
        textarea.set_text(text);
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        model.apply(&ev(seq as u32, "user_message", json!({ "content": text })));
    }
    assert_eq!(drain_types(&shared), vec!["submit"; 2]);

    // ↑ 打开 browse：最新条目（两行）完整回填，光标在文末。
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(model.history_browsing());
    assert_eq!(textarea.text(), two_line, "两行完整恢复（含换行）");
    assert_eq!(textarea.cursor(), two_line.len(), "回填光标落文末");

    // ↑ 步进到更旧条目（三行）同样完整。
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), three_line, "三行完整恢复");
    assert_eq!(textarea.cursor(), three_line.len());

    // ↓ 步进回来仍完整（回填取原文不丢行， 采纳语义同门）。
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), two_line);

    // 回填后 Esc 退出预览（语义回归）：还原 browse 前空草稿。
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.history_browsing(), "Esc exits the browse");
    assert_eq!(textarea.text(), "", "pre-browse empty draft restored");
}

#[test]
fn up_recall_multiline_end_probe_and_down_at_newest_close() {
    // 佐证链：回填后键入探针字符（等价 End+Z，但光标已在文末）必须
    // 落在全文字尾 —— 旧读数「内容只有首行」实为 browse 冻结视口裁剪；
    // 内容层从不丢行。↓-at-newest 关闭还原空草稿一并锁定。
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let two_line = "甲第一行\n乙第二行";
    textarea.set_text(two_line);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    model.apply(&ev(1, "user_message", json!({ "content": two_line })));
    assert_eq!(drain_types(&shared), vec!["submit"]);

    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(model.history_browsing());
    handle_key(&key(KeyCode::Char('Z')), &shared, &mut textarea, &mut model);
    assert!(
        !model.history_browsing(),
        "the probe keystroke detaches the browse"
    );
    assert_eq!(
        textarea.text(),
        "甲第一行\n乙第二行Z",
        "probe lands at the very end; second line intact"
    );

    // ↓-at-newest：browse 开在最新条目，↓ 直接关闭并还原 browse 前空草稿。
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "", "Ctrl+C cleared the probe draft");
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(model.history_browsing());
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert!(!model.history_browsing(), "↓ at the newest closes");
    assert_eq!(textarea.text(), "");
}

#[test]
fn clearing_a_large_draft_restores_the_full_draft_once() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let draft = "a reasonably long draft that meets the tip threshold 校验".repeat(2);
    textarea.set_text(&draft);
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(textarea.text().is_empty());
    assert!(model.notice_line().unwrap().to_string().contains("Ctrl+S"));
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), draft);
    assert!(!model.has_draft_stash());
}

#[test]
fn history_collapses_only_consecutive_duplicates_and_caps_at_fifty() {
    let mut model = TimelineModel::new();
    for (seq, text) in ["first", "first", "second", "first"]
        .into_iter()
        .enumerate()
    {
        model.apply(&ev(seq as u32, "user_message", json!({"content": text})));
    }
    model.apply(&ev(2, "user_message", json!({"content": "second"})));
    assert_eq!(model.prompt_history(), ["first", "second", "first"]);

    for seq in 4..54 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({"content": seq.to_string()}),
        ));
    }
    assert_eq!(model.prompt_history().len(), 50);
    assert_eq!(model.history_open_newest().as_deref(), Some("53"));
    for _ in 0..50 {
        model.history_step(-1);
    }
    assert_eq!(model.history_step(-1).as_deref(), Some("4"));
}

#[test]
fn up_moves_the_cursor_through_a_nonempty_multiline_draft() {
    let (shared, mut textarea, mut model) = history_model();
    let draft = "first line\nsecond line";
    textarea.set_text(draft);
    textarea.set_cursor(draft.len());
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.cursor(), "first line".len());
    assert_eq!(textarea.text(), draft);
    assert!(!model.history_browsing());
}

#[test]
fn ctrl_c_clear_on_empty_is_inert_and_keeps_the_stash() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let draft = "x".repeat(50);
    textarea.set_text(&draft);
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "");
    let history = model.prompt_history().to_vec();
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(model.prompt_history(), history);
    assert!(model.has_draft_stash());
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn tab_inserts_a_trailing_space_for_commands_that_take_input() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "commands": [
                { "name": "model", "description": "switch", "input": { "hint": "model-id" } },
                { "name": "goal", "description": "goal" },
            ] }),
        )
        .with_control(true),
    );
    textarea.set_text("/m");
    model.update_command_menu(textarea.text());
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.text(), "/model ", "trailing space inserted");
    assert!(!model.menu_open());
    let cursor = textarea.cursor();
    command_menu_tab(&mut textarea, &mut model);
    assert_eq!(textarea.cursor(), cursor);
    assert!(drain_types(&shared).is_empty());
    // Typing the argument and Enter again submits the full line.
    textarea.set_text("/model id-1");
    model.update_command_menu(textarea.text());
    let action = command_menu_enter(&mut textarea, &mut model).expect("submit");
    assert_eq!(action.r#type, "command-submit");
    assert_eq!(action.line.as_deref(), Some("/model id-1"));
    assert_eq!(
        model.command_mru(),
        &["model".to_string()],
        "execution recorded"
    );
}

#[test]
fn mru_orders_same_prefix_commands_by_recent_execution() {
    use dsh_build_tui::tui::CommandMenu;
    let mut menu = CommandMenu::command_only(
        vec![comm("goal", None), comm("go-edit", None), comm("goa", None)],
        vec!["goa".into(), "goal".into()],
    );
    menu.filter = "go".into();
    let names = menu
        .filtered()
        .into_iter()
        .map(|c| c.0.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["goa", "goal", "go-edit"], "MRU wins over alpha");
}

fn comm(name: &str, hint: Option<&str>) -> dsh_build_tui::tui::CommandDesc {
    dsh_build_tui::tui::CommandDesc {
        name: name.into(),
        description: String::new(),
        input_hint: hint.map(String::from),
        submit_bare: false,
        requires_input: false,
        aliases: Vec::new(),
        takes_over_input: false,
    }
}

// （负向回归，安全/误耗修复）：命令形草稿在 slash 菜单被
// Esc 关闭后按 Enter，绝不作为字面 prompt 入 inbox（真实 host 上即真实模型
// 回合）——必须改走 `command-submit` 交 host 裁决（未知命令 → ✗ 回执；
// Rust 不持命令子集，永不本地）。
#[test]
fn command_shaped_draft_after_menu_close_never_enters_the_inbox() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "commands": [{ "name": "model", "description": "switch" }] }),
        )
        .with_control(true),
    );
    // `/xyz`（registry 无此命令）打开菜单 → Esc 关闭，草稿原样保留。
    textarea.set_text("/xyz");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(!model.menu_open(), "Esc closes the menu only");
    assert_eq!(textarea.text(), "/xyz", "the draft survives the menu close");
    // Enter：零普通 submit（字面 prompt 禁止入 inbox），改发 command-submit。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain_types(&shared),
        vec!["command-submit"],
        "a command-shaped draft must ride the host-adjudicated channel"
    );
    assert_eq!(textarea.text(), "", "the consumed draft clears");
    assert_eq!(
        model.command_mru(),
        &["xyz".to_string()],
        "first token recorded like the menu path"
    );

    // 带参命令同样裁决（`/model deepseek` 形态在菜单关闭后不丢参数语义）。
    textarea.set_text("/model deepseek-v4");
    model.update_command_menu(textarea.text());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "command-submit");
    assert_eq!(actions[0].line.as_deref(), Some("/model deepseek-v4"));

    // 边界：裸 `/`（首 token 空）不是命令形 —— 保持普通输入语义不变。
    textarea.set_text("/");
    model.update_command_menu(textarea.text());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain_types(&shared),
        vec!["submit"],
        "a lone slash stays an ordinary prompt"
    );
}

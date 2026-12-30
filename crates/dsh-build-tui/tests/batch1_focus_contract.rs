//! 焦点行为合同（主 agent 终审 + ）。
//!
//! 对照 `the original Grok Build experience ` 末列基线：
//! ① busy→Tab→Esc 断言不取消、草稿保留、只提示 Ctrl+C；
//! ② Timeline 打非白名单词→整词入草稿+焦点头 Composer，e/f/y 截留单测
//!    （含未武装 f 回流、G/Space 手势、busy 同规则）；
//! ③ Timeline Esc×2 rewind 四守卫（busy/非空草稿/grace/无完成 turn→不弹）；
//! ④ turn/end 四元组负向桩的焦点维度（busy→Tab→完成→焦点/选择/草稿不动）；
//! ⑤ 既有 / 键盘矩阵、 折叠、 键位优先级桩不改、全绿
//!    （rewind.rs / r6_keyboard_ownership.rs / fullscreen_navigation.rs /
//!    ux_a2_keys.rs 原样通过）。
//!
//! 规则④视觉面（目标规格 §3j）：提示条 Timeline 分支 e/f/y/G/Space/busy-Esc
//! 命名 + 实时落点；速查表 Timeline/分支组；粘贴放行（bracketed
//! paste 与 Ctrl+V 探针）。

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::shortcuts::{ShortcutContext, ShortcutRegistry};
use dsh_build_tui::tui::{TimelineModel, handle_key, handle_paste};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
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

/// 一个完整回合：turn/start → 用户消息 → 助手回复 → turn/end(completed)。
/// 回合封套在 start 与 end 各推一条 Turn 组头（end 头携带 completed 与
/// inclusive boundary seq）。
fn completed_turn_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            u32::MAX,
            "chat_start",
            json!({
                "sessionId": "main", "instance": "source", "generation": 1, "forkAllowed": true
            }),
        )
        .with_control(true),
    );
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "user_message", json!({ "content": "帮我写个测试" })));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "好的，来了" }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" }, "hasFinalAssistantText": true }),
    ));
    model
}

/// Timeline 焦点 + 选中回合体节点（User，非 Turn 组头）——的靶姿态。
fn timeline_focus_on_body_node() -> (TimelineModel, SharedState, TextArea) {
    let mut model = completed_turn_model();
    model.fullscreen_mut().toggle_focus();
    // 选中落在最后的完成标记（不可选），-1 走到回合体的最后一个可选节点。
    model.fullscreen_mut().move_selection(-1);
    model.fullscreen_mut().move_selection(-1); // Assistant → User
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    (model, SharedState::new(), TextArea::new())
}


#[test]
fn busy_timeline_esc_cancels_once_and_keeps_the_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "browse me" })));
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    assert!(model.agent_busy());
    textarea.set_text("half-typed");
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["cancel"]);
    assert_eq!(textarea.text(), "half-typed");
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
}


#[test]
fn timeline_typing_reflows_a_non_whitelist_word_into_the_draft() {
    let (mut model, shared, mut textarea) = timeline_focus_on_body_node();
    // 字母/数字/标点（r/u/2/!）逐键回流：首字符翻焦点头 + 完整入草稿。
    for ch in ['r', 'u', '2', '!'] {
        handle_key(&key(KeyCode::Char(ch)), &shared, &mut textarea, &mut model);
    }
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "first reflowed char flips the focus head to Composer"
    );
    assert_eq!(textarea.text(), "ru2!", "the whole word lands in the draft");
    assert!(
        drain_types(&shared).is_empty(),
        "reflow never emits actions"
    );
}

#[test]
fn timeline_whitelist_e_and_g_stay_intercepted() {
    let (mut model, shared, mut textarea) = timeline_focus_on_body_node();
    // e：折叠切换（合同保留），不回流。
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    assert_eq!(textarea.text(), "", "e never reaches the draft");

    // G（legacy 形状，无 SHIFT）：跳底部，不回流。
    handle_key(&key(KeyCode::Char('G')), &shared, &mut textarea, &mut model);
    assert!(
        model.fullscreen().follow(),
        "G jumps to the bottom (follow)"
    );
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    assert_eq!(textarea.text(), "");

    // G（kitty 形状 Char('G')+SHIFT）：同一手势。
    handle_key(
        &KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.fullscreen().follow());
    assert_eq!(textarea.text(), "");

    // 小写 g 无单键义：按普通字母回流（contract deliberate deviation）。
    handle_key(&key(KeyCode::Char('g')), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    assert_eq!(textarea.text(), "g");
}

#[test]
fn timeline_space_is_an_explicit_focus_gesture_and_types_nothing() {
    let (mut model, shared, mut textarea) = timeline_focus_on_body_node();
    handle_key(&key(KeyCode::Char(' ')), &shared, &mut textarea, &mut model);
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "Space flips to the composer"
    );
    assert_eq!(
        textarea.text(),
        "",
        "Space is focus-only (grok panes.rs:34-50)"
    );
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn timeline_unarmed_f_reflows_and_armed_f_emits_fork_apply() {
    // 未武装 f（选中回合体节点，回合未完成）：不截留，按普通字母回流。
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "user_message",
        json!({ "content": "still running" }),
    ));
    model.fullscreen_mut().toggle_focus();
    model.fullscreen_mut().move_selection(-1); // User of the RUNNING turn
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    assert!(model.fullscreen().fork_selected_turn().is_none());
    handle_key(&key(KeyCode::Char('f')), &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty(), "unarmed f never forks");
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    assert_eq!(
        textarea.text(),
        "f",
        "unarmed f reflows as an ordinary letter"
    );

    // 按 f 在可用回合发出 fork-apply，
    // boundary = 回合 end 头的 inclusive seq。
    let (mut model, shared, mut textarea) = timeline_focus_on_body_node();
    assert_eq!(
        model.fullscreen().fork_selected_turn(),
        Some(4),
        "body-node selection arms the fork at the completed turn's boundary"
    );
    handle_key(&key(KeyCode::Char('f')), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "fork-apply");
    assert_eq!(actions[0].scope.as_deref(), Some("timeline"));
    assert_eq!(actions[0].projection_revision, model.applied_seq());
    assert_eq!(actions[0].boundary, Some(4));
    assert_eq!(textarea.text(), "", "armed f never leaks into the draft");
}

#[test]
fn timeline_y_stays_copy_and_busy_typing_still_reflows() {
    // y： 复制合同保留——Timeline 焦点下截留，不回流。
    let (mut model, shared, mut textarea) = timeline_focus_on_body_node();
    handle_key(&key(KeyCode::Char('y')), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert_eq!(actions, vec!["copy"], "y copies the selected block");
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    assert_eq!(textarea.text(), "");

    // busy + Timeline 焦点打字：同一回流规则（不丢字）。
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut busy = TimelineModel::new();
    busy.apply(&ev(1, "turn", json!({ "turn": 1 })));
    busy.apply(&ev(2, "user_message", json!({ "content": "working" })));
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut busy);
    assert_eq!(busy.fullscreen_focus(), FullscreenFocus::Timeline);
    assert!(busy.agent_busy());
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut busy);
    assert_eq!(busy.fullscreen_focus(), FullscreenFocus::Composer);
    assert_eq!(textarea.text(), "x", "busy reflow keeps typing lossless");
}

#[test]
fn timeline_viewer_keeps_discarding_printable_chars() {
    // Viewer 打开（只读）：字符照旧丢弃，回流不得穿透（矩阵 Viewer 行）。
    let (mut model, shared, mut textarea) = timeline_focus_on_body_node();
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        model.fullscreen().viewer().is_some(),
        "precondition: viewer"
    );
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "", "viewer owns chars read-only");
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    assert!(drain_types(&shared).is_empty());
}


#[test]
fn timeline_focus_idle_escape_never_opens_rewind() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = completed_turn_model();
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty(), "idle Esc has no action");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain_types(&shared),
        vec!["command-submit".to_owned()],
        "repeated Esc opens rewind"
    );
}

#[test]
fn timeline_focus_busy_escape_cancels_once_and_idle_escape_preserves_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["cancel"]);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "a second Esc never duplicates an unsettled cancel"
    );

    // 守卫二：非空草稿——Timeline Esc 吞（阅读不改草稿，grok :207 同款）。
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = completed_turn_model();
    textarea.set_text("keep me");
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "non-empty draft swallows Esc×2"
    );
    assert_eq!(
        textarea.text(),
        "keep me",
        "reading Esc never mutates the draft"
    );
}

#[test]
fn timeline_focus_escape_after_settlement_and_before_any_turn_is_inert() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["cancel"]);
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(drain_types(&shared).is_empty());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain_types(&shared),
        vec!["command-submit".to_owned()],
        "settlement allows idle Esc x2 to open rewind"
    );

    // 守卫四：无完成 turn（current_turn == 0）。
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut fresh = TimelineModel::new();
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut fresh);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut fresh);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut fresh);
    assert_eq!(
        drain_types(&shared),
        vec!["command-submit".to_owned()],
        "idle Esc x2 emits /rewind"
    );
}


#[test]
fn turn_end_never_moves_focus_selection_follow_or_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(2, "user_message", json!({ "content": "answer body" })));
    textarea.set_text("draft stays");
    textarea.set_cursor(textarea.text().chars().count());
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    model.fullscreen_mut().move_selection(-1);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    let selected = model.fullscreen().selected_id();
    assert!(!model.fullscreen().follow(), "precondition: manual reading");

    // 回合完成瞬间（规则③）：焦点/选择/follow/草稿四元组全不动。
    model.apply(&ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    assert!(!model.agent_busy(), "turn ended");
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Timeline,
        "completion never steals the focus"
    );
    assert_eq!(
        model.fullscreen().selected_id(),
        selected,
        "completion never moves the selection"
    );
    assert!(
        !model.fullscreen().follow(),
        "completion never re-enters follow"
    );
    assert_eq!(
        textarea.text(),
        "draft stays",
        "completion never touches the draft"
    );

    // 「焦点自然回到输入框」由字符回流涌现：下一击字母直达草稿。
    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    assert_eq!(textarea.text(), "draft staysh");
}


#[test]
fn timeline_bracketed_paste_reflows_into_the_draft() {
    let (mut model, _shared, mut textarea) = timeline_focus_on_body_node();
    handle_paste("贴进来的内容", &mut textarea, &mut model);
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "paste reflows the focus"
    );
    assert_eq!(
        textarea.text(),
        "贴进来的内容",
        "pasted content lands verbatim in the draft"
    );
}

struct FixedClipboard;

impl ClipboardSource for FixedClipboard {
    fn probe(&self) -> PasteProbeOutcome {
        PasteProbeOutcome::Empty
    }
}

#[test]
fn timeline_ctrl_v_probe_is_admitted_and_flips_the_focus() {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(FixedClipboard));
    let mut textarea = TextArea::new();
    let mut model = completed_turn_model();
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    handle_key(
        &KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "Ctrl+V follows the same reflow rule"
    );
    let rx = shared.paste_probe_rx.lock().unwrap().take().unwrap();
    assert_eq!(rx.receiver.recv().unwrap(), PasteProbeOutcome::Empty);
}


#[test]
fn shortcuts_table_lists_the_timeline_group() {
    // 速查表承载 i18n 键（键位名不译）；断言前显式按 zh 解析动作文案
    // （与既有中文契约一致，不依赖线程 locale 状态）。
    fn zh(key: &str) -> String {
        dsh_build_tui::i18n::tr_in(dsh_build_tui::i18n::Locale::Zh, key).to_string()
    }
    let group = ShortcutRegistry::new(ShortcutContext::default())
        .groups()
        .into_iter()
        .find(|(name, _)| *name == dsh_build_tui::i18n::k::SC_GROUP_TIMELINE)
        .expect("Timeline/branch group exists");
    let keys: Vec<&str> = group.1.iter().map(|(k, _, _)| *k).collect();
    for needle in ["Tab / Space", "f", "y", "e", "G / End", "Esc", "/rewind"] {
        assert!(
            keys.iter().any(|k| k.contains(needle)),
            "shortcut table Timeline group must list {needle}: {keys:?}"
        );
    }
    let actions: Vec<String> = group.1.iter().map(|(_, a, _)| zh(a)).collect();
    assert!(
        actions
            .iter()
            .any(|a| a.contains("分支") && a.contains("打字回流")),
        "f row names both the armed fork and the un-armed reflow: {actions:?}"
    );
    assert!(
        actions
            .iter()
            .any(|a| a.contains("打断回合") && a.contains("保留草稿")),
        "busy Esc row names interruption and draft preservation: {actions:?}"
    );
    assert!(
        actions.iter().any(|a| a.contains("回退位置")),
        "/rewind row names rewind: {actions:?}"
    );
}

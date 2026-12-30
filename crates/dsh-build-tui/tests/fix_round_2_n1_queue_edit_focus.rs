//! 回归： 队列条目编辑态单个 Esc 误取消运行中
//! 的模型回合并连带丢条目。
//!
//! 根因：编辑回装（`consume_queue_edit_load`）只把面板降为 visible-only，未
//! 归还焦点；焦点停在 Timeline 时 `composer_owns_text_input` 为假，编辑态
//! Esc 臂哑火，键落入 busy-Esc 取消臂（`timeline_reflow_open` 放行）→ 发出
//! cancel → TS 侧 `agent.cancel`（无 keepInbox）按 DSH 默认丢弃 Inbox 队列。
//!
//! 修复锁定三层：① 编辑回装即焦点归还 Composer（Grok enter_queue_edit
//! `set_active_pane(Prompt)` 同义）；② Esc/Enter 保存由编辑态拦截，
//! 空输入的 Ctrl+C 保持编辑；③ Esc 结束编辑后还原草稿，焦点回到队列。
//! 关掉聚焦的队列后，聊天态 Esc 可以取消回合。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction};
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::tui::{TimelineModel, handle_key};

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn drain(shared: &SharedState) -> Vec<TuiAction> {
    shared.sink.lock().unwrap().drain()
}

/// 复现环境：回合进行中（真实 running turn 武装 busy）+ 已入队 prompt
/// 条目 + 手动打开持键盘的队列面板。这里刻意不用 running shell 行：
/// 把 shell 运行中的 Ctrl+C 留给停 shell，本文件的编辑拦截契约
/// 以普通代理回合为背景（ shell 臂由 fix_round_1 单独锁定）。
fn busy_with_queued_row() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, "turn", json!({ "turn": 1 })));
    model.apply(&control(
        "submission_queue",
        json!({ "items": [
            { "id": "p1", "kind": "prompt", "state": "queued",
              "summary": "队列二 queue-two", "cancellable": true,
              "steerable": false }
        ] }),
    ));
    model.queue_mut().open();
    assert!(model.agent_busy(), "pre-condition: turn in flight");
    model
}

/// 进入编辑态（TS queue_edit_load 回推 + 帧循环顶部消费）。
fn enter_edit(model: &mut TimelineModel, textarea: &mut TextArea) {
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "队列二 queue-two" }),
    ));
    assert!(model.consume_queue_edit_load(textarea), "edit entered");
}


/// 的模型级复现：编辑回装时焦点在 Timeline（用户回读期间 Tab 过
/// 去，帧 04-queue-edit-restore 实况）。修复①：回装即焦点归还 Composer；
/// 原缺陷路径（Esc → busy 取消臂 → cancel）必须不触发。
#[test]
fn n1_edit_load_returns_focus_and_esc_abandons_edit_only() {
    let mut model = busy_with_queued_row();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    textarea.set_text("正在输入的草稿");
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);

    enter_edit(&mut model, &mut textarea);
    assert_eq!(textarea.text(), "队列二 queue-two", "row text loaded");
    assert!(
        model.fullscreen_focus() == FullscreenFocus::Composer,
        "修复①：编辑回装即焦点归还 composer（Grok set_active_pane(Prompt)），\
         实际 {:?}",
        model.fullscreen_focus()
    );

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert!(
        !actions.iter().any(|a| a.r#type == "cancel"),
        "N-1：编辑态 Esc 绝不发出 cancel（原缺陷误杀回合），实际 {actions:?}"
    );
    // Esc 结束编辑时总是补发 final 写回，由 host 给出
    // 真实成功/失败回执；它仍不取消回合，也不改写队列条目身份。
    assert_eq!(actions.len(), 1, "finish flushes one final write");
    assert_eq!(actions[0].r#type, "queue-edit-sync");
    assert_eq!(actions[0].scope.as_deref(), Some("final"));
    assert_eq!(actions[0].submission_id.as_deref(), Some("p1"));
    assert_eq!(textarea.text(), "正在输入的草稿", "结束编辑还原编辑前草稿");
    assert!(model.queue_editing().is_none(), "编辑态退出");
    assert!(
        model.queue().items().iter().any(|item| item.id == "p1"),
        "条目存活断言：队列投影里 p1 原样保留（未派发未取消）"
    );
    assert!(model.agent_busy(), "回合不受放弃编辑影响");
    assert!(model.queue_has_keyboard(), "Esc 结束编辑后回到队列");
    assert_eq!(model.queue().selected_id(), Some("p1"));

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "Esc 先退出队列聚焦");
    assert!(!model.queue_has_keyboard());
    assert!(model.queue_open(), "非空队列按 Esc 保留队列面板可见");

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain(&shared)
            .iter()
            .map(|a| a.r#type.as_str())
            .collect::<Vec<_>>(),
        vec!["cancel"]
    );
    assert_eq!(textarea.text(), "正在输入的草稿");
}

/// 焦点漂移纵深：编辑中途 Tab 切走焦点（fullscreen Tab 无条件 toggle，无法
/// 从入口层禁止），Esc 仍必须按编辑态拦截 —— 修复②的臂级不变量。
#[test]
fn n1_esc_after_focus_drift_still_abandons_edit_only() {
    let mut model = busy_with_queued_row();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    textarea.set_text("前置草稿");

    enter_edit(&mut model, &mut textarea);
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert!(model.fullscreen_focus() == FullscreenFocus::Timeline);

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert!(
        !actions.iter().any(|a| a.r#type == "cancel"),
        "修复②：编辑拦截臂与焦点无关——漂移态 Esc 仍结束编辑，实际 {actions:?}"
    );
    assert_eq!(textarea.text(), "前置草稿", "草稿还原");
    assert!(model.queue_editing().is_none());
    assert!(
        model.queue().items().iter().any(|item| item.id == "p1"),
        "条目存活：漂移态 Esc 同样不得连带取消队列"
    );
}


/// 编辑态裸 Enter（非空）= 结束编辑并写回一次，
/// 守卫加宽后焦点漂移态同样成立，否则「Enter 完成」提示在漂移态哑火、
/// Enter 落入 Timeline 查看臂。
#[test]
fn n1_enter_saves_from_drifted_focus() {
    let mut model = busy_with_queued_row();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    textarea.set_text("前置草稿");

    enter_edit(&mut model, &mut textarea);
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    textarea.set_text("队列二（已编辑）");

    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1, "漂移态 Enter 保存恰好一个 action");
    assert_eq!(actions[0].r#type, "queue-edit-sync");
    assert_eq!(actions[0].submission_id.as_deref(), Some("p1"));
    assert_eq!(actions[0].text.as_deref(), Some("队列二（已编辑）"));
    assert!(model.queue_editing().is_none(), "结束后退出编辑");
    assert_eq!(textarea.text(), "前置草稿", "编辑前草稿还原（D1 无条件）");
}

/// 编辑态空文本 Ctrl+C 保留本次编辑并回列表。
/// 漂移态不得落入 busy 取消臂误杀回合。
#[test]
fn n1_ctrl_c_empty_edit_returns_to_list_without_cancelling() {
    let mut model = busy_with_queued_row();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    enter_edit(&mut model, &mut textarea);
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    textarea.set_text("");

    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = drain(&shared);
    assert!(
        !actions.iter().any(|a| a.r#type == "cancel"),
        "空编辑框 Ctrl+C 不取消回合，实际 {actions:?}"
    );
    assert!(actions.is_empty(), "Ctrl+C does not write a partial edit");
    assert!(model.queue_editing().is_none() && model.queue_has_keyboard());
    enter_edit(&mut model, &mut textarea);
    assert!(textarea.text().is_empty(), "本次未交的清空也可找回");
    assert!(textarea.text().is_empty(), "空前置草稿还原为空（D1）");
    assert!(
        model.queue().items().iter().any(|item| item.id == "p1"),
        "条目存活：Ctrl+C 不触碰队列"
    );
}

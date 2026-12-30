//! `handle_key` / `TimelineModel::apply` 真实入口驱动，事件形状与生产一致。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction};
use dsh_build_tui::tui::{TimelineModel, composer_submit_action, handle_key};

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn event(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

fn ring_payload() -> serde_json::Value {
    json!({
        "revision": 3,
        "currentValue": "read-only",
        "options": [
            { "value": "read-only", "name": "Read-only", "sandbox": "read-only" },
            { "value": "workspace-write", "name": "Workspace Write",
              "sandbox": "workspace-write" },
            { "value": "danger-full-access", "name": "Danger",
              "sandbox": "danger-full-access" }
        ]
    })
}

fn drain(shared: &SharedState) -> Vec<TuiAction> {
    shared.sink.lock().unwrap().drain()
}

/// 一条前台 shell 的队列投影行（TS 侧 lane 拿到槽位后的形状）。
fn shell_row(id: &str) -> serde_json::Value {
    json!({
        "id": id, "kind": "shell", "state": "running",
        "summary": "sleep 8", "cancellable": false, "steerable": false
    })
}

/// Rust 提交路径产出的 pending shell 副本（`accepted=false`，等宿主回执）。
fn push_pending_shell(model: &mut TimelineModel, id: &str) {
    model.note_shell_submit(
        id.into(),
        "!sleep 8".into(),
        "sleep 8".into(),
        Vec::new(),
        false,
    );
}


/// 起前台 shell 运行期不写会话日志（`shell_blocks` 到落定载体才出现
/// 条目），在途信号来自队列快照的 `kind=shell`、`state=running` 行 —— 但该行
/// 只有在宿主 `shell-submit-accepted`（`activeShell` 已置位、execute 即将
/// 发生）到达后才代表「shell 真的开始了」。
/// （追补 2 选项 A）：它必须计入 busy，
/// 但取消手势只认 Ctrl+C 且草稿保留；Esc 永不取消前台 shell。
#[test]
fn in_flight_foreground_shell_only_interrupts_from_chat_with_escape() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    push_pending_shell(&mut model, "shell-1");
    model.apply(&control(
        "submission_queue",
        json!({ "items": [ shell_row("shell-1") ] }),
    ));
    model.apply(&control(
        "shell-submit-accepted",
        json!({ "submissionId": "shell-1" }),
    ));
    assert!(
        model.agent_busy(),
        "已接收的前台 shell（队列 running 行 + accepted 回执）必须计入 busy"
    );
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());

    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(drain(&shared).is_empty());
    assert!(textarea.text().is_empty());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "cancel");
}

/// 真实时序（定向核实）：提交 lane 一旦拿到槽位就把 shell 行标成
/// `running`，但 lane 任务此刻还停在 `agent.whenIdle()`（idle barrier）——
/// 插件尚未设置 `activeShell`、也还没发 `shell-submit-accepted`。该等待窗口
/// 里普通代理回合可能仍在跑：队列行不得把前台 shell 提前「点亮」，否则第一
/// 发 Ctrl+C 会取消代理回合却保留草稿，Esc 也会被错误吞掉。
#[test]
fn idle_barrier_wait_keeps_the_agent_turn_cancel_ladder() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&event(1, "turn", json!({ "turn": 1 })));
    push_pending_shell(&mut model, "shell-wait");
    model.apply(&control(
        "submission_queue",
        json!({ "items": [ shell_row("shell-wait") ] }),
    ));
    assert!(model.agent_busy(), "运行中的代理回合才是当前工作");
    assert!(model.shortcuts_line(true).is_none());

    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        drain(&shared).is_empty(),
        "等待窗口里第一发 Ctrl+C 只清草稿，不得发 cancel"
    );
    assert_eq!(textarea.text(), "", "草稿按普通回合阶梯清空");

    // 非 `!` 草稿（无 shell 补全菜单抢占 Esc）→ 忙时 Esc 同样不取消
    // 只提示 Ctrl+C；等待窗口不是 shell，不得被 Esc 误杀。
    textarea.set_text("hello");
    textarea.set_cursor(5);
    model.update_command_menu(textarea.text());
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert!(
        actions.iter().any(|a| a.r#type == "cancel"),
        "忙时 Esc 取消当前代理回合: {actions:?}"
    );
    assert_eq!(textarea.text(), "hello", "Esc 保留草稿");
}

/// 等待中 → 执行中：宿主 `shell-submit-accepted` 到达后同一队列行才成为前台
/// shell（聊天 Ctrl+C 不打断已接收的 Shell）；行消失后立即回落，不因 pending 副本
/// 残留把前台声明卡死。
#[test]
fn shell_becomes_foreground_only_on_the_accepted_receipt() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    push_pending_shell(&mut model, "shell-go");
    model.apply(&control(
        "submission_queue",
        json!({ "items": [ shell_row("shell-go") ] }),
    ));

    // 尚未 accepted（idle barrier 等待中）：普通阶梯，先清草稿。
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(drain(&shared).is_empty(), "未开始 → 不发 cancel");
    assert_eq!(textarea.text(), "");

    assert!(model.has_draft_stash());
    assert!(!model.agent_busy());
    // 宿主接收回执（activeShell 已置位、execute 即将发生）：前台 shell。
    model.apply(&control(
        "shell-submit-accepted",
        json!({ "submissionId": "shell-go" }),
    ));
    assert!(model.agent_busy());
    textarea.set_text("!sh");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = drain(&shared);
    assert_eq!(
        actions.iter().filter(|a| a.r#type == "cancel").count(),
        0,
        "已开始 → 聊天 Ctrl+C 不取消 Shell: {actions:?}"
    );
    assert_eq!(textarea.text(), "!sh", "occupied stash keeps both drafts");
    assert!(model.has_draft_stash());
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "!ls");

    // 执行落定：TS 在 lane finally 里 forget + 推空快照 → 前台声明回落。
    model.apply(&control("submission_queue", json!({ "items": [] })));
    assert!(!model.agent_busy());
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        drain(&shared).is_empty(),
        "行消失后回到普通阶梯（pending 副本残留不得卡住前台）"
    );
    assert_eq!(textarea.text(), "!ls");
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "!sh",
        "the accepted shell did not consume either draft"
    );
    assert!(drain(&shared).is_empty());
}

/// accepted 回执按 submissionId 与队列行配对：更早的 shell 副本残留（取消
/// 无输出时没有落定载体清理）不得把下一发仍在等待的 shell 提前点亮。
#[test]
fn stale_accepted_submit_does_not_arm_a_waiting_shell_row() {
    let mut model = TimelineModel::new();
    push_pending_shell(&mut model, "shell-old");
    model.apply(&control(
        "shell-submit-accepted",
        json!({ "submissionId": "shell-old" }),
    ));
    push_pending_shell(&mut model, "shell-new");
    model.apply(&control(
        "submission_queue",
        json!({ "items": [ shell_row("shell-new") ] }),
    ));

    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        drain(&shared).is_empty(),
        "残留的 accepted 副本不得武装新行的前台声明"
    );
    assert_eq!(textarea.text(), "");
}

/// 后台 `!cmd &` 的启动窗口不得声明前台 shell。真实时序：TS 的 lane 行过
/// idle barrier 后同样收到 `shell-submit-accepted`（payload 只有
/// `submissionId`），但只有非后台提交才设置 `activeShell`
/// （`r2-shell-runtime.test.ts`: background shells are not
/// foreground-cancellable）。若 Rust 把这条回执当开始信号，后台 job 启动的
/// 窗口里 `agent_busy()` 短暂为真、底行改成「Ctrl+C 停止」、普通回合的
/// Ctrl+C 清草稿阶梯被吞——而 TS 的 cancel 没有 activeShell 可停。前台/后台
/// 的区分是 旧提交记录携带的 `background` 字段。
#[test]
fn background_shell_start_window_never_claims_the_foreground() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    let id = "legacy-background".to_owned();
    model.note_shell_submit(
        id.clone(),
        "!sleep 8 &".into(),
        "sleep 8".into(),
        Vec::new(),
        true,
    );
    model.apply(&control(
        "submission_queue",
        json!({ "items": [ shell_row(&id) ] }),
    ));
    model.apply(&control(
        "shell-submit-accepted",
        json!({ "submissionId": id }),
    ));
    assert!(
        model.pending_shell_submits()[0].accepted,
        "后台启动同样会收到 accepted 回执——所以不能只凭 accepted 声明前台"
    );

    assert!(!model.agent_busy(), "后台 job 启动窗口不拥有前台 busy");
    textarea.set_text("!ls");
    textarea.set_cursor(3);
    model.update_command_menu(textarea.text());
    assert!(model.shortcuts_line(true).is_none());
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        drain(&shared).is_empty(),
        "后台启动窗口里 Ctrl+C 走普通阶梯，不发 cancel"
    );
    assert_eq!(textarea.text(), "", "普通阶梯清空草稿");
}

/// 边界保持：shell 行仍排队（state=queued）与普通排队 prompt 行都**不**
/// 武装 busy —— Esc 不取消未开跑的条目（队列行级 `x` 才是取消通道）。
#[test]
fn queued_shell_and_prompt_rows_do_not_arm_busy() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "submission_queue",
        json!({ "items": [
            { "id": "shell-2", "kind": "shell", "state": "queued",
              "summary": "sleep 8", "cancellable": true, "steerable": false },
            { "id": "msg-1", "kind": "prompt", "state": "queued",
              "summary": "hi", "cancellable": true, "steerable": false }
        ] }),
    ));
    assert!(
        !model.agent_busy(),
        "queued 行不是在途工作，busy-Esc 不得触发"
    );
}


/// 起进程内切换（/resume、/new 重绑、fork/rewind）推 `session_reset`，
/// Rust 清权限环（会话派生呈现态）；环数据面只来自 TS 的
/// `permission_presets` 控制事件。本测试锁定 Rust 半边契约：reset 清环 →
/// Shift+Tab 死 → TS 补推 `permission_presets` 后环即刻恢复（缺失的补推
/// 在 TS 侧 index.ts 的 picker 路径 chat-start 块 —— 直启路径已有）。
#[test]
fn session_reset_clears_ring_and_repush_restores_shift_tab() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_presets", ring_payload()));
    assert!(model.permission_cycle_ready(), "环到位即可循环");

    model.apply(&control(
        "session_reset",
        json!({ "sessionId": "s2", "generation": 1 }),
    ));
    assert!(
        !model.permission_cycle_ready(),
        "session_reset 清环（上一会话的呈现态）"
    );
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(
        drain(&shared).is_empty(),
        "环缺失时 BackTab 零消费（验收 D-9 读数）"
    );

    // TS 补推（修复轮合同）：环恢复，BackTab 立即走官方命令通道。
    model.apply(&control(
        "permission_presets",
        json!({
            "revision": 3,
            "currentValue": "workspace-write",
            "options": [
                { "value": "read-only", "name": "Read-only", "sandbox": "read-only" },
                { "value": "workspace-write", "name": "Workspace Write",
                  "sandbox": "workspace-write" },
                { "value": "danger-full-access", "name": "Danger",
                  "sandbox": "danger-full-access" }
            ]
        }),
    ));
    assert!(model.permission_cycle_ready());
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(
        drain(&shared).is_empty(),
        "workspace-write 的下一步是 danger —— 不盲扫，开确认面"
    );
    assert!(
        model.is_permission_picker_open(),
        "危险预设到达 = 打开既有 /permission 确认面（双 Enter）"
    );
    assert_eq!(
        model.permission_picker().unwrap().cursor,
        2,
        "光标落 danger 行"
    );
}


/// 合同：行尾 `\` + 发送方向 Enter → 折入**真实换行**而不
/// 发送；后续发送携带该换行（Session Log 探针读数 `line-one\nline-two`）。
#[test]
fn trailing_backslash_enter_folds_newline_and_submit_carries_it() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("line-one\\");
    // 真实输入光标必然紧跟行尾 `\`（set_text 不移光标是夹具差异）。
    textarea.set_cursor(textarea.text().len());

    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "救援 Enter 不发送（防误发）");
    assert_eq!(
        textarea.text(),
        "line-one\n",
        "吞掉反斜杠并折入真实换行（grok apply_backslash_continuation 同构）"
    );

    textarea.insert_str("line-two");
    let action =
        composer_submit_action(&mut textarea, &mut model).expect("普通草稿 Enter 产生 submit");
    assert_eq!(action.r#type, "submit");
    assert_eq!(
        action.text.as_deref(),
        Some("line-one\nline-two"),
        "发送文本携带真实换行（Session Log 事实源同形）"
    );
}

//! Rust 反馈层（grok-experience-,
//! note rev 7; 对照 `the original Grok Build target spec` §3e/§3f/§3g/
//! - 状态单行（结构串、灰阶段、retry/取消投影、idle 隐藏）;
//! - 队列可见性三反馈（busy 提示条、`· 队列 N` 段、乐观气泡、浮层自动弹出）;
//! - ✓/⚠/✗ 反馈分流;
//! 回合完成标记与「不进 copy/选区、不动焦点/follow」负向断言;
//! - 补全菜单选中高亮 + 选中项滚动可见;
//! - resume_picker 浮层往返（resume-apply）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::theme::palette;
use dsh_build_tui::tui::{TimelineModel, handle_key, handle_resume_picker_key};
use ratatui::style::Color;
use serde_json::json;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn line_text(line: &ratatui::text::Line<'_>) -> String {
    line.to_string()
}

/// activity/queueBadge/queuedBubble 进状态目录后，Rust boot 占位
/// 仍全关（默认值唯一权威在 TS；`status_config` 在首次 live/replay 前到达）。
/// 这些用例显式启用对应条目，等价于插件推来的默认 effective（气泡除外，
/// 其默认关由 TS 目录决定，本文件用 `queuedBubble` 用例单独钉住）。
fn enable_feedback(model: &mut TimelineModel, ids: &[&str]) {
    let items: serde_json::Map<String, serde_json::Value> =
        ids.iter().map(|id| (id.to_string(), json!(true))).collect();
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": items }),
    ));
}

fn fg_of(line: &ratatui::text::Line<'_>) -> Option<Color> {
    line.spans.first().and_then(|span| span.style.fg)
}


#[test]
fn rstatus_is_hidden_when_idle_and_zero_height() {
    let mut model = TimelineModel::new();
    assert!(!model.turn_status_visible());
    assert!(model.turn_status_line(100).is_none(), "idle → 0 高");
}

#[test]
fn rstatus_busy_structure_is_activity_then_adjacent_timer_and_queue() {
    let mut model = TimelineModel::new();
    enable_feedback(&mut model, &["activity", "queueBadge"]);
    // turn/start（envelope time 供完成标记; 状态行进入 busy）。
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    assert!(model.turn_status_visible());
    let line = model.turn_status_line(100).expect("busy shows the row");
    let text = line_text(&line);
    assert!(
        text.starts_with("运行中"),
        "ordinary running state has no leading play arrow: {text}"
    );
    assert!(text.contains("运行中"), "活动文案中文: {text}");
    // Exactly one elapsed reading, right after the activity text (not a
    // right-aligned second clock). Chinese durations use 秒.
    assert!(
        text.starts_with("运行中 "),
        "timer is attached to the activity text: {text}"
    );
    assert_eq!(
        text.matches('秒').count(),
        1,
        "only the turn timer remains: {text}"
    );

    // 队列 N 段（§3g③）：快照推送后出现在活动段之后、格式 `· 队列 N`。
    model.apply(&control(
        "submission_queue",
        json!({ "items": [
            {"id": "a", "kind": "prompt", "state": "queued", "summary": "排队消息",
             "cancellable": true, "steerable": false}
        ]}),
    ));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(text.contains("· 队列 1"), "队列 hint 段: {text}");

    // turn/end → idle 复原（隐藏）。
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    assert!(model.turn_status_line(100).is_none(), "idle 隐藏");
}

#[test]
fn rstatus_waiting_confirmation_and_thinking_labels() {
    let mut model = TimelineModel::new();
    enable_feedback(&mut model, &["activity"]);
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c1", "reason": "r" }),
    ).with_control(true));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(text.contains("等待确认"), "{text}");

    // thinking 活动段（t3: 文案 #c8c8c8 text_secondary）。
    let mut model = TimelineModel::new();
    enable_feedback(&mut model, &["activity"]);
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "text": "", "thinking": "…" }),
    ));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(text.contains("思考中"), "{text}");
}

#[test]
fn rstatus_cancelling_shows_until_turn_end_resets_it() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.set_cancelling_for_test(true);
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(text.contains("取消中…"), "grace 窗口提示: {text}");
    // 随 turn/end 复原。
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted", "reason": "user" } }),
    ));
    assert!(!model.turn_status_visible());
    let later = model
        .turn_status_line(100)
        .map(|l| l.to_string())
        .unwrap_or_default();
    assert!(!later.contains("取消中…"), "turn/end 复原: {later}");
}

#[test]
fn rstatus_retry_projection_is_yellow_and_cleared_by_retry_started() {
    // Fullscreen 的 Retry mutation 不再是 no-op（只投影）——
    // 状态行投影「⏳ 重试中 · <headline>」黄。
    let mut model = TimelineModel::new();
    enable_feedback(&mut model, &["activity"]);
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "llm_retry",
        json!({ "failure": "rate limit (429)" }),
    ));
    assert!(model.fullscreen().retrying().is_some(), "Fullscreen 投影");
    let line = model.turn_status_line(100).unwrap();
    let text = line_text(&line);
    // Stage 4 concise state + a labelled wait duration. The raw provider
    // cause is not crammed into the status row any more.
    assert!(text.starts_with("↻ 重试中 · 已等"), "{text}");
    assert!(!text.contains("rate limit"), "raw cause stays out: {text}");
    assert_eq!(fg_of(&line), Some(palette().warning), "整行黄");
    // The raw provider cause is readable in the retry detail block instead.
    let tail = model
        .live_tail()
        .into_iter()
        .find(|(kind, _)| format!("{kind:?}").contains("Retrying"))
        .map(|(_, lines)| {
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    assert!(tail.contains("重试原因"), "{tail}");
    assert!(tail.contains("rate limit (429)"), "{tail}");
    // 下一次 attempt 开始 → 投影清除。
    model.apply(&ev(3, "llm_retry_started", json!({})));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(!text.contains("重试中"), "{text}");
}


#[test]
fn command_hint_split_success_warning_error_and_neutral() {
    let p = palette();
    let mut model = TimelineModel::new();

    model.apply(&control(
        "command_result",
        json!({ "text": "已保存", "outcome": "success" }),
    ));
    let line = model.command_hint_line().unwrap();
    assert!(line_text(&line).starts_with("✓ "), "{:?}", line_text(&line));
    assert_eq!(fg_of(&line), Some(p.accent_success));

    model.apply(&control(
        "command_result",
        json!({ "text": "受限", "outcome": "warning" }),
    ));
    let line = model.command_hint_line().unwrap();
    assert!(line_text(&line).starts_with("! "));
    assert_eq!(fg_of(&line), Some(p.warning));

    model.apply(&control(
        "command_result",
        json!({ "text": "fork 失败", "outcome": "error" }),
    ));
    let line = model.command_hint_line().unwrap();
    assert!(line_text(&line).starts_with("✗ "));
    assert_eq!(fg_of(&line), Some(p.accent_error));

    // 旧载荷/中性文案（契约）：无前缀、灰阶 —— 向后兼容。
    model.apply(&control(
        "command_result",
        json!({ "text": "输入参数后回车" }),
    ));
    let line = model.command_hint_line().unwrap();
    let text = line_text(&line);
    assert_eq!(text, "输入参数后回车", "中性无前缀: {text}");
    assert_eq!(
        fg_of(&line),
        Some(p.text_primary),
        "neutral uses default fg"
    );
    assert_eq!(
        line.spans[0]
            .style
            .add_modifier
            .contains(ratatui::style::Modifier::DIM),
        dsh_build_tui::theme::color_support() != dsh_build_tui::theme::ColorSupport::Mono
    );
}

#[test]
fn copy_result_does_not_replace_the_command_hint() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "command_result",
        json!({ "text": "Existing command hint" }),
    ));
    for result in [
        json!({ "ok": true }),
        json!({ "ok": false, "reason": "denied" }),
    ] {
        model.apply(&control("copy_result", result));
        assert!(line_text(&model.command_hint_line().unwrap()).contains("Existing command hint"));
    }
}


fn queue_snapshot(payload: serde_json::Value) -> PresentationEvent {
    control("submission_queue", payload)
}

#[test]
fn resident_shortcuts_stay_hidden_while_idle_and_busy() {
    let mut model = TimelineModel::new();
    assert!(model.shortcuts_line(true).is_none());
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    assert!(model.shortcuts_line(true).is_none());
}

#[test]
fn queue_panel_auto_opens_on_zero_to_n_edge_and_auto_closes_when_drained() {
    let mut model = TimelineModel::new();
    assert!(!model.queue_open());
    model.apply(&queue_snapshot(json!({ "items": [
        {"id": "a", "kind": "prompt", "state": "queued", "summary": "m1",
         "cancellable": true, "steerable": false}
    ]})));
    assert!(model.queue_open(), "入队即自动可见（visible-only）");
    // 纠偏①（golden 发现①）：auto-open 面板 visible-only —— 键盘仍归
    // composer，且不构成模态（composer 焦点/光标不受影响）。
    assert!(
        !model.queue_has_keyboard(),
        "auto-open 面板不抢键盘（golden 发现①回归锚）"
    );
    assert!(
        !model.modal_overlay_open(),
        "auto-open 面板非模态：composer 焦点不灭"
    );

    // 系统自动打开且未被用户操作 → 清空后自动收起。
    model.apply(&queue_snapshot(json!({ "items": [] })));
    assert!(!model.queue_open(), "auto-opened 面板随队列清空收起");

    // 打开空队列不预留下一条消息的键盘焦点。
    model.open_queue();
    assert!(
        !model.queue_has_keyboard(),
        "空队列不持键盘（#4a-4：面板键位无作用对象）"
    );
    model.apply(&queue_snapshot(json!({ "items": [
        {"id": "b", "kind": "prompt", "state": "queued", "summary": "m2",
         "cancellable": true, "steerable": false}
    ]})));
    assert!(model.queue_open() && !model.queue_has_keyboard());
    model.open_queue();
    assert!(model.queue_has_keyboard(), "有待发项时显式聚焦才接管键盘");

    // 队列排空 → 面板收起 + 键盘释放，
    // 空壳面板与「↑↓ 选择 · e 编辑 · Ctrl+Enter 发送」提示条不再残留
    // （旧「手动面板保持」契约被 #4a-4 取代：排空后键位全部失效）。
    model.apply(&queue_snapshot(json!({ "items": [] })));
    assert!(!model.queue_open(), "排空后面板收起（#4a-4 回归锚）");
    assert!(
        !model.queue_has_keyboard(),
        "排空后键盘释放（#4a-4 回归锚）"
    );
}

#[test]
fn auto_opened_queue_pane_leaves_printable_keys_with_the_composer() {
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&queue_snapshot(json!({ "items": [
        {"id": "a", "kind": "prompt", "state": "queued", "summary": "m1",
         "cancellable": true, "steerable": false}
    ]})));
    assert!(model.queue_open() && !model.queue_has_keyboard());
    // 面板在屏，可打印键直达 composer 草稿（分发期判定，键盘分发路径）。
    handle_key(&key(KeyCode::Char('a')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "a", "auto-open 面板不夺可打印键");
    // Stage 4: the Ctrl+; chord is retired — it must not take the keyboard
    // (and must not silently open a hidden surface). `/queue` is the explicit
    // entry that hands the pane the keyboard.
    handle_key(
        &KeyEvent::new(KeyCode::Char(';'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.queue_has_keyboard(),
        "the retired Ctrl+; chord never takes the keyboard"
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert!(actions.is_empty(), "no action from a retired chord");
    model.open_queue();
    assert!(model.queue_has_keyboard(), "/queue 接管后键盘归面板");
}

#[test]
fn queue_segment_follows_the_latest_snapshot() {
    let mut model = TimelineModel::new();
    enable_feedback(&mut model, &["activity", "queueBadge"]);
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&queue_snapshot(json!({ "items": [
        {"id": "a", "kind": "prompt", "state": "queued", "summary": "排队锚甲",
         "cancellable": true, "steerable": false}
    ]})));
    assert!(
        line_text(&model.turn_status_line(100).unwrap()).contains("· 队列 1"),
        "快照 1 项 → 队列段 1"
    );

    model.apply(&queue_snapshot(json!({ "items": [] })));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(!text.contains("队列"), "残留队列段: {text}");
}


fn prompt_row(id: &str, summary: &str) -> serde_json::Value {
    json!({
        "id": id, "kind": "prompt", "state": "queued", "summary": summary,
        "cancellable": true, "steerable": false
    })
}

fn shell_row(id: &str) -> serde_json::Value {
    json!({
        "id": id, "kind": "shell", "state": "running", "summary": "cargo test",
        "cancellable": false, "steerable": false
    })
}

/// Rust boot 占位：三项目录条目已存在但全关（默认值唯一权威在 TS，
/// `status_config` 在首次 live/replay 前到达）；不凭写死项造行/气泡。
#[test]
fn feedback_catalog_items_are_off_at_rust_boot() {
    let mut model = TimelineModel::new();
    for id in ["activity", "queueBadge"] {
        assert_eq!(
            model.status_items().get(id),
            Some(&false),
            "{id} boot 占位关闭"
        );
    }
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    assert!(
        model.turn_status_line(100).is_none(),
        "activity/queueBadge 全关且无 retry/取消 → 0 高"
    );
    model.apply(&queue_snapshot(json!({ "items": [prompt_row("a", "隐")] })));
    assert!(
        model.turn_status_line(100).is_none(),
        "有 held 行但 chip 关闭 → 行仍不占位"
    );
}

#[test]
fn activity_item_gates_only_the_activity_cluster() {
    let mut model = TimelineModel::new();
    enable_feedback(&mut model, &["activity"]);
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(text.starts_with("运行中"), "{text}");

    // activity 开、queueBadge 关：活动行保留，held chip 不出现。
    model.apply(&queue_snapshot(json!({ "items": [prompt_row("a", "甲")] })));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(text.contains("运行中"), "{text}");
    assert!(!text.contains("队列 1"), "queueBadge 关: {text}");

    // activity 关、queueBadge 开：行仍在，只由 chip 组成，无行首孤立分隔符。
    enable_feedback(&mut model, &["queueBadge"]);
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(!text.contains('▶'), "活动标签关: {text}");
    assert!(text.starts_with("队列 1"), "行首分隔符被去掉: {text}");
}

#[test]
fn queue_badge_counts_only_held_rows() {
    let mut model = TimelineModel::new();
    enable_feedback(&mut model, &["activity", "queueBadge"]);
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&queue_snapshot(json!({
        "items": [prompt_row("a", "甲"), shell_row("s")]
    })));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(
        text.contains("· 队列 1"),
        "running shell 不计入 held: {text}"
    );

    // 只剩已交付的 running shell（held=0）→ chip 消失，活动行照常。
    model.apply(&queue_snapshot(json!({ "items": [shell_row("s")] })));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(!text.contains("队列"), "held=0 不显示 chip: {text}");
    assert!(text.contains("运行中"), "活动行仍在: {text}");
}

/// activity/queueBadge 关闭不能藏掉 retry/取消这类关键运行时反馈；
/// 普通活动行仍受目录控制。
#[test]
fn retry_and_cancelling_feedback_ignore_the_feedback_toggles() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "llm_retry",
        json!({ "failure": "rate limit (429)" }),
    ));
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(
        text.contains("重试中"),
        "retry 不受 activity 关闭影响: {text}"
    );

    model.apply(&ev(3, "llm_retry_started", json!({})));
    assert!(
        model.turn_status_line(100).is_none(),
        "普通 busy 行仍受 activity/queueBadge 目录控制"
    );

    model.set_cancelling_for_test(true);
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(
        text.contains("取消中…"),
        "cancelling 不受 activity 关闭影响: {text}"
    );
}


fn shell_event(seq: u64, state: &str, extra: serde_json::Value) -> PresentationEvent {
    let mut payload = json!({
        "executionId": "shell-golden-1",
        "submissionId": "sub-golden-1",
        "command": "sleep 40",
        "cwd": "/tmp",
        "state": state,
        "seq": seq
    });
    if let Some(object) = extra.as_object() {
        for (key, value) in object {
            payload[key.as_str()] = value.clone();
        }
    }
    ev(seq as u32, "dsh-build/shell", payload)
}

#[test]
fn manual_shell_cancel_resets_when_the_shell_node_settles() {
    let mut model = TimelineModel::new();
    // 前台 shell 运行中（无 turn：`agent_busy` 由 running shell block 驱动）。
    model.apply(&shell_event(1, "queued", json!({})));
    model.apply(&shell_event(2, "running", json!({})));
    assert!(model.turn_status_visible(), "busy shell → 状态行在");
    // busy Esc 取消 → cancelling grace。
    model.set_cancelling_for_test(true);
    let text = line_text(&model.turn_status_line(100).unwrap());
    assert!(text.contains("取消中…"), "grace 窗口: {text}");

    // shell 节点终态 = 取消实际完成 → cancelling 复位，状态行回 idle 隐藏
    // （golden 发现②：旧实现停留「取消中… · 队列 1」）。
    model.apply(&shell_event(
        3,
        "cancelled",
        json!({ "errorMessage": "tool call aborted" }),
    ));
    assert!(
        !model.turn_status_visible(),
        "shell 终态复位 cancelling → idle 隐藏"
    );
    assert!(model.turn_status_line(100).is_none(), "0 高，不占位");
}


#[test]
fn call_view_description_stays_reachable_in_the_viewer() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "user_message",
        json!({ "content": "运行 bash 工具并验证工具行呈现" }),
    ));
    // 官方 presenter 把 description 放在 call view（ 探针）。
    model.apply(&ev(
        2,
        "tool_call",
        json!({
            "name": "bash", "callId": "call_golden_bash_1",
            "view": {"card": "terminal", "title": "ls", "description": "列出仓库根目录内容"}
        }),
    ));
    // result view 不带 description —— 结算不得丢掉 call 侧行（golden 发现④）。
    model.apply(&ev(3, "tool_result", json!({
        "name": "bash", "callId": "call_golden_bash_1",
        "view": {"card": "terminal", "title": "ls", "output": "AGENTS.md  crates", "exitCode": 0}
    })));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Tool)
        .expect("tool node")
        .clone();

    // 选中 + 展开卡渲染出 description 行（view 私有 → 以渲染面为断言锚）。
    model.fullscreen_mut().jump_end();
    for _ in 0..8 {
        if model.fullscreen().selected_id() == Some(node.id) {
            break;
        }
        model.fullscreen_mut().move_selection(-1);
    }
    assert_eq!(
        model.fullscreen().selected_id(),
        Some(node.id),
        "选中工具节点"
    );
    if model
        .fullscreen()
        .nodes()
        .iter()
        .any(|n| n.id == node.id && n.collapsed)
    {
        model.fullscreen_mut().toggle_selected_fold();
    }
    let rows = model.fullscreen_mut().viewport(120, 40);
    let text = rows
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("执行 ls"), "展开卡标题: {text}");
    assert!(
        !text.contains("列出仓库根目录内容"),
        "T2: 展开卡标题后直接预览，description 不再占原位行: {text}"
    );
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(120, 40)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer.contains("列出仓库根目录内容"),
        "presenter description 在 Enter 详情可达: {viewer}"
    );
}

#[test]
fn result_view_description_wins_in_the_viewer() {
    // 纠偏④「叠加」侧：result view 自带摘要时不被 call 侧覆盖。
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash", "callId": "c2",
            "view": {"card": "terminal", "title": "t", "description": "call 侧描述锚"}
        }),
    ));
    model.apply(&ev(2, "tool_result", json!({
        "name": "bash", "callId": "c2",
        "view": {"card": "terminal", "title": "t", "description": "result 侧描述锚", "output": "o"}
    })));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Tool)
        .expect("tool node")
        .clone();
    model.fullscreen_mut().jump_end();
    for _ in 0..8 {
        if model.fullscreen().selected_id() == Some(node.id) {
            break;
        }
        model.fullscreen_mut().move_selection(-1);
    }
    if model
        .fullscreen()
        .nodes()
        .iter()
        .any(|n| n.id == node.id && n.collapsed)
    {
        model.fullscreen_mut().toggle_selected_fold();
    }
    let rows = model.fullscreen_mut().viewport(120, 40);
    let text = rows
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("result 侧描述锚"),
        "原位不再有 description 行: {text}"
    );
    assert!(
        !text.contains("call 侧描述锚"),
        "原位不再有 description 行: {text}"
    );
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(120, 40)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer.contains("result 侧描述锚"),
        "result 摘要胜出: {viewer}"
    );
    assert!(
        !viewer.contains("call 侧描述锚"),
        "call 摘要被覆盖: {viewer}"
    );
}


#[test]
fn completion_marker_lands_with_elapsed_and_stays_out_of_copy_selection_follow() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "hi" })));
    let mut settle = ev(2, "assistant_message", json!({ "content": "answer" }));
    settle.time = Some(1_000.0);
    model.apply(&settle);
    let mut start = ev(3, "turn", json!({ "turn": 1 }));
    start.time = Some(1_000.0);
    model.apply(&start);

    // 选中最后一条（assistant），follow 保持——新节点不得改变选择语义。
    let before = (
        model.fullscreen().selected_id(),
        model.fullscreen().follow(),
        model.fullscreen().focus(),
    );

    let mut end = ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    );
    end.time = Some(6_500.0);
    model.apply(&end);

    // the node keeps the plain marker; the durable elapsed is gated by
    // `turnTiming` at render time (legacy/no-map render still shows it).
    let nodes = model.fullscreen().nodes();
    let marker = nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::TurnComplete)
        .expect("completed turn lands the J4-07 marker");
    assert_eq!(marker.title.as_ref(), "回合完成");
    assert!(marker.body.is_empty(), "body 恒空 → copy 永不包含");

    // 负向断言：焦点/follow/选择零变化。
    assert_eq!(
        before,
        (
            model.fullscreen().selected_id(),
            model.fullscreen().follow(),
            model.fullscreen().focus()
        ),
        "完成标记不改焦点/follow/选择"
    );

    // 选区游走永不落在标记上。
    let marker_id = marker.id;
    for _ in 0..3 {
        model.fullscreen_mut().move_selection(1);
        assert_ne!(
            model.fullscreen().selected_id(),
            Some(marker_id),
            "不进选区"
        );
    }

    // copy：无选区时回落最近 Assistant——标记永不成为 copy 源。
    model.fullscreen_mut().move_selection(1);
    let copied = model.fullscreen().copy_text().unwrap();
    assert_eq!(copied, "answer");
}


#[test]
fn completion_menu_window_follows_the_selection_and_highlights_it() {
    let mut model = TimelineModel::new();
    let commands: Vec<serde_json::Value> = (0..12)
        .map(|i| json!({ "name": format!("cmd{i:02}"), "description": "d" }))
        .collect();
    model.apply(&control(
        "commands",
        json!({ "version": 1, "commands": commands }),
    ));
    // 打开菜单（模型内部 menu 状态由 composer 编辑驱动；测试直接驱动同一条
    // update_command_menu 路径的输入面）。
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    assert_eq!(model.completion_menu_rows(8), 8, "12 个候选只渲染 8 行窗口");

    // 选中第 10 项：窗口必须跟随（选中盲移消除）。
    for _ in 0..10 {
        model.menu_move(1);
    }
    let lines = model.completion_menu_lines(80, 8);
    assert_eq!(lines.len(), 8);
    let text = lines.iter().map(line_text).collect::<Vec<_>>().join("\n");
    assert!(text.contains("▎ /cmd10"), "选中行在窗口内: {text}");
    // 选中行整行铺底 = 共享 selection fill（色深 seam 解析）。
    let highlighted = lines
        .iter()
        .any(|line| line.style.bg == Some(dsh_build_tui::theme::selection_row_bg()));
    assert!(highlighted, "选中行整行铺底");
    // 非颜色选择符仍在（无彩色终端也可读）。
    assert!(text.contains("▎ /cmd10"));
}

#[test]
fn long_menu_descriptions_clip_with_an_ellipsis_at_the_width() {
    // （20261101T071556）：补全菜单描述超宽时必须走 `…` 截断，
    // 不能像旧渲染那样在 118 列被硬切（`…non-tr` / `…Markdown draf`）。
    let mut model = TimelineModel::new();
    model.apply(&control(
        "commands",
        json!({ "version": 1, "commands": [
            { "name": "review", "description": "x".repeat(400) }
        ]}),
    ));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    textarea.insert_str("/");
    model.update_command_menu(textarea.text());
    let lines = model.completion_menu_lines(60, 5);
    let text = line_text(&lines[0]);
    assert_eq!(
        unicode_width::UnicodeWidthStr::width(text.as_str()),
        60,
        "menu row fills exactly the width: {text:?}"
    );
    assert!(
        text.ends_with('…'),
        "clip is marked with an ellipsis: {text:?}"
    );
}

#[test]
fn long_retry_detail_wraps_instead_of_cutting_the_status_row() {
    // Stage 4 /the retry status row stays short (state + labelled
    // wait), so no long English provider sentence can be clipped mid-word
    // there; the raw cause soft-wraps in the detail block at the live width.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    let provider =
        "You have reached the API rate limit for free users; upgrade to a Token Plan to continue";
    model.apply(&ev(2, "llm_retry", json!({ "failure": provider })));
    let width = 60;
    let line = model.turn_status_line(width).unwrap();
    let text = line_text(&line);
    assert!(
        unicode_width::UnicodeWidthStr::width(text.as_str()) <= width,
        "status row keeps its width budget: {text:?}"
    );
    assert!(text.contains("重试中") && text.contains("已等"), "{text}");
    assert!(!text.contains("API rate limit"), "{text}");

    // The detail block wraps at the live width and loses no characters.
    let tail = model.live_tail_with_width(width, true);
    let detail = tail
        .into_iter()
        .find(|(kind, _)| format!("{kind:?}").contains("Retrying"))
        .map(|(_, lines)| lines)
        .unwrap_or_default();
    let rows: Vec<String> = detail.iter().map(ToString::to_string).collect();
    assert!(
        rows.iter()
            .all(|row| { unicode_width::UnicodeWidthStr::width(row.as_str()) <= width }),
        "every detail row fits: {rows:?}"
    );
    let joined = rows.join("");
    assert!(
        joined.contains("Token Plan to continue"),
        "no lost tail: {joined}"
    );
}


#[test]
fn resume_picker_roundtrip_open_select_and_cancel() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "resume_picker",
        json!({
            "sessions": [
                {"sessionId": "s1", "title": "修复 flaky", "cwd": "/tmp"},
                {"sessionId": "s2"}
            ],
            "prompt": "选择要恢复的会话"
        }),
    ));
    assert!(model.resume_picker_open(), "浮层打开（阻塞弹层环）");
    assert!(
        model.modal_overlay_open(),
        "登记为不透明模态（composer 光标熄灭）"
    );
    let picker = model.resume_picker().unwrap();
    let rendered = picker
        .render_lines()
        .iter()
        .map(line_text)
        .collect::<Vec<_>>();
    // 「新建会话」行退役（新建归 /new），载荷序即展示序。
    assert!(!rendered.join("\n").contains("新建会话"));
    assert!(rendered.join("\n").contains("修复 flaky"));

    // 首行 Enter → resume-apply 携带 s1（永远非空 id）。
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .expect("Enter emits resume-apply");
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s1"));
    assert!(!model.resume_picker_open(), "确认后浮层关闭");

    // 重开，↓ 后 Enter → 携带 s2；Esc 关闭不 emit。
    model.apply(&control(
        "resume_picker",
        json!({"sessions": [{"sessionId": "s1"}, {"sessionId": "s2"}]}),
    ));
    assert!(handle_resume_picker_key(&key(KeyCode::Down), &mut model).is_empty());
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .unwrap();
    assert_eq!(action.session_id.as_deref(), Some("s2"));

    model.apply(&control(
        "resume_picker",
        json!({"sessions": [{"sessionId": "s1"}]}),
    ));
    // Esc 关模态 emit 恰一次 resume-close（无 token 载荷按
    // None 回传）。
    let action = handle_resume_picker_key(&key(KeyCode::Esc), &mut model)
        .pop()
        .expect("Esc 关模态 emit resume-close");
    assert_eq!(action.r#type, "resume-close");
    assert_eq!(action.snapshot_id, None);
    assert!(!model.resume_picker_open(), "Esc 后浮层关闭");

    // 守卫失败 TS 只发中性 hint → 浮层不弹。
    let mut model = TimelineModel::new();
    model.apply(&control(
        "command_result",
        json!({"text": "运行中不能恢复会话"}),
    ));
    assert!(!model.resume_picker_open());
}


#[test]
fn composer_info_line_shows_multiline_and_backslash_hint_only_in_multiline_mode() {
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = TimelineModel::new();
    assert!(model.composer_info_spans(120).is_empty());
    // Ctrl+M 切开 multiline → 指示 + 反斜杠续行提示随切换显示（§3i）。
    handle_key(
        &KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.multiline_mode());
    let spans = model.composer_info_spans(120);
    let text: String = spans.iter().map(|s| s.content.to_string()).collect();
    assert!(
        text.contains("多行 · 行尾 \\ 换行"),
        "多行指示 + 续行提示: {text}"
    );
}

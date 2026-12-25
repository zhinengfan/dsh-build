//! Phase 2 配置域 acceptance tests（Rust；执行合同
//! `[test: crates/dsh-build-tui/tests/phase2_display_status.rs]`）。
//!
//! 覆盖：
//! - `display_config.minimal` → `VisibilityConfig` 映射（preset 矩阵的
//!   Minimal 视图；未声明字段保持原值）与 legacy `config` 兼容；
//! - `status_config` 过滤 + `status_snapshot` revision 单调 + 状态行格式化
//!   （单行优先 / 两行段边界拆分 / 缺失隐藏 / 紧缩截断省略号 / 分隔符）；
//! - 配置面板预览、范围选择、增量保存及宿主确认前的生效值；
//! - `display_config` 对 live 渲染生效且 insert_before（peek/ack）语义不变。

#[path = "support/active_tab.rs"]
mod active_tab;

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::terminal::Terminal;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use dsh_build_tui::config_picker::PickerRow;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::ScreenMode;
use dsh_build_tui::tui::{
    CommittedKind, KITTY_SCREEN_ALT, KITTY_SCREEN_PRIMARY, LiveTailKind, TimelineModel,
    handle_config_picker_key, kitty_capture_install, kitty_capture_pushed_screens,
    kitty_capture_remove, kitty_primary_handshake, render_frame, restore_terminal,
};

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

/// 控制事件（seq = u32::MAX，control = true —— 与 TS 推送一致）。
fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn display_picker_payload() -> Value {
    json!({
        "catalog": {
            "groups": [
                { "id": "core", "label": "核心", "items": [
                    { "id": "user", "label": "用户消息", "locked": true },
                    { "id": "assistant", "label": "助手回复", "locked": true },
                    { "id": "thinking", "label": "思考" },
                    { "id": "tools", "label": "工具" },
                    { "id": "contextInjection", "label": "上下文注入" },
                ]},
                { "id": "meta", "label": "元信息", "items": [
                    { "id": "turnBoundary", "label": "回合边界" },
                    { "id": "messageClock", "label": "消息时钟" },
                    { "id": "compaction", "label": "压缩", "locked": true },
                    { "id": "unknownFallback", "label": "未知事件" },
                ]},
            ]
        },
        "current": {
            "preset": "default",
            "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "contextInjection": true, "turnBoundary": false, "messageClock": false,
                "compaction": true, "unknownFallback": true,
            }
        },
        // 预览数据源（载荷扩展；verbose 与 default 差异 = turnBoundary
        // 与 tools；debug 全开）。
        "presets": [
            { "id": "default", "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "contextInjection": true, "turnBoundary": false, "messageClock": false,
                "compaction": true, "unknownFallback": true,
            }},
            { "id": "verbose", "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "contextInjection": true, "turnBoundary": true, "messageClock": false,
                "compaction": true, "unknownFallback": true,
            }},
            { "id": "debug", "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "contextInjection": true, "turnBoundary": true, "messageClock": true,
                "compaction": true, "unknownFallback": true,
            }},
            { "id": "custom", "items": {} },
        ],
        "scopes": ["session", "project", "user"],
    })
}

/// effective display_config（version 2；= default 预设快照）。真实流程 TS
/// 启动即推，picker 预览/还原以它为 effective 基准。
fn display_config_payload() -> Value {
    json!({
        "version": 2,
        "preset": "default",
        "items": {
            "user": true, "assistant": true, "thinking": true, "tools": true,
            "contextInjection": true, "turnBoundary": false, "messageClock": false,
            "compaction": true, "unknownFallback": true,
        },
        "minimal": {},
    })
}

fn status_picker_payload() -> Value {
    json!({
        "catalog": {
            "groups": [
                { "id": "session", "label": "会话", "items": [
                    { "id": "workdir", "label": "工作目录" },
                    { "id": "model", "label": "模型" },
                ]},
                { "id": "progress", "label": "进度", "items": [
                    { "id": "turnElapsed", "label": "当前回合用时" },
                    { "id": "runningTasks", "label": "运行任务" },
                ]},
                { "id": "usage", "label": "用量", "items": [
                    { "id": "context", "label": "上下文" },
                    { "id": "cacheHit", "label": "缓存命中" },
                ]},
            ]
        },
        "current": {
            "items": {
                "workdir": true, "model": false, "turnElapsed": true,
                "runningTasks": true, "context": true, "cacheHit": true,
            }
        },
        "scopes": ["session", "project", "user"],
    })
}

/// 全部状态条目启用（HashMap → JSON 对象）。
fn enable_all_status_items(model: &TimelineModel) -> Value {
    let all: HashMap<String, bool> = model
        .status_items()
        .keys()
        .map(|k| (k.clone(), true))
        .collect();
    serde_json::to_value(all).expect("json map")
}

fn full_status_snapshot() -> Value {
    json!({
        "revision": 1,
        "asOfSeq": 42,
        "values": {
            "turns": 4, "steps": 91,
            "turnElapsedMs": 32000, "runningTasks": 2,
            "llmTimeMs": 1015000, "toolTimeMs": 283000,
            "avgTTFT": 1900, "tokPerSec": 145,
            "contextPct": 28, "contextUsed": 281000, "contextMax": 1048576,
            "cacheHitPct": 99,
            "inputTokens": 18000000, "outputTokens": 122000,
        }
    })
}


#[test]
fn display_config_minimal_maps_into_visibility() {
    let mut model = TimelineModel::new();
    assert!(model.visibility().tool, "default: tool 可见");

    model.apply(&control(
        "display_config",
        json!({
            "version": 2,
            "preset": "debug",
            "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "turnBoundary": true, "messageClock": true,
            },
            "minimal": {
                "showTool": false, "showThinking": true,
                "showTurn": true, "showStep": false,
            },
            "thinking": { "default": "collapsed" },
        }),
    ));

    let v = model.visibility();
    assert!(!v.tool, "showTool=false → tool 隐藏");
    assert!(v.thinking, "showThinking=true → thinking 可见");
    assert!(!v.step, "showStep=false");
    assert_eq!(
        model.display_items().get("turnBoundary"),
        Some(&true),
        "turnBoundary stays a Fullscreen item (real TurnComplete control)"
    );
    assert_eq!(model.display_preset(), Some("debug"), "preset 保留");
    assert_eq!(
        model.display_items().get("messageClock"),
        Some(&true),
        "items 快照保留给 S2 Fullscreen"
    );
}

#[test]
fn display_config_minimal_only_overrides_declared_fields() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "display_config",
        json!({ "version": 2, "preset": "default", "items": {}, "minimal": { "showTool": false } }),
    ));
    assert!(!model.visibility().tool, "声明字段生效");
    assert!(model.visibility().thinking, "未声明字段保持原值");
}

#[test]
fn display_config_affects_live_render_and_insert_before_semantics() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&control(
        "display_config",
        json!({ "version": 2, "preset": "verbose", "items": {}, "minimal": { "showTool": false, "showTurn": true } }),
    ));
    // live 渲染同样走映射后的 visibility：showTool=false → 运行中的工具
    // 行不进入 live tail。
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "tool_call",
        json!({ "name": "bash", "callId": "c1" }),
    ));
    let tail = model.live_tail();
    assert!(
        tail.iter().all(|(k, _)| *k != LiveTailKind::Tool),
        "showTool=false 时运行中工具不在 live tail"
    );
    // turn headers are no longer committed; a visible user message keeps
    // the insert_before frontier assertion meaningful while the tool stays hidden.
    model.apply(&ev(3, "tool_result", json!({ "callId": "c1", "ok": true })));
    model.apply(&ev(4, "user_message", json!({ "content": "visible" })));
    let commits = model.peek_commits(80);
    let kinds: Vec<CommittedKind> = commits.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        vec![CommittedKind::User],
        "user visible, tool hidden, no turn header: {kinds:?}"
    );
    // insert_before 语义不变：未 ack 前 cursor 不前进（写失败重试契约）。
    assert!(model.has_pending_commits());
    let retry = model.peek_commits(80);
    assert_eq!(retry.len(), 1, "未 ack 前同一块保持 pending");
    model.ack_commits();
    assert!(!model.has_pending_commits());
    assert_eq!(model.committed_count(), 1, "ack 后 cursor 前进");
}


/// 显式打开若干状态行条目（之后默认全关，测试按需启用）。
fn enable_status_items(model: &mut TimelineModel, ids: &[&str]) {
    let items: HashMap<String, bool> = ids.iter().map(|id| (id.to_string(), true)).collect();
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": serde_json::to_value(&items).unwrap() }),
    ));
}

#[test]
fn status_bar_is_absent_by_default() {
    // 额外 statusline 默认关闭，且不留空行。
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 42,
            "values": {
                "turnElapsedMs": 32000, "runningTasks": 2,
                "contextPct": 28, "contextUsed": 281000, "contextMax": 1048576,
                "cacheHitPct": 99,
            }
        }),
    ));
    assert!(
        model.status_bar_lines(100).is_empty(),
        "默认不渲染额外 statusline"
    );
    assert_eq!(model.status_bar_rows(100), 0, "空行不占位");
}

#[test]
fn status_bar_default_example_matches_contract_single_line_when_enabled() {
    // 同上数据 + 显式打开四项 → 仍是合同 §6 的单行形态，证明默认关闭只改
    // 开合，不改渲染。
    let mut model = TimelineModel::new();
    enable_status_items(
        &mut model,
        &["turnElapsed", "runningTasks", "context", "cacheHit"],
    );
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 42,
            "values": {
                "turnElapsedMs": 32000, "runningTasks": 2,
                "contextPct": 28, "contextUsed": 281000, "contextMax": 1048576,
                "cacheHitPct": 99,
            }
        }),
    ));
    let lines = model.status_bar_lines(100);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].to_string(),
        "运行 32s · 2 个任务 | 上下文 ▓▓▓░░░░░░░ 28% · 281K / 1M | 缓存命中 99%",
        "合同 §6 默认示例"
    );
}

#[test]
fn status_bar_full_example_matches_contract() {
    let mut model = TimelineModel::new();
    // 只启用合同示例展示的条目（turns/steps/llm/tool/ttft/tok/cacheHit/
    // tokens —— turnElapsed/runningTasks/context 在示例里未启用）。
    let items: HashMap<String, bool> = [
        "turns",
        "steps",
        "llmTime",
        "toolTime",
        "avgTTFT",
        "tokPerSec",
        "cacheHit",
        "inputTokens",
        "outputTokens",
    ]
    .into_iter()
    .map(|id| (id.to_string(), true))
    .collect();
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": serde_json::to_value(&items).unwrap() }),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 42,
            "values": {
                "turns": 4, "steps": 91,
                "llmTimeMs": 1015000, "toolTimeMs": 283000,
                "avgTTFT": 1900, "tokPerSec": 145,
                "cacheHitPct": 99,
                "inputTokens": 18000000, "outputTokens": 122000,
            }
        }),
    ));
    let lines = model.status_bar_lines(200);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].to_string(),
        "4 轮 · 91 步 | LLM 16m55s · 工具调用 4m43s | 首 token 平均 1.9s · 145 tok/s | 缓存命中 99% | 输入 18M tok · 输出 122K tok",
        "合同 §6 完整统计示例"
    );
}

#[test]
fn status_bar_hides_missing_values_and_empty_line_does_not_occupy() {
    let mut model = TimelineModel::new();
    assert!(model.status_bar_lines(100).is_empty(), "无快照：空行不占位");
    assert_eq!(model.status_bar_rows(100), 0);

    // 只有 cacheHit：其余未启用/缺失 → 直接消失。
    enable_status_items(&mut model, &["cacheHit"]);
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 1, "asOfSeq": 3, "values": { "cacheHitPct": 99 } }),
    ));
    let lines = model.status_bar_lines(100);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].to_string(), "缓存命中 99%");

    // runningTasks = 0 隐藏（仅大于 0 时出现）。
    let mut model = TimelineModel::new();
    enable_status_items(&mut model, &["turnElapsed", "runningTasks"]);
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 1, "asOfSeq": 3, "values": { "runningTasks": 0, "turnElapsedMs": 32000 } }),
    ));
    let lines = model.status_bar_lines(100);
    assert_eq!(lines[0].to_string(), "运行 32s");
}

#[test]
fn busy_switch_notice_stays_visible_with_statusline_off() {
    // 其他活会话状态段（忙时切换提示）—— 呈现 DTO 数组
    // （sessionId + running/waiting），counts 计入段文案；全空/缺席 → 段消失。
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 3,
            "values": {
                "otherSessions": [
                    { "sessionId": "s-a", "running": true },
                    { "sessionId": "s-b", "waiting": true },
                    { "sessionId": "s-c" }
                ]
            }
        }),
    ));
    assert!(model.status_bar_lines(200).is_empty());
    let line = model
        .composer_context_line()
        .expect("background session notice");
    assert_eq!(line.to_string(), "后台 1 会话在跑 · 后台 1 会话待确认");

    // 同侧多会话计数聚合（2 在跑 · 1 待确认）。
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 3,
            "values": { "otherSessions": [
                { "sessionId": "s-a", "running": true },
                { "sessionId": "s-b", "running": true, "waiting": true },
                { "sessionId": "s-c", "waiting": false }
            ] }
        }),
    ));
    assert_eq!(
        model.composer_context_line().unwrap().to_string(),
        "后台 2 会话在跑 · 后台 1 会话待确认"
    );

    // 全空布尔 / 字段缺席 → 不产段（同 runningTasks 仅 >0 出现的口径）。
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 3,
            "values": { "otherSessions": [{ "sessionId": "s-a" }, { "sessionId": "s-b", "running": false }] }
        }),
    ));
    assert!(model.composer_context_line().is_none(), "全空 → 整段省略");

    // 缺省 → 不产段（旧快照形状零回归）。
    let mut model = TimelineModel::new();
    enable_status_items(&mut model, &["cacheHit"]);
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 1, "asOfSeq": 3, "values": { "cacheHitPct": 99 } }),
    ));
    assert_eq!(model.status_bar_lines(100)[0].to_string(), "缓存命中 99%");
}

#[test]
fn status_bar_stays_single_line_and_truncates_at_the_end() {
    let mut model = TimelineModel::new();
    enable_status_items(
        &mut model,
        &["turnElapsed", "runningTasks", "context", "cacheHit"],
    );
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 5,
            "values": {
                "turnElapsedMs": 32000, "runningTasks": 2,
                "contextPct": 28, "contextUsed": 281000, "contextMax": 1048576,
                "cacheHitPct": 99,
            }
        }),
    ));
    // 单行总宽 > 50：不拆第二行，末尾省略（摘要单行、
    // 超宽显示省略号）。
    let lines = model.status_bar_lines(50);
    assert_eq!(lines.len(), 1, "单行摘要：{lines:?}");
    let text = lines[0].to_string();
    assert!(
        text.starts_with("运行 32s · 2 个任务"),
        "前缀按语义段优先保留：{text}"
    );
    assert!(text.ends_with('…'), "超宽末尾省略：{text}");
    assert!(UnicodeWidthStr::width(text.as_str()) <= 50);
}

#[test]
fn status_bar_truncates_with_ellipsis_on_one_line() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": enable_all_status_items(&model) }),
    ));
    model.apply(&control("status_snapshot", full_status_snapshot()));
    let lines = model.status_bar_lines(30);
    assert_eq!(lines.len(), 1, "超宽也只占一行：{lines:?}");
    let text = lines[0].to_string();
    assert!(text.contains('…'), "截断必须带省略号：{text}");
    assert!(text.contains("4 轮"), "高优先级前缀保留：{text}");
    assert!(UnicodeWidthStr::width(text.as_str()) <= 30);
}

#[test]
fn status_bar_uses_catalog_group_order_session_first() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": enable_all_status_items(&model) }),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 7,
            "values": {
                "workdir": "/repo/dsh-build",
                "gitBranch": "main",
                "model": "deepseek-v4",
                "provider": "deepseek",
                "turnElapsedMs": 32000, "runningTasks": 1,
                "contextPct": 50, "contextUsed": 500000, "contextMax": 1000000,
                "cacheHitPct": 80,
            }
        }),
    ));
    let lines = model.status_bar_lines(200);
    assert_eq!(lines.len(), 1);
    let text = lines[0].to_string();
    // 会话组在前且逐项独立段（同语义段内 ' · '、段间 ' | '）。
    // model/reasoningEffort/permissionSandbox 默认关；显式开启后是真实的
    // 额外数据段（composer 边框基础信息始终独立常驻）。
    assert!(
        text.starts_with("/repo/dsh-build | main | deepseek-v4 | deepseek"),
        "会话组在前且逐项独立：{text}"
    );
    assert!(text.contains(" | 运行 32s · 1 个任务"), "进度组：{text}");
    assert!(
        text.contains(" | 上下文 ▓▓▓▓▓░░░░░ 50% · 500K / 1M | 缓存命中 80%"),
        "用量组：{text}"
    );
}


#[test]
fn status_snapshot_revision_is_monotonic() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 2, "asOfSeq": 50, "values": { "cacheHitPct": 95 } }),
    ));
    // 旧 revision 不覆盖新。
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 1, "asOfSeq": 30, "values": { "cacheHitPct": 10 } }),
    ));
    let snap = model.status_snapshot().expect("snapshot present");
    assert_eq!(snap.revision, 2);
    assert_eq!(snap.as_of_seq, 50);
    assert_eq!(
        snap.values.get("cacheHitPct").and_then(|v| v.as_u64()),
        Some(95)
    );
    // 同 revision 不覆盖。
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 2, "asOfSeq": 60, "values": { "cacheHitPct": 42 } }),
    ));
    let snap = model.status_snapshot().expect("snapshot present");
    assert_eq!(snap.as_of_seq, 50, "同 revision 保持首次值");
    // 更新 revision 覆盖。
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 3, "asOfSeq": 60, "values": { "cacheHitPct": 42 } }),
    ));
    let snap = model.status_snapshot().expect("snapshot present");
    assert_eq!(snap.revision, 3);
    assert_eq!(snap.as_of_seq, 60);
}

//
// 方向键预览，Tab 切换范围。Enter 申请保存，收到确认后才关闭。

#[test]
fn display_preset_cycles_and_saves_without_closing() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", display_picker_payload()));
    let picker = model.config_picker().unwrap();
    assert_eq!(picker.rows()[0], PickerRow::Preset);
    assert_eq!(
        picker
            .rows()
            .iter()
            .filter(|row| **row == PickerRow::Preset)
            .count(),
        1
    );
    assert!(
        picker
            .rows()
            .iter()
            .any(|row| matches!(row, PickerRow::Item(_)))
    );
    assert!(handle_config_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    assert!(model.config_picker_open());
    let action = handle_config_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    assert_eq!(action.r#type, "config-save");
    assert_eq!(action.scope.as_deref(), Some("display"));
    assert_eq!(
        action.values.unwrap()["session"]["fields"]["preset"]["desired"],
        "verbose"
    );
    assert!(model.config_picker_open());
    model.apply(&control(
        "config_save_result",
        json!({"requestId":action.request_id, "sessionId": action.session_id, "generation": action.generation}),
    ));
    assert!(model.config_picker_open());
}

#[test]
fn display_manual_edit_saves_only_the_changed_item_and_shows_custom() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", display_picker_payload()));
    handle_config_picker_key(&key(KeyCode::Down), &mut model);
    let save = handle_config_picker_key(&key(KeyCode::Char(' ')), &mut model)
        .pop()
        .unwrap();
    let picker = model.config_picker().unwrap();
    assert_eq!(picker.working_preset(), Some("custom"));
    assert!(!picker.items_snapshot()["thinking"]);
    let values = save.values.unwrap();
    assert_eq!(values["session"]["fields"]["thinking"]["desired"], false);
    assert_eq!(values["session"]["fields"].as_object().unwrap().len(), 1);
}

#[test]
fn display_picker_omits_the_three_always_on_items() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", display_picker_payload()));
    let picker = model.config_picker().unwrap();
    for id in ["user", "assistant", "compaction"] {
        assert!(!picker.item_order.iter().any(|item| item.id == id));
        assert!(picker.items_snapshot()[id]);
    }
}

#[test]
fn display_picker_scope_cycles_with_tab() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", display_picker_payload()));
    for scope in ["session", "project", "user", "session"] {
        let picker = model.config_picker().unwrap();
        assert_eq!(picker.scopes[picker.scope_selected], scope);
        assert!(handle_config_picker_key(&key(KeyCode::Tab), &mut model).is_empty());
    }
    let actions = handle_config_picker_key(&key(KeyCode::Right), &mut model);
    assert_eq!(actions[0].scope.as_deref(), Some("display"));
    assert_eq!(
        actions[0].values.as_ref().unwrap()["project"]["fields"]["preset"]["desired"],
        "verbose"
    );
}

#[test]
fn display_picker_custom_last_item_stops_without_wrapping() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", display_picker_payload()));
    for _ in 0..3 {
        handle_config_picker_key(&key(KeyCode::Down), &mut model);
    }
    let limit = model.config_picker().unwrap().rows().len() * 2;
    for _ in 0..limit {
        if model.config_picker().unwrap().cursor_at_last_row() {
            break;
        }
        handle_config_picker_key(&key(KeyCode::Down), &mut model);
    }
    let (last_cursor, last_row) = {
        let picker = model.config_picker().unwrap();
        assert!(picker.cursor_at_last_row(), "应到达末条");
        (picker.cursor, picker.rows().get(picker.cursor).copied())
    };
    assert_eq!(last_row, Some(PickerRow::Item(5)));
    handle_config_picker_key(&key(KeyCode::Down), &mut model);
    {
        let picker = model.config_picker().unwrap();
        assert_eq!(
            (picker.cursor, picker.rows().get(picker.cursor).copied()),
            (last_cursor, last_row),
            "末条再 Down 保持边界"
        );
    }
    handle_config_picker_key(&key(KeyCode::Up), &mut model);
    {
        let picker = model.config_picker().unwrap();
        assert_eq!(
            picker.rows().get(picker.cursor).copied(),
            Some(PickerRow::Item(4)),
            "末条 Up 立即回上一条"
        );
    }
}

#[test]
fn status_picker_stops_at_both_ends_without_wrapping() {
    let mut model = TimelineModel::new();
    model.apply(&control("status_picker", status_picker_payload()));
    let row = |model: &TimelineModel| {
        let picker = model.config_picker().unwrap();
        (picker.cursor, picker.rows().get(picker.cursor).copied())
    };
    assert_eq!(row(&model), (1, Some(PickerRow::Item(0))));
    handle_config_picker_key(&key(KeyCode::Up), &mut model);
    assert_eq!(row(&model), (1, Some(PickerRow::Item(0))), "首条再 Up 不动");
    handle_config_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(row(&model), (2, Some(PickerRow::Item(1))), "反方向立即移动");
    for _ in 0..4 {
        handle_config_picker_key(&key(KeyCode::Down), &mut model);
    }
    let last = (8, Some(PickerRow::Item(5)));
    assert_eq!(row(&model), last);
    assert!(model.config_picker().unwrap().cursor_at_last_row());
    handle_config_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(row(&model), last, "末条再 Down 不动");
    handle_config_picker_key(&key(KeyCode::Up), &mut model);
    assert_eq!(
        row(&model),
        (7, Some(PickerRow::Item(4))),
        "末条 Up 立即回上一条"
    );
}

#[test]
fn status_picker_saves_in_the_scope_active_at_the_edit() {
    let mut model = TimelineModel::new();
    model.apply(&control("status_picker", status_picker_payload()));
    let first = handle_config_picker_key(&key(KeyCode::Char(' ')), &mut model)
        .pop()
        .unwrap();
    assert_eq!(
        first.values.as_ref().unwrap()["session"]["fields"]["workdir"]["desired"],
        false
    );
    handle_config_picker_key(&key(KeyCode::Tab), &mut model);
    assert!(model.config_picker().unwrap().items_snapshot()["workdir"]);
    let next = handle_config_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .unwrap();
    model.apply(&control(
        "config_save_result",
        json!({"requestId":first.request_id, "sessionId": first.session_id, "generation": first.generation}),
    ));
    let values = next.values.unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values["project"]["fields"]["workdir"]["desired"], false);
    assert!(model.config_picker_open());
}

#[test]
fn esc_closes_picker_from_anywhere_without_emit() {
    // Display：预设层 Esc 关闭不 emit。
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", display_picker_payload()));
    assert!(handle_config_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(!model.config_picker_open(), "预设层 Esc 关闭不 emit");

    // Display：custom 勾选后 Esc 同样一键关闭（原「阶梯返回」废除）。
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", display_picker_payload()));
    for _ in 0..3 {
        handle_config_picker_key(&key(KeyCode::Down), &mut model);
    }
    for _ in 0..8 {
        handle_config_picker_key(&key(KeyCode::Down), &mut model);
    }
    handle_config_picker_key(&key(KeyCode::Char(' ')), &mut model);
    assert!(handle_config_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(
        !model.config_picker_open(),
        "custom 勾选后 Esc 一键关闭不 emit"
    );

    // Status：Esc 关闭不 emit。
    let mut model = TimelineModel::new();
    model.apply(&control("status_picker", status_picker_payload()));
    assert!(handle_config_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(!model.config_picker_open(), "status Esc 关闭不 emit");
}

#[test]
fn malformed_picker_payload_does_not_open_or_crash() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_picker", json!({ "nope": true })));
    assert!(!model.config_picker_open(), "畸形目录不开 picker");
    model.apply(&control(
        "display_picker",
        json!({ "catalog": { "groups": [] } }),
    ));
    assert!(!model.config_picker_open(), "空目录不开 picker");
    model.apply(&control(
        "display_picker",
        json!({ "catalog": { "groups": [ { "items": [ { "label": "x" } ] } ] } }),
    ));
    assert!(!model.config_picker_open(), "缺 id 的条目被跳过 → 空目录");
}


#[test]
fn display_pending_value_is_visible_until_the_panel_closes() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_config", display_config_payload()));
    model.apply(&control("display_picker", display_picker_payload()));
    fn preview_items(model: &TimelineModel) -> std::collections::HashMap<String, bool> {
        model.presentation().display_items().clone()
    }
    // 初始预览 = effective（default）。
    assert_eq!(preview_items(&model).get("turnBoundary"), Some(&false));
    assert_eq!(model.display_items().get("turnBoundary"), Some(&false));

    // Down → Verbose：预览 items 变为 verbose 快照；effective 缓存不动。
    handle_config_picker_key(&key(KeyCode::Right), &mut model);
    assert_eq!(
        preview_items(&model).get("turnBoundary"),
        Some(&true),
        "导航即预览（verbose）"
    );
    assert_eq!(
        model.display_items().get("turnBoundary"),
        Some(&false),
        "effective 缓存不受预览影响"
    );

    // Esc 关闭：预览还原为 effective。
    assert!(handle_config_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(!model.config_picker_open());
    assert_eq!(
        preview_items(&model).get("turnBoundary"),
        Some(&false),
        "关闭还原"
    );
}

#[test]
fn display_changes_are_saved_in_order_and_final_value_reaches_main_view() {
    let mut model = TimelineModel::new();
    model.apply(&control("display_config", display_config_payload()));
    model.apply(&control("display_picker", display_picker_payload()));
    let first = handle_config_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    let next = handle_config_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    assert_eq!(
        model.presentation().display_items().get("messageClock"),
        Some(&true)
    );

    model.apply(&control(
        "config_save_result",
        json!({"requestId":first.request_id, "sessionId": first.session_id, "generation": first.generation}),
    ));
    assert_eq!(
        next.values.as_ref().unwrap()["session"]["fields"]["preset"]["desired"],
        "debug"
    );
    assert!(model.config_picker_open());
    assert_eq!(model.display_preset(), Some("default"));
    assert_eq!(model.display_items().get("messageClock"), Some(&false));
    assert_eq!(
        model.presentation().display_items().get("messageClock"),
        Some(&true)
    );

    model.apply(&control(
        "display_config",
        json!({ "preset": "debug", "items": { "messageClock": true } }),
    ));
    assert_eq!(model.display_preset(), Some("debug"));
    assert_eq!(
        model.presentation().display_items().get("messageClock"),
        Some(&true)
    );
}

#[test]
fn display_preview_silently_degrades_without_presets_payload() {
    // 旧载荷（无 presets）：非 custom 预设导航无预览（不崩溃），custom 勾选
    // 工作副本仍可预览/确认。
    let mut payload = display_picker_payload();
    payload
        .as_object_mut()
        .unwrap()
        .remove("presets")
        .unwrap_or_else(|| panic!("presets in base payload"));
    let mut model = TimelineModel::new();
    model.apply(&control("display_config", display_config_payload()));
    model.apply(&control("display_picker", payload));
    handle_config_picker_key(&key(KeyCode::Right), &mut model);
    assert_eq!(
        model.presentation().display_items().get("turnBoundary"),
        Some(&false),
        "无 presets 载荷 → 预览降级为 effective"
    );
}

#[test]
fn status_pending_toggle_is_visible_until_the_panel_closes() {
    let mut model = TimelineModel::new();
    // 启用合同示例条目 + workdir（预览观测目标）。
    let items: HashMap<String, bool> = ["workdir", "turns"]
        .into_iter()
        .map(|id| (id.to_string(), true))
        .collect();
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": serde_json::to_value(&items).unwrap() }),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 1, "asOfSeq": 42, "values": { "workdir": "~/proj", "turns": 4 } }),
    ));
    let line = |model: &TimelineModel| {
        model
            .status_bar_lines(200)
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join(" | ")
    };
    assert!(line(&model).contains("~/proj"), "{}", line(&model));

    model.apply(&control("status_picker", status_picker_payload()));
    // 行序 = 会话 + workdir/model +...。初始光标不停驻组头
    // = workdir；Space 关闭 → 预览行失去 workdir 段；effective 缓存不动。
    handle_config_picker_key(&key(KeyCode::Char(' ')), &mut model);
    assert!(
        !line(&model).contains("~/proj"),
        "Status 导航即预览：{}",
        line(&model)
    );
    assert_eq!(model.status_items().get("workdir"), Some(&true), "缓存不动");
    handle_config_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(
        line(&model).contains("~/proj"),
        "关闭还原：{}",
        line(&model)
    );
}

//
// picker 不再进 terminal alternate screen（旧方案整屏接管、
// minimal 下临时 push/pop 副屏），改在普通渲染管线内叠加 frame 内浮层
// （同款 diff 路径）：零 scrollback 写入、viewport 不 resize、
// timeline/composer 上下文在面板四周保持可见。

/// 记录全部裸写字节的后端（alt screen 转义序列与终端 diff 输出都进 `out`）。
/// `kitty_sink`与 `tui::kitty_capture_install` 共享同一
/// 缓冲时，KKP push/pop 序列与 backend 写入落在同一条字节流里，交错可断言。
#[derive(Debug)]
struct RecBackend {
    out: Vec<u8>,
    buf: Buffer,
    kitty_sink: Option<std::sync::Arc<std::sync::Mutex<Vec<u8>>>>,
}

impl RecBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            out: Vec::new(),
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
            kitty_sink: None,
        }
    }

    fn with_kitty_sink(mut self, sink: std::sync::Arc<std::sync::Mutex<Vec<u8>>>) -> Self {
        self.kitty_sink = Some(sink);
        self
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

impl Backend for RecBackend {
    type Error = std::io::Error;

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        scroll_region(&mut self.buf, region, n, false);
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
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

    fn set_cursor_position<P: Into<Position>>(&mut self, _position: P) -> io::Result<()> {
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
        Ok(Size::new(self.buf.area.width, self.buf.area.height))
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(self.buf.area.width, self.buf.area.height),
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for RecBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.out.extend_from_slice(buf);
        if let Some(sink) = &self.kitty_sink {
            sink.lock().expect("kitty sink").extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn new_terminal() -> Terminal<RecBackend> {
    Terminal::with_options(
        RecBackend::new(100, 30),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("terminal")
}

#[test]
fn picker_overlay_uses_terminal_area_and_restores_inline_viewport() {
    // Inline(30)：浮层在既有 viewport 行内叠加，需要足够行数承载面板内容。
    let mut terminal = Terminal::with_options(
        RecBackend::new(100, 30),
        TerminalOptions {
            viewport: Viewport::Inline(30),
        },
    )
    .expect("terminal");
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();

    // 预热一帧：inline 终端首帧自带初始定位写（与滚动写同形），先垫掉。
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let baseline = terminal.backend_mut().out.len();
    let h0 = terminal.viewport_area().height;

    // same-frame modal uses the whole terminal; no alt-screen.
    model.apply(&control("display_picker", display_picker_payload()));
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let open = String::from_utf8_lossy(&terminal.backend_mut().out[baseline..]).into_owned();
    assert!(
        !open.contains("\x1b[?1049h"),
        "打开不得进 alternate screen：{open}"
    );
    assert_eq!(terminal.viewport_area().height, 30, "I1 full terminal area");
    // （长列表视口跟随光标）：极小面板（内高仅 1 行）现在
    // 显示光标行（选中预设）而非旧的「从首行裁剪 → 只剩 section 头」——
    // 选中的行可见，Enter 才作用于可见行。
    // 后 composer 加高，面板 clamp 后与 composer 边框行重叠：diff
    // 路径跳过宽字符的续格写入（真终端由字形自动跨两列），RecBackend 逐格
    // 重建时上一帧的 `─` 残留在续格里 —— 记录面断言先剥掉重建伪影字符再
    // 匹配（真终端渲染连续）。
    let surface = buf_text(&terminal).replace('─', "");
    assert!(surface.contains("◂默认"), "浮层内容进入同一帧：{surface}");

    // Once allocated, keyboard frames do not grow or write scrollback again.
    handle_config_picker_key(&key(KeyCode::Tab), &mut model);
    let key_start = terminal.backend_mut().out.len();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let keys = String::from_utf8_lossy(&terminal.backend_mut().out[key_start..]).into_owned();
    assert!(!keys.contains("\r\n"), "按键帧不得有滚动写：{keys}");
    assert_eq!(terminal.viewport_area().height, 30, "按键期间保持模态占区");

    // Esc closes the config picker and restores the content-sized viewport.
    handle_config_picker_key(&key(KeyCode::Esc), &mut model);
    let close_start = terminal.backend_mut().out.len();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let close = String::from_utf8_lossy(&terminal.backend_mut().out[close_start..]).into_owned();
    assert!(
        !close.contains("\x1b[?1049l"),
        "关闭不触碰 alternate screen：{close}"
    );
    assert_eq!(
        terminal.viewport_area().height,
        h0,
        "关闭不得 resize viewport"
    );
    assert!(
        !buf_text(&terminal).contains("预设"),
        "关闭后浮层消失：{}",
        buf_text(&terminal)
    );
}

#[test]
fn picker_overlay_coexists_with_fullscreen_chrome() {
    let mut terminal = new_terminal();
    let mut model = TimelineModel::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();

    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let h0 = terminal.viewport_area().height;

    // 打开 picker：同一帧里浮层（预设）与既有界面共存；常驻页头已移除，
    // timeline 区足够放下完整面板，footer（保存到）可见。
    model.apply(&control("display_picker", display_picker_payload()));
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let text = buf_text(&terminal);
    assert!(
        !text.contains("Fullscreen·") && !text.contains("dsh-build"),
        "常驻页头已移除：{text}"
    );
    assert!(
        text.contains("预设") && text.contains("默认"),
        "浮层同帧叠加：{text}"
    );
    active_tab::assert_tab(&terminal.backend().buf, "当前会话", true);
    active_tab::assert_tab(&terminal.backend().buf, "当前项目", false);
    assert_eq!(terminal.viewport_area().height, h0);

    // Tab updates the scope capsule in the same frame.
    handle_config_picker_key(&key(KeyCode::Tab), &mut model);
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    active_tab::assert_tab(&terminal.backend().buf, "当前会话", false);
    active_tab::assert_tab(&terminal.backend().buf, "当前项目", true);
}

fn buf_text(terminal: &Terminal<RecBackend>) -> String {
    let buf = terminal.backend().buf.clone();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            // 剥离空格：ratatui 宽字符连续 cell 以空格填充，CJK 内容需拼接匹配。
            let sym = buf[(x, y)].symbol();
            if sym != " " {
                out.push_str(sym);
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn fullscreen_owns_mouse_capture_and_minimal_releases_it_for_native_selection() {
    // kitty capture 与 RecBackend 共享同一 sink ——
    // KKP push/pop 序列与 alternate-screen 进出落在同一条字节流里，
    // `96654d7` 终版根因修复的 push/pop 配次因此可断言（之前 KKP 序列直写
    // stdout、位图进程级，交错零覆盖）。
    let kitty_sink: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let mut terminal = Terminal::with_options(
        RecBackend::new(100, 30).with_kitty_sink(kitty_sink.clone()),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("terminal");
    let mut model = TimelineModel::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();

    // 启动 KKP 握手防御性 pop 一次 + 主屏 push——run_tui
    // 之外可测；SIGKILL/SIGTERM 残留层（「退出后 shell CSI-u 乱码」）
    // 由这次 pop 清掉，位图从空开始。
    kitty_capture_install(kitty_sink.clone());
    // 断言失败时也保证拆除 capture（thread-local 残留会让同池后续测试吞掉
    // kitty 字节）——drop-guard 而非裸尾部 remove（NIT）。
    struct KittyCaptureGuard;
    impl Drop for KittyCaptureGuard {
        fn drop(&mut self) {
            let _ = kitty_capture_remove();
        }
    }
    let _kitty_capture_guard = KittyCaptureGuard;
    kitty_primary_handshake();
    assert_eq!(
        kitty_capture_pushed_screens(),
        KITTY_SCREEN_PRIMARY,
        "handshake pushes the primary screen only"
    );

    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let entered = String::from_utf8_lossy(&terminal.backend_mut().out).into_owned();
    assert!(
        entered.contains("\x1b[?1049h"),
        "Fullscreen enters alternate screen: {entered}"
    );
    assert!(
        entered.contains("\x1b[?1000h"),
        "Fullscreen enables mouse capture: {entered}"
    );
    assert_eq!(
        kitty_capture_pushed_screens(),
        KITTY_SCREEN_PRIMARY | KITTY_SCREEN_ALT,
        "fullscreen enter pushes the alt screen"
    );

    let switch_at = terminal.backend_mut().out.len();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let left = String::from_utf8_lossy(&terminal.backend_mut().out[switch_at..]).into_owned();
    assert!(
        left.contains("\x1b[?1000l"),
        "Minimal disables mouse capture: {left}"
    );
    assert!(
        left.contains("\x1b[?1049l"),
        "Minimal returns to the main screen: {left}"
    );
    assert!(
        !left.contains("\x1b[?1000h"),
        "Minimal keeps mouse selection native without a sheet: {left}"
    );
    assert_eq!(
        kitty_capture_pushed_screens(),
        KITTY_SCREEN_PRIMARY,
        "minimal leave pops the alt screen, primary stays"
    );

    let sheet_at = terminal.backend_mut().out.len();
    model.apply(&control("display_picker", display_picker_payload()));
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let opened = String::from_utf8_lossy(&terminal.backend_mut().out[sheet_at..]);
    assert!(opened.contains("\x1b[?1000h"));
    assert!(!opened.contains("\x1b[?1049h"));

    let dismiss_at = terminal.backend_mut().out.len();
    handle_config_picker_key(&key(KeyCode::Esc), &mut model);
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let dismissed = String::from_utf8_lossy(&terminal.backend_mut().out[dismiss_at..]);
    assert!(dismissed.contains("\x1b[?1000l"));

    // Re-enter fullscreen, then teardown straight from fullscreen (the
    // SIGKILL-can't-happen-but-crash-can path): restore must pop the alt
    // screen BEFORE LeaveAlternateScreen and the primary screen after it.
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    assert_eq!(
        kitty_capture_pushed_screens(),
        KITTY_SCREEN_PRIMARY | KITTY_SCREEN_ALT,
        "re-enter pushes the alt screen again"
    );
    restore_terminal();
    assert_eq!(
        kitty_capture_pushed_screens(),
        0,
        "teardown pops every screen this process pushed"
    );
    // capture 拆除由上方 drop-guard 兜底（断言失败路径同样安全）。

    let stream = String::from_utf8_lossy(&kitty_sink.lock().unwrap()).into_owned();
    let push = |n: usize| stream.match_indices("\x1b[>3u").nth(n).map(|(i, _)| i);
    let pop = |n: usize| stream.match_indices("\x1b[<1u").nth(n).map(|(i, _)| i);
    assert_eq!(
        stream.matches("\x1b[>3u").count(),
        3,
        "pushes: primary + 2×alt: {stream:?}"
    );
    assert_eq!(
        stream.matches("\x1b[<1u").count(),
        4,
        "pops: startup + leave + teardown×2: {stream:?}"
    );
    let startup_pop = pop(0).expect("startup defensive pop");
    let primary_push = push(0).expect("startup primary push");
    assert!(
        startup_pop < primary_push,
        "item 2: startup = defensive pop THEN push"
    );
    let enter_alt = stream.find("\x1b[?1049h").expect("alt enter");
    let alt_push_1 = push(1).expect("first alt push");
    assert!(
        primary_push < enter_alt && enter_alt < alt_push_1,
        "enter-alt-push order"
    );
    let leave_pop_alt = pop(1).expect("leave pops alt");
    let leave_alt = stream.find("\x1b[?1049l").expect("alt leave");
    assert!(
        alt_push_1 < leave_pop_alt && leave_pop_alt < leave_alt,
        "leave = pop-alt BEFORE leave-alt"
    );
    let alt_push_2 = push(2).expect("re-enter alt push");
    assert!(
        leave_alt < alt_push_2,
        "re-enter pushes alt again after the leave"
    );
    let teardown_pop_alt = pop(2).expect("teardown pops alt");
    let teardown_leave_alt = stream.rfind("\x1b[?1049l").expect("teardown leaves alt");
    let teardown_pop_primary = pop(3).expect("teardown pops primary last");
    assert!(
        alt_push_2 < teardown_pop_alt
            && teardown_pop_alt < teardown_leave_alt
            && teardown_leave_alt < teardown_pop_primary,
        "teardown order: pop-alt → LeaveAlternateScreen → pop-primary"
    );
}

#[test]
fn display_preview_gate_is_fullscreen_only_minimal_keeps_effective() {
    // `sync_picker_preview` 的 Display 预览门
    // （仅 Fullscreen 投影进 presentation）此前无测试锁定。删掉门后 minimal
    // 的 picker 导航会把工作预设投影进 `presentation().display_items()`——
    // minimal 渲染不消费它，属于纯呈现泄漏。三段断言：minimal 导航不动
    // presentation（预览不生效）；minimal 下 Status 预览（两模式契约）照常
    // 生效（锁门只锁 Display 一侧）；fullscreen 同导航则 Display 预览生效
    // （删掉 sync_picker_preview 的 fullscreen 分支时本段失败）。
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert_eq!(model.screen_mode(), ScreenMode::Minimal);
    model.apply(&control("display_config", display_config_payload()));
    model.apply(&control("display_picker", display_picker_payload()));
    assert!(model.config_picker_open());

    // Down → verbose：minimal 下 presentation 保持 effective（default）。
    handle_config_picker_key(&key(KeyCode::Right), &mut model);
    assert_eq!(
        model.presentation().display_items().get("turnBoundary"),
        Some(&false),
        "minimal: display preview NOT applied"
    );
    assert_eq!(
        model.display_items().get("turnBoundary"),
        Some(&false),
        "effective cache untouched by minimal navigation"
    );

    // Status 预览两模式生效（契约）：minimal 下 toggle 仍驱动状态条预览。
    handle_config_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.config_picker_open());
    let items: HashMap<String, bool> = ["workdir", "turns"]
        .into_iter()
        .map(|id| (id.to_string(), true))
        .collect();
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": serde_json::to_value(&items).unwrap() }),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 1, "asOfSeq": 42, "values": { "workdir": "~/proj", "turns": 4 } }),
    ));
    let line = |model: &TimelineModel| {
        model
            .status_bar_lines(200)
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join(" | ")
    };
    assert!(
        line(&model).contains("~/proj"),
        "minimal effective 状态条含 workdir：{}",
        line(&model)
    );
    model.apply(&control("status_picker", status_picker_payload()));
    // 行序 = 会话 + workdir/model +...。初始光标不停驻组头
    // = workdir；Space 关闭 → 预览行失去 workdir 段（预览在 minimal 同样可见）。
    handle_config_picker_key(&key(KeyCode::Char(' ')), &mut model);
    assert!(
        !line(&model).contains("~/proj"),
        "minimal: status preview applies: {}",
        line(&model)
    );

    // Companion（fullscreen 同导航）：Display 预览生效——门被删时本段失败。
    let mut full = TimelineModel::new();
    full.apply(&control("display_config", display_config_payload()));
    full.apply(&control("display_picker", display_picker_payload()));
    handle_config_picker_key(&key(KeyCode::Right), &mut full);
    assert_eq!(
        full.presentation().display_items().get("turnBoundary"),
        Some(&true),
        "fullscreen: display preview applied (verbose turnBoundary=on)"
    );
    assert_eq!(
        full.display_items().get("turnBoundary"),
        Some(&false),
        "effective cache untouched by preview"
    );
}

#[test]
fn usage_overlay_uses_full_area_in_minimal_and_restores_after_close() {
    let mut terminal = Terminal::with_options(
        RecBackend::new(100, 30),
        TerminalOptions {
            viewport: Viewport::Inline(10),
        },
    )
    .expect("terminal");
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();

    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    let baseline = terminal.backend_mut().out.len();
    let live_height = terminal.viewport_area().height;

    // `/usage` reads only the live snapshot; no payload carries statistics.
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 1,
            "values": {
                "turns": 2, "steps": 5, "inputTokens": 0, "outputTokens": 1200,
                "contextPct": 40, "contextUsed": 400, "contextMax": 1000,
                "cacheReadTokens": 10, "cacheWriteTokens": 2
            }
        }),
    ));
    model.apply(&control("usage", json!({})));
    // 首帧做整屏 viewport 切换，次帧才把面板内容 diff 出来（与配置浮层同）。
    for _ in 0..2 {
        render_frame(
            &mut terminal,
            &mut model,
            &mut textarea,
            &mut textarea_state,
            false,
        )
        .unwrap();
    }
    let open = String::from_utf8_lossy(&terminal.backend_mut().out[baseline..]).into_owned();
    assert!(model.usage_open());
    assert_eq!(terminal.viewport_area().height, 30, "Minimal 打开时占整屏");
    let surface = buf_text(&terminal);
    assert!(surface.contains("用量"), "面板标题可见：{surface}");
    assert!(surface.contains("暂无数据"), "缺失字段明确标注：{surface}");
    assert!(
        !open.contains("\x1b[?1049h"),
        "不得进 alternate screen：{open}"
    );

    model.close_usage();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .unwrap();
    assert_eq!(
        terminal.viewport_area().height,
        live_height,
        "关闭后恢复 inline 内容高度"
    );
}

#[test]
fn usage_overlay_keeps_esc_and_values_visible_at_narrow_widths() {
    for (width, locale) in [
        (24u16, dsh_build_tui::i18n::Locale::Zh),
        (35, dsh_build_tui::i18n::Locale::Zh),
        (24, dsh_build_tui::i18n::Locale::En),
        (38, dsh_build_tui::i18n::Locale::En),
    ] {
        let previous = dsh_build_tui::i18n::locale();
        dsh_build_tui::i18n::set_locale(locale);
        let mut terminal = Terminal::with_options(
            RecBackend::new(width, 20),
            TerminalOptions {
                viewport: Viewport::Inline(8),
            },
        )
        .expect("terminal");
        let mut model = TimelineModel::new();
        model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
        let mut textarea = xai_ratatui_textarea::TextArea::new();
        let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
        render_frame(
            &mut terminal,
            &mut model,
            &mut textarea,
            &mut textarea_state,
            false,
        )
        .unwrap();
        model.apply(&control(
            "status_snapshot",
            json!({
                "revision": 1, "asOfSeq": 1,
                "values": {
                    "inputTokens": 1200, "outputTokens": 3400,
                    "contextUsed": 25, "contextMax": 1024, "contextPct": 2
                }
            }),
        ));
        model.apply(&control("usage", json!({})));
        for _ in 0..2 {
            render_frame(
                &mut terminal,
                &mut model,
                &mut textarea,
                &mut textarea_state,
                false,
            )
            .unwrap();
        }
        let surface = buf_text(&terminal);
        assert!(
            surface.contains("Esc"),
            "{width}列（{locale:?}）footer 仍给关闭入口: {surface}"
        );
        assert!(
            surface.contains("2%"),
            "{width}列（{locale:?}）用量首页保留百分比: {surface}"
        );
        for _ in 0..4 {
            if buf_text(&terminal).contains("1.2K") {
                break;
            }
            dsh_build_tui::tui::handle_usage_key(&key(KeyCode::PageDown), &mut model);
            render_frame(
                &mut terminal,
                &mut model,
                &mut textarea,
                &mut textarea_state,
                false,
            )
            .unwrap();
        }
        let surface = buf_text(&terminal);
        assert!(
            surface.contains("1.2K"),
            "{width}列（{locale:?}）值列仍可读: {surface}"
        );
        dsh_build_tui::i18n::set_locale(previous);
    }
}

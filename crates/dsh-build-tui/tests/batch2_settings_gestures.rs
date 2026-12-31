//! Shift+Tab 权限模式循环（官方命令通道 + 危险确认面 + park 优先）、
//! /model providers 光标落当前、空会话品牌屏、/resume 版本行、
//! picker 选中行 theme 高亮。全部经 `handle_key` / `TimelineModel::apply`
//! 真实入口驱动。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::permission_picker::DANGER_SANDBOX;
use dsh_build_tui::tui::{TimelineModel, handle_key};
use xai_ratatui_textarea::TextArea;

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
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
              "sandbox": DANGER_SANDBOX }
        ]
    })
}

fn drain(shared: &SharedState) -> Vec<dsh_build_tui::dto::TuiAction> {
    shared.sink.lock().unwrap().drain()
}

#[test]
fn shift_tab_cycles_permission_presets_via_official_channel() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_presets", ring_payload()));

    // Shift+Tab #1：read-only → workspace-write，emit 官方命令 + ✓ banner。
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1, "一次步进 = 一条官方命令");
    assert_eq!(
        actions[0].r#type, "command-submit",
        "走官方 command 通道（保 audit）"
    );
    assert_eq!(
        actions[0].line.as_deref(),
        Some("/permission workspace-write")
    );
    let hint = model.command_hint_line().expect("banner 即时反馈");
    let hint_text = hint.to_string();
    assert!(
        hint_text.contains("已切换到 工作区读写") && hint_text.contains("workspace-write"),
        "中文预设名 + 官方值（J8-06）: {hint_text}"
    );

    // Shift+Tab #2：workspace-write → danger —— 不盲扫：不开命令，打开
    // 既有浮层（枚举/危险确认面），光标落在 danger 行。
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "危险到达不 emit 任何命令");
    assert!(model.is_permission_picker_open(), "打开既有确认面");
    let picker = model.permission_picker().unwrap();
    assert_eq!(picker.cursor, 2, "光标落在 danger 行");
    assert!(
        !picker.confirm_danger,
        "第一接触不武装（双 Enter 面内完成）"
    );

    // 面内双 Enter：第一 Enter 武装，第二 Enter 送 TS 复验（
    // permission-confirm 武装 token，官方命令由 TS 复验通过后提交）。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "第一 Enter 只武装");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].r#type, "permission-confirm",
        "危险确认送 TS 复验（官方命令在复验后提交）"
    );
    assert_eq!(actions[0].preset.as_deref(), Some("danger-full-access"));
    assert_eq!(
        actions[0].revision,
        Some(3),
        "武装 token 携带确认面的 catalog 代际"
    );
}

#[test]
fn permission_picker_arrows_stop_at_both_ends_through_the_real_dispatcher() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_picker", ring_payload()));
    assert_eq!(model.permission_picker().unwrap().cursor, 0);

    // Up on the first preset stays put; it must not wrap to the danger row.
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(model.permission_picker().unwrap().cursor, 0);
    assert!(drain(&shared).is_empty(), "navigation emits nothing");

    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(model.permission_picker().unwrap().cursor, 2);
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(
        model.permission_picker().unwrap().cursor,
        2,
        "Down on the last preset stays put"
    );
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(
        model.permission_picker().unwrap().cursor,
        1,
        "the reverse direction moves immediately"
    );
    assert!(drain(&shared).is_empty(), "navigation emits nothing");
}

#[test]
fn shift_tab_without_ring_data_is_inert_and_park_keeps_backtab() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    // 无 permission_presets 数据面：BackTab 零消费（不进草稿、无 action）。
    let mut model = TimelineModel::new();
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty());
    assert_eq!(textarea.text(), "", "BackTab 不写草稿");

    // parked 阻塞卡：BackTab 的既有语义（返回卡片）优先于循环。
    // approval_request 是 durable 事件（fold 产出卡片 mutation）——不能按
    // 控制事件注入（control 事件绕过 fold），与 ux_a2_keys 同款用普通 ev。
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-9" }),
        )
        .with_control(true),
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.blocking_parked(), "Esc park 阻塞卡");
    model.apply(&control("permission_presets", ring_payload()));
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(
        !model.is_permission_picker_open(),
        "parked 时 BackTab 返回卡片而非循环"
    );
    assert!(
        !model
            .command_hint_line()
            .is_some_and(|h| h.to_string().contains("已切换到")),
        "parked 返回卡片不触发循环 banner"
    );
}

#[test]
fn chat_start_empty_session_sets_brand_and_minimal_prints_once() {
    // 空会话 + Fullscreen：置 hero 数据，不产生提交块。
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({ "cwd": "/tmp/demo", "sessionId": "s1" }),
    ));
    assert_eq!(model.brand_cwd().map(|c| c.as_str()), Some("/tmp/demo"));

    // 空会话 + Minimal：hero 以 print-once 提交块落 scrollback
    // （insert_before 语义：有内容后自然上移、无残留）。
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&control(
        "chat_start",
        json!({ "cwd": "/tmp/demo", "sessionId": "s1" }),
    ));
    let commits = model.peek_commits(80);
    let brands: Vec<_> = commits
        .iter()
        .filter(|c| matches!(c.kind, dsh_build_tui::CommittedKind::Brand))
        .collect();
    assert_eq!(brands.len(), 1, "Minimal 空会话打一条品牌提交块");
    assert!(
        brands[0]
            .lines
            .iter()
            .any(|l| l.to_string().contains("dsh-build")),
        "提交块含 logo"
    );

    // 有内容的会话（/resume 重放）：品牌不置位、不打块。
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "历史消息" })));
    model.apply(&control(
        "chat_start",
        json!({ "cwd": "/tmp/demo", "sessionId": "s2" }),
    ));
    assert!(model.brand_cwd().is_none(), "非空会话无品牌元素");
}

#[test]
fn resume_picker_head_drops_the_version_row_and_duplicate_prompt() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "resume_picker",
        json!({
            "sessions": [{ "sessionId": "s1", "title": "旧会话" }],
            "prompt": "选择要恢复的会话"
        }),
    ));
    let lines: Vec<String> = model
        .resume_picker()
        .unwrap()
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        lines[0].contains("搜索") && lines[0].contains('▌'),
        "首行直接聚焦搜索: {:?}",
        lines[0]
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.contains(&format!("dsh-build v{}", dsh_build_tui::VERSION))),
        "版本行已删除"
    );
    assert!(
        !lines.iter().any(|l| l.contains("选择要恢复的会话")),
        "重复的 prompt 标题已删除"
    );
    assert!(
        lines.iter().any(|l| l.contains("旧会话")),
        "页头不挤压候选行"
    );
}

#[test]
fn picker_selected_row_carries_theme_selection_background() {
    // 选中行 = theme 选中色底纹（GrokNight BG_HIGHLIGHT）+ 原前景。
    let mut model = TimelineModel::new();
    model.apply(&control("permission_picker", ring_payload()));
    let picker = model.permission_picker().unwrap();
    // 光标默认落当前值行（read-only，渲染行 = section 头 +1）。
    let cursor = picker.cursor;
    let bounded = picker.render_lines_width(80);
    let selected = bounded[1 + cursor].clone();
    assert_eq!(
        selected.style.bg,
        Some(dsh_build_tui::theme::selection_row_bg()),
        "选中行整行叠主题选中色底纹"
    );
    assert_eq!(selected.width(), 80, "整行铺底到面板宽度");
    assert_eq!(
        selected.spans.last().map(|span| span.style.bg),
        Some(Some(dsh_build_tui::theme::selection_row_bg())),
        "行尾留白也属于选中底（无彩色终端也可辨）"
    );
    let other = 1 + ((cursor + 1) % picker.options.len());
    assert_eq!(crate_bg(bounded[other].clone()), None, "非选中行无底纹");
}

fn crate_bg(line: ratatui::text::Line<'static>) -> Option<Color> {
    line.spans.iter().find_map(|span| span.style.bg)
}


/// 目录热变化后的环：revision 推进（TS catalog-changed 重推），danger 行
/// 消失（确认面即将失效的场景）。
fn ring_payload_after_catalog_change() -> serde_json::Value {
    json!({
        "revision": 9,
        "currentValue": "read-only",
        "options": [
            { "value": "read-only", "name": "Read-only", "sandbox": "read-only" },
            { "value": "workspace-write", "name": "Workspace Write",
              "sandbox": "workspace-write" }
        ]
    })
}

#[test]
fn danger_confirm_revalidates_at_the_confirm_instant_and_returns_to_the_list() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_presets", ring_payload()));

    // 环到达 danger → 打开确认面（代际 = 环的 revision 3）。
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert_eq!(drain(&shared).len(), 1, "第一段 = workspace-write 官方命令");
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "危险到达不 emit");
    assert!(model.is_permission_picker_open());
    assert_eq!(model.permission_picker().unwrap().revision, 3);

    // 武装（第一 Enter），随后 catalog 热变化：TS 重推环（revision 9，
    // danger 行消失）。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty());
    assert!(
        model.permission_picker().unwrap().confirm_danger,
        "第一 Enter 武装"
    );
    model.apply(&control(
        "permission_presets",
        ring_payload_after_catalog_change(),
    ));

    // 确认瞬间（第二 Enter）：代纪落后于环 → 确认失效 —— 不 emit，按环数据
    // 就地刷新列表（danger 行不再在列）、解除武装，可见失效提示。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "过期确认绝不 emit 官方命令");
    assert!(model.is_permission_picker_open(), "回到列表（面板保持）");
    let picker = model.permission_picker().unwrap();
    assert!(!picker.confirm_danger, "解除武装");
    assert_eq!(picker.options.len(), 2, "列表换新（danger 行消失）");
    assert_eq!(picker.dangerous.len(), 0, "危险集按新目录重折");
    assert!(
        model
            .command_hint_line()
            .is_some_and(|hint| hint.to_string().contains("已失效")),
        "可见失效提示: {:?}",
        model.command_hint_line().map(|h| h.to_string())
    );

    // 刷新后的列表上确认恢复正常：光标夹到末行（workspace-write，非危险）
    // —— 单 Enter 直接 emit（非危险行无确认门），官方通道不变。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].line.as_deref(),
        Some("/permission workspace-write"),
        "目录一致后确认放行（官方命令通道）"
    );
}

/// 过期 → 完整刷新（代际/默认标记跟进）→ **重新武装 →
/// 确认成功** —— 刷新后的二次尝试不再被永久判过期。
#[test]
fn stale_confirm_refresh_then_rearm_confirms_with_fresh_revision() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_presets", ring_payload()));

    // 环到达 danger → 打开确认面（代际 3），武装。
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert_eq!(drain(&shared).len(), 1);
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(model.is_permission_picker_open());
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(model.permission_picker().unwrap().confirm_danger);

    // catalog 热变化：新环（revision 9）—— danger 行仍在列、默认标记换成
    // workspace-write。第二 Enter：代际落后 → 确认失效、就地刷新。
    model.apply(&control(
        "permission_presets",
        json!({
            "revision": 9,
            "currentValue": "read-only",
            "defaultPreset": "workspace-write",
            "options": [
                { "value": "read-only", "name": "Read-only", "sandbox": "read-only" },
                { "value": "workspace-write", "name": "Workspace Write",
                  "sandbox": "workspace-write" },
                { "value": "danger-full-access", "name": "Danger",
                  "sandbox": DANGER_SANDBOX }
            ]
        }),
    ));
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "过期确认不 emit");
    let picker = model.permission_picker().unwrap();
    assert!(!picker.confirm_danger, "解除武装、回到列表");
    assert_eq!(
        picker.revision, 9,
        "M2：refresh 跟进代际（否则二次尝试永久过期）"
    );
    assert_eq!(
        picker.default_value.as_deref(),
        Some("workspace-write"),
        "M2：refresh 跟进默认标记"
    );

    // 二次尝试：重新武装 → 第二 Enter 放行，token 带刷新后的代际 9。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "重新武装不 emit");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1, "刷新后的确认成功");
    assert_eq!(actions[0].r#type, "permission-confirm");
    assert_eq!(actions[0].preset.as_deref(), Some("danger-full-access"));
    assert_eq!(actions[0].revision, Some(9), "token = 刷新后的最新代际");
    assert_eq!(
        actions[0].armed_current.as_deref(),
        Some("read-only"),
        "token = 刷新后的环可见 current（XF-C）"
    );
}

/// 武装后光标移动即解除武装 —— 第二 Enter 只对武装行生效，
/// 移动后落在另一危险行必须重新走该行自己的确认。
#[test]
fn cursor_move_after_arm_disarms_the_confirm_gate() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_presets", ring_payload()));

    // 环到 danger → 打开确认面，武装（光标在 danger 行）。
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert_eq!(drain(&shared).len(), 1);
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(model.permission_picker().unwrap().confirm_danger);

    // ↑ 移到 workspace-write（非危险）：武装解除；Enter 直接 emit 该行
    //（非危险行无门），绝不带着上一行的武装态跳门。
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(
        !model.permission_picker().unwrap().confirm_danger,
        "移动解除武装"
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "command-submit", "非危险行走官方命令");
    assert_eq!(
        actions[0].line.as_deref(),
        Some("/permission workspace-write")
    );
}

/// session_reset 清场后，残留确认面的第二 Enter 不再可达
///（确认面属上一会话的呈现态，reset_session_projection 一并清除）。
#[test]
fn session_reset_clears_an_open_danger_confirm_face() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_presets", ring_payload()));
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert_eq!(drain(&shared).len(), 1);
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(model.permission_picker().unwrap().confirm_danger);

    // 会话重绑（fork/rewind/resume 的 in-process 切换）。
    model.apply(&control(
        "session_reset",
        json!({ "agentId": "agent-2", "generation": 4 }),
    ));
    assert!(!model.is_permission_picker_open(), "确认面不跨会话存活");
    // 第二 Enter 落在 composer：不产生任何 permission 动作。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        drain(&shared)
            .iter()
            .all(|a| a.r#type != "permission-confirm"),
        "残留武装不可达"
    );
}

#[test]
fn danger_confirm_proceeds_when_catalog_generation_is_current() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control("permission_presets", ring_payload()));

    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert_eq!(drain(&shared).len(), 1);
    handle_key(&key(KeyCode::BackTab), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty());
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain(&shared).is_empty(), "第一 Enter 只武装");
    // 目录未变（环 revision == 确认面 revision）：确认瞬间直接放行
    //（放行 = permission-confirm 送 TS 复验）。
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain(&shared);
    assert_eq!(actions.len(), 1, "未过期的确认不被拦截");
    assert_eq!(actions[0].r#type, "permission-confirm");
    assert_eq!(actions[0].preset.as_deref(), Some("danger-full-access"));
    assert_eq!(actions[0].revision, Some(3));
    assert_eq!(
        actions[0].armed_current.as_deref(),
        Some("workspace-write"),
        "token 带武装时刻环的 current（首段乐观推进后的值，XF-C）"
    );
}

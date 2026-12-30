//! （grok-experience-， 输入便
//! 利+审批预览+usage 折叠+通知）：
//! repaste-to-expand：同内容再粘贴展开 chip（不重复插块）;
//! composer 鼠标接线：渲染期发布的 textarea rect + 引擎 handle_mouse
//!   点击定位光标（可单测的抽象层）;
//! A 半：审批卡 callId 配对参数预览（Rust 侧配对）+ 未配对诚实降级;
//! per-step 用量行默认折叠（turnUsage opt-in）、回合聚合折进
//!   完成标记（Fullscreen e 展开 / Minimal 标记行内联）;
//! 回合完成/审批到达/turn-start 置位通知事件（事件循环排水面）。

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{PresentationModel, ScreenMode};
use dsh_build_tui::tui::{TimelineModel, handle_paste};
use serde_json::json;
use xai_ratatui_textarea::{TextArea, TextAreaState};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}


#[test]
fn repaste_same_content_expands_the_chip_instead_of_duplicating() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let paste = "l1\nl2\nl3\nl4\nl5"; // ≥ PASTE_CHIP_MIN_LINES → chip

    handle_paste(paste, &mut textarea, &mut model);
    assert_eq!(textarea.elements().len(), 1, "大粘贴折叠为一个 chip");
    assert!(textarea.text().contains(paste), "全文保留可提交");

    // 同内容再粘贴 → 展开（inline），不重复插入第二份（grok repaste-to-expand
    // @ d71f6e0：再粘贴 = 展开手势，光标落在展开区域之后）。
    handle_paste(paste, &mut textarea, &mut model);
    assert!(textarea.elements().is_empty(), "repaste 展开原子 chip");
    assert_eq!(
        textarea.text().matches(paste).count(),
        1,
        "缓冲只有一份内容（再粘贴 = 展开，非重复插入）"
    );
    assert_eq!(textarea.cursor(), textarea.text().len(), "光标在展开区之后");

    // 不同内容再粘贴 → 照旧折为新 chip。
    handle_paste("x1\nx2\nx3\nx4\nx5", &mut textarea, &mut model);
    assert_eq!(textarea.elements().len(), 1, "异内容 = 新 chip");
}


#[test]
fn composer_click_positions_the_cursor_via_published_rect() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("hello world");
    let mut state = TextAreaState::default();
    let area = ratatui::layout::Rect::new(0, 0, 60, 6);
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(ratatui::backend::TestBackend::new(60, 6))
            .expect("test backend");
    terminal
        .draw(|frame| {
            dsh_build_tui::tui::render_composer_block(
                frame, &mut model, &textarea, &mut state, area, true,
            );
        })
        .unwrap();

    // 渲染期发布的 textarea rect（事件循环路由的输入面）。
    let rect = model
        .composer_ta_rect()
        .expect("render publishes the composer rect");
    assert!(rect.width > 0 && rect.height > 0);
    // 前缀 `❯ ` 内缩 2 列；光标落在第 8 个字符（'w'）→ rect.x + 8。
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 8,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::empty(),
    };
    let action = textarea.handle_mouse(click, rect, TextAreaState::default());
    assert_eq!(
        action,
        xai_ratatui_textarea::MouseAction::CursorPlaced,
        "引擎返回光标落点动作"
    );
    assert_eq!(textarea.cursor(), 8, "点击定位光标到 buffer 位 8");

    // 区外事件不归 composer（路由判定层）。
    let outside = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + rect.width + 1,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::empty(),
    };
    let inside = |m: &MouseEvent, r: ratatui::layout::Rect| {
        m.column >= r.x && m.column < r.x + r.width && m.row >= r.y && m.row < r.y + r.height
    };
    assert!(!inside(&outside, rect), "区外点击由 Timeline 语义接管");
}

//
// 观察：composer 内点击后输入仍落行尾。真机复核同一 SHA
// 二进制在 11 个场景全部定位正确，观察不可复现；但 的部分转发（rect 内
// 事件才喂引擎）与 grok 宿主契约不符——composer 内起手、composer 外松开的拖
// 选让引擎 drag 状态永久卡死，下一次点击被改判为拖选续程（幻影选区 + 静默剪
// 贴板覆写）。本节钉住：①单行/多行/CJK 的点击→光标偏移；②rect 外左键
// Drag/Up 的路由与引擎收尾；③路由表全表。

fn f2_publish_rect(model: &mut TimelineModel, textarea: &TextArea) -> ratatui::layout::Rect {
    let mut state = TextAreaState::default();
    let area = ratatui::layout::Rect::new(0, 0, 60, 6);
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(ratatui::backend::TestBackend::new(60, 6))
            .expect("test backend");
    terminal
        .draw(|frame| {
            dsh_build_tui::tui::render_composer_block(
                frame, model, textarea, &mut state, area, true,
            );
        })
        .unwrap();
    model
        .composer_ta_rect()
        .expect("render publishes the composer rect")
}

fn f2_click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: crossterm::event::KeyModifiers::empty(),
    }
}

#[test]
fn f2_click_offsets_single_line_multiline_and_cjk_drafts() {
    // ① 单行：点击 'C' → 光标落 buffer 位 2，续输入插在点击处。
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("ABCDE");
    let rect = f2_publish_rect(&mut model, &textarea);
    let action =
        textarea.handle_mouse(f2_click(rect.x + 2, rect.y), rect, TextAreaState::default());
    assert_eq!(action, xai_ratatui_textarea::MouseAction::CursorPlaced);
    textarea.insert_str("X");
    assert_eq!(textarea.text(), "ABXCDE", "单行点击句中后续输入落点击处");

    // ② 多行（后 composer 真实多行）：点击第二行 'F'（行内显示列 7）。
    //    buffer 偏移 = 第一行 14 字节（3 CJK ×3 + ABCD 4 + \n 1）+ 第二行 10
    //    字节（3 CJK ×3 + E 1）= 24。
    let mut textarea = TextArea::new();
    textarea.set_text("第一行ABCD\n第二行EFGH\n第三行ijkl");
    let rect = f2_publish_rect(&mut model, &textarea);
    let action = textarea.handle_mouse(
        f2_click(rect.x + 7, rect.y + 1),
        rect,
        TextAreaState::default(),
    );
    assert_eq!(action, xai_ratatui_textarea::MouseAction::CursorPlaced);
    assert_eq!(textarea.cursor(), 24, "第二行 'F' 的字节偏移");
    textarea.insert_str("X");
    assert!(
        textarea.text().contains("第二行EXFGH"),
        "多行点击第二行中段后输入落该处"
    );

    // ③ CJK 混排：显示列换算（中文各占 2 列）——点击 'B'（显示列 5）。
    //    buffer 偏移 = 中文 6 字节 + A 1 字节 = 7。
    let mut textarea = TextArea::new();
    textarea.set_text("中文AB");
    let rect = f2_publish_rect(&mut model, &textarea);
    let action =
        textarea.handle_mouse(f2_click(rect.x + 5, rect.y), rect, TextAreaState::default());
    assert_eq!(action, xai_ratatui_textarea::MouseAction::CursorPlaced);
    assert_eq!(textarea.cursor(), 7, "CJK 宽度字符按显示列换算到字节偏移");
    textarea.insert_str("X");
    assert_eq!(textarea.text(), "中文AXB", "CJK 行点击后输入落显示列对齐处");
}

#[test]
fn f2_drag_beyond_composer_edge_finalizes_engine_state() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("ABCDE");
    let rect = f2_publish_rect(&mut model, &textarea);

    // composer 内起拖（Down + 行内 Drag）→ 划出 composer（下方两行）松开 Up。
    let drag = |column: u16, row: u16| MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column,
        row,
        modifiers: crossterm::event::KeyModifiers::empty(),
    };
    let up = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: rect.x + 4,
        row: rect.y + 2, // rect 外（composer 下方）
        modifiers: crossterm::event::KeyModifiers::empty(),
    };
    textarea.handle_mouse(f2_click(rect.x + 1, rect.y), rect, TextAreaState::default());
    textarea.handle_mouse(drag(rect.x + 3, rect.y), rect, TextAreaState::default());
    assert!(textarea.selection_range().is_some(), "行内拖选出选区");
    // 旧路由在此把 Up 交给 Timeline 语义 → 引擎 drag_active 卡死。
    textarea.handle_mouse(up, rect, TextAreaState::default());
    // grok 语义：keep_selection_after_mouseup=true，选区松开后保留；卡死的
    // 是 drag_active/anchor —— 只能从「下一次点击的动作」观测：收尾后的下一
    // 次点击必须是全新点击（CursorPlaced），而非拖选续程（SelectionUpdated）。
    let action =
        textarea.handle_mouse(f2_click(rect.x + 2, rect.y), rect, TextAreaState::default());
    assert_eq!(action, xai_ratatui_textarea::MouseAction::CursorPlaced);
    assert_eq!(textarea.cursor(), 2);
    assert!(textarea.selection_range().is_none(), "Down 清除旧选区");
    textarea.insert_str("X");
    assert_eq!(textarea.text(), "ABXCDE");

    // 反证（机制钉住）：同款拖选但 Up 缺席（旧路由的卡死形态）——下一次
    // 点击被引擎改判为拖选续程 SelectionUpdated。
    let mut textarea = TextArea::new();
    textarea.set_text("ABCDE");
    let rect = f2_publish_rect(&mut model, &textarea);
    textarea.handle_mouse(f2_click(rect.x + 1, rect.y), rect, TextAreaState::default());
    textarea.handle_mouse(drag(rect.x + 3, rect.y), rect, TextAreaState::default());
    // （Up 被旧路由吞掉——不喂引擎）
    let wedged =
        textarea.handle_mouse(f2_click(rect.x + 2, rect.y), rect, TextAreaState::default());
    assert_eq!(
        wedged,
        xai_ratatui_textarea::MouseAction::SelectionUpdated,
        "缺 Up 时下一次点击被改判为拖选续程（转发补全所消除的卡死）"
    );
}

#[test]
fn f2_engine_up_without_drag_is_nothing_so_timeline_fall_through_applies() {
    // 无拖选时的裸 Up → 引擎 Nothing（路由层据此回落 Timeline 滚动条语义）。
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("ABCDE");
    let rect = f2_publish_rect(&mut model, &textarea);
    let up = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: rect.x + 1,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::empty(),
    };
    assert_eq!(
        textarea.handle_mouse(up, rect, TextAreaState::default()),
        xai_ratatui_textarea::MouseAction::Nothing
    );
}

#[test]
fn composer_capture_routes_release_outside_the_editor() {
    use dsh_build_tui::fullscreen::FullscreenFocus;
    use dsh_build_tui::tui::dispatch_composer_mouse;

    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("ABCDE");
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    let rect = f2_publish_rect(&mut model, &textarea);
    let state = TextAreaState::default();
    dispatch_composer_mouse(
        &mut model,
        f2_click(rect.x + 1, rect.y),
        &mut textarea,
        &state,
    );
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    dispatch_composer_mouse(
        &mut model,
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: rect.x + 3,
            row: rect.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        },
        &mut textarea,
        &state,
    );
    dispatch_composer_mouse(
        &mut model,
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: rect.right() + 3,
            row: rect.bottom() + 1,
            modifiers: crossterm::event::KeyModifiers::NONE,
        },
        &mut textarea,
        &state,
    );
    assert_eq!(textarea.take_clipboard().as_deref(), Some("BC"));
    dispatch_composer_mouse(
        &mut model,
        f2_click(rect.x + 2, rect.y),
        &mut textarea,
        &state,
    );
    assert_eq!(textarea.cursor(), 2);
    assert!(textarea.selection_range().is_none());
}


#[test]
fn approval_card_pairs_call_args_preview_by_call_id() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "call-1",
            "view": {
                "card": "terminal",
                "title": "rm -rf build/",
                "description": "删除构建目录",
            },
        }),
    ));
    model.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "callId": "call-1", "toolName": "bash" }),
        )
        .with_control(true),
    );
    let card = model
        .blocking_lines()
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(card.contains("? approval · bash"), "卡片头: {card}");
    assert!(
        card.contains("将执行 · rm -rf build/"),
        "callId 配对出将执行的命令: {card}"
    );
    assert!(card.contains("删除构建目录"), "参数摘要行: {card}");

    // 未配对（key 是工具名回退/无该 callId）→ 诚实降级为无预览。
    let mut bare = TimelineModel::new();
    bare.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "callId": "ghost", "toolName": "bash" }),
        )
        .with_control(true),
    );
    let card = bare
        .blocking_lines()
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!card.contains("将执行"), "未配对不伪造预览: {card}");
}


#[test]
fn fullscreen_turn_usage_folds_into_marker_and_e_expands_it() {
    let mut model = PresentationModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "hi" })));
    let mut start = ev(2, "turn", json!({ "turn": 1 }));
    start.time = Some(1_000.0);
    model.apply(&start);
    let mut answer = ev(
        3,
        "assistant_message",
        json!({
            "content": "answer",
            "usage": { "inputTokens": 2_700, "outputTokens": 609 },
        }),
    );
    answer.time = Some(4_000.0);
    model.apply(&answer);
    let mut end = ev(
        4,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": {
                "uncachedInputTokens": 2_700,
                "outputTokens": 609,
                "totalTokens": 3_309,
            },
        }),
    );
    end.time = Some(4_800.0);
    model.apply(&end);

    // 官方聚合挂在标记节点，默认行同时展示总量与本地结束时间。
    let marker_id = model
        .nodes()
        .iter()
        .find(|n| n.kind == dsh_build_tui::fullscreen::FullscreenNodeKind::TurnComplete)
        .expect("completed turn lands the marker")
        .id;
    let marker_usage = model
        .nodes()
        .iter()
        .find(|n| n.id == marker_id)
        .and_then(|n| n.turn_usage.clone())
        .expect("official turn usage");
    assert_eq!(marker_usage.total_tokens, 3_309);

    // 默认档（未开 turnUsage）：标记行只留耗时，不展示用量总量与完整明细。
    model.jump_end(); // 选区 = 标记的前驱（最后可选节点）
    let rows = model.viewport(80, 10).rows;
    let texts: Vec<String> = rows.iter().map(|l| l.to_string()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("耗时 3.8s") && !t.contains("Tokens") && !t.contains("结束")),
        "默认回合尾只留耗时: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("总用量")),
        "默认折叠完整明细: {texts:?}"
    );

    // 开启 turnUsage：回合尾展示可展开用量段，完整桶明细仍折叠。
    let items: std::collections::HashMap<String, bool> =
        [("turnUsage".to_string(), true)].into_iter().collect();
    model.set_display_items(&items);
    let rows = model.viewport(80, 10).rows;
    let texts: Vec<String> = rows.iter().map(|l| l.to_string()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("耗时 3.8s") && t.contains("▸ 3,309 Tokens · 本轮用量")),
        "支持用量档位展示总量折叠段: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("总用量")),
        "用量开启但未按 e 时仍折叠完整明细: {texts:?}"
    );

    // e（toggle_completion_usage）展开 → 完整明细行可见；再 e 收起。
    assert!(model.toggle_completion_usage(), "相邻标记可展开");
    let rows = model.viewport(80, 20).rows;
    let texts: Vec<String> = rows.iter().map(|l| l.to_string()).collect();
    let detail = texts.join("\n");
    for field in ["总用量 3.3K tok", "输出 609 tok", "缓存读 暂无数据", "缓存写 暂无数据"] {
        assert!(detail.contains(field), "展开后明细允许换行: {texts:?}");
    }
    assert!(model.toggle_completion_usage(), "再按收起");
    let rows = model.viewport(80, 10).rows;
    assert!(
        !rows.iter().any(|l| l.to_string().contains("总用量")),
        "收起后明细隐藏"
    );

    // 合同不变：游走仍不落在标记上。
    for _ in 0..3 {
        model.move_selection(1);
        assert_ne!(model.selected_id(), Some(marker_id), "标记不进选区");
    }
}

#[test]
fn per_step_usage_row_stays_folded_by_default_and_opts_in_via_turnusage() {
    let mut model = PresentationModel::new();
    model.apply(&ev(
        1,
        "assistant_message",
        json!({
            "content": "answer",
            "usage": { "inputTokens": 800, "outputTokens": 1_500 },
        }),
    ));
    // 默认（无 turnUsage 项）：不占历史行；数据保留在节点。
    assert!(model.nodes()[0].usage_meta.is_some(), "数据保留");
    let rows = model.viewport(80, 10).rows;
    assert!(
        !rows.iter().any(|l| l.to_string().contains("↑ 800")),
        "默认折叠 per-step 行"
    );

    // turnUsage on（verbose/debug）：恢复 契约的行内呈现。
    let items: std::collections::HashMap<String, bool> =
        [("turnUsage".to_string(), true)].into_iter().collect();
    model.set_display_items(&items);
    let rows = model.viewport(80, 10).rows;
    assert!(
        rows.iter().any(|l| l.to_string().contains("↑ 800")),
        "turnUsage on 恢复行内呈现"
    );
}

#[test]
fn minimal_marker_carries_turn_aggregate_and_queues_completion_notification() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Minimal;
    let mut start = ev(1, "turn", json!({ "turn": 1 }));
    start.time = Some(1_000.0);
    model.apply(&start);
    assert!(
        model
            .take_pending_notifications()
            .iter()
            .any(|n| matches!(n, dsh_build_tui::notify::NotifyEvent::TurnStarted)),
        "turn/start 置位标题事件（◐ 运行态）"
    );
    model.apply(&ev(
        2,
        "assistant_message",
        json!({
            "content": "answer",
            "usage": { "inputTokens": 2_700, "outputTokens": 609 },
        }),
    ));
    let mut end = ev(
        3,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": {
                "uncachedInputTokens": 2_700,
                "outputTokens": 609,
                "totalTokens": 3_309,
            },
        }),
    );
    end.time = Some(4_800.0);
    model.apply(&end);

    // Minimal 完成标记行内联官方回合聚合（scrollback 不可重渲 → 标记即折叠位）。
    let commits = model.take_commits(80);
    let marker = commits
        .iter()
        .flat_map(|c| c.lines.iter())
        .map(|l| l.to_string())
        .find(|t| t.contains("回合完成"))
        .expect("完成标记落 pending");
    assert!(
        marker.contains("● 回合完成 · 3.8s · 3.3K tok · 结束 00:00"),
        "标记行带聚合: {marker}"
    );

    // 完成通知事件置位（事件循环排水写出；排水即清空）。
    let events = model.take_pending_notifications();
    assert!(
        events
            .iter()
            .any(|n| matches!(n, dsh_build_tui::notify::NotifyEvent::TurnCompleted { .. })),
        "回合完成置位通知: {events:?}"
    );
    assert!(model.take_pending_notifications().is_empty(), "排水即清空");

    // 无用量回合：标记不带聚合段，但完成通知照发。
    let mut plain = TimelineModel::new();
    plain.screen_mode = ScreenMode::Minimal;
    let mut s = ev(1, "turn", json!({ "turn": 1 }));
    s.time = Some(1_000.0);
    plain.apply(&s);
    plain.apply(&ev(2, "assistant_message", json!({ "content": "x" })));
    let mut e = ev(
        3,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    );
    e.time = Some(2_000.0);
    plain.apply(&e);
    let marker = plain
        .take_commits(80)
        .iter()
        .flat_map(|c| c.lines.iter())
        .map(|l| l.to_string())
        .find(|t| t.contains("回合完成"))
        .unwrap();
    assert!(!marker.contains('↑'), "无用量不带聚合段: {marker}");
    assert!(
        plain
            .take_pending_notifications()
            .iter()
            .any(|n| matches!(n, dsh_build_tui::notify::NotifyEvent::TurnCompleted { .. }))
    );
}


#[test]
fn cancelled_and_failed_turns_restore_idle_title_without_alerting() {
    use dsh_build_tui::notify::{NotifyEvent, sequence};
    for reason in ["cancelled", "failed"] {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        model.take_pending_notifications();
        model.apply(&ev(
            2,
            "turn",
            json!({ "turn": 1, "reason": { "kind": reason } }),
        ));
        let events = model.take_pending_notifications();
        assert_eq!(events, vec![NotifyEvent::TurnIdle], "{reason}");
        assert_eq!(sequence(&events[0]), b"\x1b]2;dsh-build\x07");
    }
}

#[test]
fn approval_resolution_restores_running_title_without_another_alert() {
    use dsh_build_tui::notify::{NotifyEvent, sequence};
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(
        &ev(
            2,
            "approval_request",
            json!({"revision":1, "requestId": "r9", "callId": "call-9", "toolName": "bash" }),
        )
        .with_control(true),
    );
    model.take_pending_notifications();
    model.apply(
        &ev(
            3,
            "approval_decided",
            json!({"revision":1,"callId":"call-9", "requestId": "r9", "outcome": "allowed-once" }),
        )
        .with_control(true),
    );
    let events = model.take_pending_notifications();
    assert_eq!(events, vec![NotifyEvent::ApprovalResumed]);
    assert_eq!(sequence(&events[0]), "\x1b]2;◐ dsh-build\x07".as_bytes());
}

#[test]
fn approval_arrival_queues_notification_and_display_item_gates_it() {
    let mut model = TimelineModel::new();
    assert!(
        model.notifications_enabled(),
        "`notifications` display 项默认开（Grok [ui.notifications] 对齐）"
    );
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "callId": "call-9", "toolName": "bash" }),
        )
        .with_control(true),
    );
    let events = model.take_pending_notifications();
    assert_eq!(
        events,
        vec![dsh_build_tui::notify::NotifyEvent::ApprovalArrived {
            tool: "bash".into()
        }],
        "审批到达置位通知事件"
    );

    // display 项 off：配置面可关（事件循环排水侧判 enabled 跳过写序列）。
    let mut off = TimelineModel::new();
    off.apply(
        &PresentationEvent::new(
            u32::MAX,
            "display_config",
            json!({ "items": { "notifications": false } }),
        )
        .with_control(true),
    );
    assert!(!off.notifications_enabled(), "display 项可关");
}

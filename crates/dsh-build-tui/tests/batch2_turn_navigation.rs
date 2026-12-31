//! 回合阅读/导航回归（在既有 / 覆盖上同步批准目标）。
//!
//! 覆盖：可见回合组头退役但隐藏锚仍支撑 jump/fork；⇧H/⇧L 轮跳不依赖组头；
//! `/jump` 无参列表/预览/Esc 完整恢复/Enter 本地确认；独立两列 rail 的资格、
//! 顺序/window/active/chevron、整条命中、空白消费与 hover 清理；
//! 既有 分态提示条与工作面条目保持不变。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::shortcuts::{ShortcutContext, ShortcutRegistry};
use dsh_build_tui::tui::{
    TimelineModel, handle_config_picker_key, handle_jump_picker_key, handle_key,
    handle_settings_picker_key,
};

fn ev(seq: u32, kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_str, payload)
}

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn shift_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

/// 三个完成回合（各含用户消息），外加一个进行中的回合 4。
fn multi_turn_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    let mut seq = 1u32;
    for turn in 1..=3u64 {
        model.apply(&ev(seq, kind::TURN, json!({ "turn": turn })));
        seq += 1;
        model.apply(&ev(
            seq,
            kind::USER_MESSAGE,
            json!({ "content": format!("第 {turn} 个问题") }),
        ));
        seq += 1;
        model.apply(&ev(
            seq,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": format!("第 {turn} 个回答") }),
        ));
        seq += 1;
        model.apply(&ev(
            seq,
            kind::TURN,
            json!({ "turn": turn, "reason": { "kind": "completed" }, "hasFinalAssistantText": true }),
        ));
        seq += 1;
    }
    model.apply(&ev(seq, kind::TURN, json!({ "turn": 4 })));
    model.apply(&ev(
        seq + 1,
        kind::USER_MESSAGE,
        json!({ "content": "还在跑" }),
    ));
    model
}


fn enable_rail(model: &mut TimelineModel) {
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({
            "preset": "default",
            "items": {
                "user": true,
                "assistant": true,
                "tools": true,
                "turnBoundary": true
            },
            "timeline": { "enabled": true }
        }),
    ));
}

fn top_text(model: &mut TimelineModel, width: u16, height: u16) -> String {
    let _ = model.fullscreen_mut().viewport(width, height);
    model
        .fullscreen_mut()
        .viewport(width, height)
        .rows
        .iter()
        .find(|line| !line.to_string().trim().is_empty())
        .map(|line| line.to_string())
        .unwrap_or_default()
}

#[test]
fn visible_turn_headers_are_gone_but_anchors_and_completion_markers_remain() {
    let mut model = multi_turn_model();
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "values": {"forkAllowed": true}
        }),
    ));
    let rows = model.fullscreen_mut().viewport(80, 40).rows;
    assert!(
        !rows.iter().any(|line| line.to_string().contains("回合 2")),
        "no visible「回合 N」header: {rows:?}"
    );
    assert!(
        !rows.iter().any(|line| line.to_string().contains("── Turn")),
        "no raw Turn decoration: {rows:?}"
    );
    let complete_rows = rows
        .iter()
        .filter(|line| line.to_string().contains("回合完成"))
        .count();
    assert_eq!(complete_rows, 3, "three completion markers");
    assert_eq!(model.fullscreen().turn_count(), 4, "all four anchors kept");

    // The hidden start/end Turn nodes still support jump and fork identity.
    assert!(model.fullscreen_mut().jump_to_turn_number(2));
    let _ = model.fullscreen_mut().viewport(80, 40);
    assert_eq!(model.fullscreen().active_turn_number(), Some(2));
    assert_eq!(model.fullscreen().fork_selected_turn_number(), Some(2));
}

#[test]
fn shift_h_and_l_jump_between_turns_without_header_rows() {
    let mut model = multi_turn_model();
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    model.fullscreen_mut().toggle_focus();
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);

    handle_key(
        &shift_key(KeyCode::Char('H')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.fullscreen().follow(), "jump leaves follow");
    assert_eq!(textarea.text(), "", "⇧H never reaches the draft");

    for _ in 0..3 {
        handle_key(
            &shift_key(KeyCode::Char('H')),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let top = top_text(&mut model, 80, 10);
    assert!(top.contains("第 1 个问题"), "⇧H lands turn 1: {top}");
    assert_eq!(model.fullscreen().active_turn_number(), Some(1));

    for expected in 2..=3u64 {
        handle_key(
            &shift_key(KeyCode::Char('L')),
            &shared,
            &mut textarea,
            &mut model,
        );
        let top = top_text(&mut model, 80, 10);
        assert!(
            top.contains(&format!("第 {expected} 个问题")),
            "⇧L lands turn {expected}: {top}"
        );
        assert_eq!(model.fullscreen().active_turn_number(), Some(expected));
    }
}

#[test]
fn lowercase_h_l_still_reflow_and_composer_h_types_normally() {
    let mut model = multi_turn_model();
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    model.fullscreen_mut().toggle_focus();

    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    assert_eq!(textarea.text(), "h", "lowercase h reflows");

    handle_key(
        &shift_key(KeyCode::Char('L')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "hL", "composer types uppercase L");
    assert!(
        !model.jump_picker_open(),
        "no picker side effects from composer typing"
    );
}


#[test]
fn jump_picker_starts_at_viewport_turn_and_has_no_numeric_state() {
    let mut model = multi_turn_model();
    model.apply(&control(kind::JUMP_PICKER, json!({})));
    let picker = model.jump_picker().expect("picker open");
    assert_eq!(
        picker.rows.last().map(|row| row.turn),
        Some(4),
        "rows cover all turns including the running one"
    );
    assert_eq!(
        picker.rows[picker.cursor].turn, 4,
        "cursor starts at the viewport/latest turn"
    );
    let lines: Vec<String> = picker
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        !lines.iter().any(|line| line.contains("跳转目标")),
        "no numeric target row: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("↑↓/jk 预览")),
        "footer documents preview: {lines:?}"
    );

    // Numeric keys are consumed, never parsed as a target.
    handle_jump_picker_key(&key(KeyCode::Char('1')), &mut model);
    assert_eq!(model.jump_picker().map(|p| p.rows[p.cursor].turn), Some(4));
}

#[test]
fn jump_picker_previews_and_esc_restores_reader_state() {
    let mut model = multi_turn_model();
    let _ = model.fullscreen_mut().viewport(80, 10);
    let before_selected = model.fullscreen().selected_id();
    let before_anchor = model.fullscreen().anchor();
    let before_follow = model.fullscreen().follow();
    let before_scroll = model.fullscreen().scroll_top();

    model.apply(&control(kind::JUMP_PICKER, json!({})));
    assert!(model.jump_picker_open());
    let start = model
        .jump_picker()
        .map(|p| p.rows[p.cursor].turn)
        .expect("cursor");
    let (key_code, expected) = if start > 1 {
        (KeyCode::Up, start - 1)
    } else {
        (KeyCode::Down, start + 1)
    };
    handle_jump_picker_key(&key(key_code), &mut model);
    assert_eq!(
        model.jump_picker().map(|p| p.rows[p.cursor].turn),
        Some(expected)
    );
    let top = top_text(&mut model, 80, 10);
    assert!(
        top.contains(&format!("第 {expected} 个问题")),
        "preview scrolls: {top}"
    );

    handle_jump_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.jump_picker_open(), "Esc closes");
    assert_eq!(model.fullscreen().selected_id(), before_selected);
    assert_eq!(model.fullscreen().anchor(), before_anchor);
    assert_eq!(model.fullscreen().follow(), before_follow);
    assert_eq!(model.fullscreen().scroll_top(), before_scroll);
}

#[test]
fn jump_picker_enter_confirms_locally_with_zero_tuiaction() {
    let mut model = multi_turn_model();
    let shared = SharedState::new();
    model.apply(&control(kind::JUMP_PICKER, json!({})));
    handle_jump_picker_key(&key(KeyCode::Up), &mut model);
    handle_jump_picker_key(&key(KeyCode::Enter), &mut model);
    assert!(!model.jump_picker_open(), "Enter closes the picker");
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "jump is local — no TuiAction"
    );
    let top = top_text(&mut model, 80, 10);
    assert!(top.contains("第 3 个问题"), "Enter lands on turn 3: {top}");
}

#[test]
fn jump_turn_rows_carry_labels_and_outcomes() {
    let model = multi_turn_model();
    let rows = model.fullscreen().jump_turn_rows();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].0, 1);
    assert_eq!(rows[0].1, "第 1 个问题");
    assert!(matches!(
        rows[0].2,
        dsh_build_tui::fullscreen::TurnOutcome::Success
    ));
    assert!(matches!(
        rows[3].2,
        dsh_build_tui::fullscreen::TurnOutcome::Neutral
    ));
}


#[test]
fn rail_requires_setting_two_turns_sixty_columns_and_three_rows() {
    let mut model = multi_turn_model();
    let view = model.fullscreen_mut().viewport(80, 10);
    assert!(view.rail.is_none(), "setting defaults off");
    assert_eq!(view.content_width, 78, "scrollbar gutter remains");

    enable_rail(&mut model);
    let view = model.fullscreen_mut().viewport(80, 10);
    let rail = view.rail.as_ref().expect("rail eligible");
    assert_eq!(rail.x, 78);
    assert_eq!(view.content_width + 1, rail.x);
    assert_eq!(rail.ticks, vec![1, 2, 3, 4]);
    assert_eq!(rail.ticks_y, 3);
    assert_eq!(rail.up_y, 2);
    assert_eq!(rail.down_y, 7);

    let narrow = model.fullscreen_mut().viewport(59, 10);
    assert!(narrow.rail.is_none(), "59 cols hides the rail");
    assert_eq!(narrow.content_width, 57);
    let short = model.fullscreen_mut().viewport(80, 2);
    assert!(short.rail.is_none(), "height < 3 hides the rail");

    let mut one_turn = TimelineModel::new();
    one_turn.apply(&ev(1, kind::TURN, json!({ "turn": 1 })));
    one_turn.apply(&ev(2, kind::USER_MESSAGE, json!({ "content": "only" })));
    enable_rail(&mut one_turn);
    assert!(one_turn.fullscreen_mut().viewport(80, 10).rail.is_none());
}

#[test]
fn rail_window_keeps_active_visible_and_pins_tail_at_bottom() {
    let mut model = TimelineModel::new();
    for turn in 1..=30u64 {
        model.apply(&ev(turn as u32 * 4, kind::TURN, json!({ "turn": turn })));
        model.apply(&ev(
            turn as u32 * 4 + 1,
            kind::USER_MESSAGE,
            json!({ "content": format!("q{turn}") }),
        ));
        model.apply(&ev(
            turn as u32 * 4 + 2,
            kind::TURN,
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
        ));
    }
    enable_rail(&mut model);
    let view = model.fullscreen_mut().viewport(80, 12);
    let rail = view.rail.as_ref().expect("rail");
    assert_eq!(rail.ticks.len(), 10, "height 12 => 10 tick rows");
    assert_eq!(rail.ticks.last(), Some(&30), "tail pinned at bottom");
    let active = rail.active.expect("viewport-top turn");
    assert!(rail.ticks.contains(&active), "active tick is in the window");
    assert_eq!(rail.up_target, active.checked_sub(1));
    assert_eq!(rail.down_target, Some(active + 1));
}

#[test]
fn rail_click_uses_full_two_columns_and_empty_cell_is_consumed() {
    let mut model = multi_turn_model();
    enable_rail(&mut model);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 10)));
    let view = model.fullscreen_mut().viewport(80, 10);
    let rail = view.rail.as_ref().expect("rail");
    let tick_idx = rail.ticks.iter().position(|turn| *turn == 2).unwrap();
    let y = rail.ticks_y + tick_idx as u16;
    let before = model.fullscreen().selected_id();
    let blank = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rail.x,
        row: rail.height.saturating_sub(1),
        modifiers: KeyModifiers::NONE,
    };
    assert!(
        model.fullscreen_mut().handle_mouse(blank),
        "rail cell consumed"
    );
    assert_eq!(
        model.fullscreen().selected_id(),
        before,
        "blank does not select"
    );

    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rail.x + 1,
        row: y,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.fullscreen_mut().handle_mouse(click));
    let _ = model.fullscreen_mut().viewport(80, 10);
    let after = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(after.rail.as_ref().and_then(|r| r.active), Some(2));
}

#[test]
fn rail_hover_previews_and_clears_on_leave() {
    let mut model = multi_turn_model();
    enable_rail(&mut model);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 10)));
    let view = model.fullscreen_mut().viewport(80, 10);
    let rail = view.rail.as_ref().expect("rail");
    let tick_idx = rail.ticks.iter().position(|turn| *turn == 2).unwrap();
    let moved = MouseEvent {
        kind: MouseEventKind::Moved,
        column: rail.x,
        row: rail.ticks_y + tick_idx as u16,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.fullscreen_mut().handle_mouse(moved));
    assert_eq!(
        model.fullscreen().rail_hover(),
        Some(dsh_build_tui::fullscreen::TimelineRailHit::Tick(2))
    );
    assert_eq!(model.fullscreen().hover_preview(), Some("第 2 个问题"));
    model.fullscreen_mut().open_viewer();
    assert_eq!(model.fullscreen().rail_hover(), None, "modal clears hover");
    model.fullscreen_mut().close_viewer();

    let leave = MouseEvent {
        kind: MouseEventKind::Moved,
        column: 5,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    assert!(!model.fullscreen_mut().handle_mouse(leave));
    assert_eq!(model.fullscreen().rail_hover(), None);
    assert_eq!(model.fullscreen().hover_preview(), None);
    let _ = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(model.fullscreen().rail_hover(), None);
}


/// 空闲模型：multi_turn_model + 回合 4 完成（agent idle，走提示条空闲分支）。
fn idle_model() -> TimelineModel {
    let mut model = multi_turn_model();
    model.apply(&ev(
        20,
        kind::TURN,
        json!({ "turn": 4, "reason": { "kind": "completed" } }),
    ));
    model
}


#[test]
fn live_tasks_render_the_persistent_running_row_and_cheatsheet_keeps_the_worksurface_group() {
    let mut model = idle_model();
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": 1, "initial": false,
            "jobs": [{ "id": "job-1", "kind": "bash", "label": "sleep", "status": "running", "origin": "tool", "owner": "parent", "scope": "current" }],
            "subagents": [], "team": {"available":true,"enabled":true,"saving":false,"tasks":[]},
        }),
    ));
    // 存活后台任务 → 独立常驻 ◎ 行（提示条前缀
    // 版已上移，提示条不再重复同一信息）。
    let work_line = model
        .work_running_line(100)
        .expect("live background job renders the persistent running row");
    let text: String = work_line.spans.iter().map(|s| s.content.as_ref()).collect();
    assert!(
        text.starts_with("◎ "),
        "persistent row leads with ◎: {text}"
    );
    assert!(
        text.contains("命令运行中") && text.contains("/team"),
        "{text}"
    );
    assert!(model.shortcuts_line(true).is_none());
    // live 清零 → 常驻行还原（消失）。
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": 2, "initial": false,
            "jobs": [], "subagents": [], "team": {"available":true,"enabled":true,"saving":false,"tasks":[]}, "team": {"available":true,"enabled":true,"saving":false,"tasks":[]},
        }),
    ));
    assert!(
        model.work_running_line(100).is_none(),
        "live 0 → row reverts"
    );

    // 速查表「工作面」组 + Timeline 组的回合导航键位。
    // 组名现为 i18n 键（渲染期解析），表内断言键常量。
    let worksurface = ShortcutRegistry::new(ShortcutContext::default())
        .groups()
        .into_iter()
        .find(|(group, _)| *group == dsh_build_tui::i18n::k::SC_GROUP_WORK)
        .expect("work surfaces group");
    let keys: Vec<&str> = worksurface.1.iter().map(|(k, _, _)| *k).collect();
    assert!(keys.contains(&"Ctrl+T"));
    assert!(keys.contains(&"/team"));
    assert!(!keys.contains(&"Ctrl+G"));
    // Stage 4: the Ctrl+; / Ctrl+4 queue chords are retired; `/queue` is the
    // one named entry in the cheat sheet.
    assert!(
        keys.contains(&"/queue"),
        "queue entry names /queue: {keys:?}"
    );
    assert!(
        !keys.contains(&"Ctrl+;"),
        "no retired queue chord: {keys:?}"
    );
    let timeline = ShortcutRegistry::new(ShortcutContext::default())
        .groups()
        .into_iter()
        .find(|(group, _)| *group == dsh_build_tui::i18n::k::SC_GROUP_TIMELINE)
        .expect("Timeline group");
    let tl_keys: Vec<&str> = timeline.1.iter().map(|(k, _, _)| *k).collect();
    assert!(tl_keys.contains(&"⇧H / ⇧L"), "turn jump named");
    assert!(tl_keys.contains(&"/timeline"), "/timeline named");
}


#[test]
fn session_reset_clears_turn_navigation_state() {
    let mut model = multi_turn_model();
    model.apply(&control(kind::JUMP_PICKER, json!({ "target": 2 })));
    assert!(model.jump_picker_open());
    model.reset_session_projection();
    assert!(!model.jump_picker_open(), "picker cleared on session reset");
    assert_eq!(
        model.fullscreen().turn_count(),
        0,
        "turn anchors reset with the session projection"
    );
    assert!(model.fullscreen().jump_turn_rows().is_empty());
}


/// GB2 夹具同款的短会话：6 完成回合、CJK 长回答、时间戳 + usage 元数据 +
/// todo/write —— 总内容行不足两屏（120x40 视口）。这是 前向跳冻结的
/// 触发几何（落点锚在底部钳制区之内）。
fn big_short_session_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    let mut seq = 1u32;
    for turn in 1..=6u64 {
        let base = (turn * 10000) as f64;
        let mut start = ev(seq, kind::TURN, json!({ "turn": turn }));
        start.time = Some(base);
        model.apply(&start);
        seq += 1;
        let mut user = ev(
            seq,
            kind::USER_MESSAGE,
            json!({ "content": format!("第 {turn} 个问题锚：回合内容填充行，用于撑起视口高度") }),
        );
        user.time = Some(base + 10.0);
        model.apply(&user);
        seq += 1;
        let mut assistant = ev(
            seq,
            kind::ASSISTANT_MESSAGE,
            json!({ "turn": turn, "step": 1,
                "message": { "id": format!("m{turn}"), "role": "assistant",
                    "content": [{ "type": "text", "text": format!("第 {turn} 回答锚：{}", "甲乙丙丁戊己庚辛壬癸".repeat(6)) }] },
                "usage": { "inputTokens": 1200, "outputTokens": 345, "totalTokens": 1545 } }),
        );
        assistant.time = Some(base + 3800.0);
        model.apply(&assistant);
        seq += 1;
        let mut end = ev(
            seq,
            kind::TURN,
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
        );
        end.time = Some(base + 4200.0);
        model.apply(&end);
        seq += 1;
        if turn == 2 || turn == 4 {
            let mut todo = ev(
                seq,
                kind::TODO_WRITE,
                json!({ "todos": [
                    { "content": "轮次导航验证", "status": "completed" },
                    { "content": "队列交互验证", "status": "in_progress" },
                ] }),
            );
            todo.time = Some(base + 4300.0);
            model.apply(&todo);
            seq += 1;
        }
    }
    model
}

/// 短会话几何（总内容行不足两屏 —— GB2 夹具同款）：前向回合跳的落点锚在
/// 旧底部钳制 `total - height` 之内到不了视口顶，页头冻在上一回合、
/// PageDown 无行程。修复：anchor 分支跳过底部钳制（尾部空白 pad）。
#[test]
fn d4_forward_hop_lands_head_at_top_and_pagedown_still_moves() {
    let mut model = big_short_session_model();
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    model.fullscreen_mut().toggle_focus();
    let _ = model.fullscreen_mut().viewport(118, 34); // resume 首帧（follow）

    // ⇧H×6 落回合 1，再 ⇧L×2 到回合 3。
    for _ in 0..6 {
        handle_key(
            &shift_key(KeyCode::Char('H')),
            &shared,
            &mut textarea,
            &mut model,
        );
        let _ = model.fullscreen_mut().viewport(118, 34);
    }
    handle_key(
        &shift_key(KeyCode::Char('L')),
        &shared,
        &mut textarea,
        &mut model,
    );
    let _ = model.fullscreen_mut().viewport(118, 34);
    handle_key(
        &shift_key(KeyCode::Char('L')),
        &shared,
        &mut textarea,
        &mut model,
    );
    let _ = model.fullscreen_mut().viewport(118, 34); // 单帧收敛（PTY 同款）
    let viewport = model.fullscreen_mut().viewport(118, 34);
    let top = viewport
        .rows
        .iter()
        .find(|line| !line.to_string().trim().is_empty())
        .map(|l| l.to_string())
        .unwrap_or_default();
    assert!(
        top.contains("第 3 个问题锚"),
        "D4: forward hop lands turn-3 content at viewport top: {top}"
    );
    assert_eq!(model.fullscreen().active_turn_number(), Some(3));

    // PageDown 在钳制边界仍有行程（离开 overscroll pad / 继续向下翻页）。
    let before = model.fullscreen_mut().viewport(118, 34).scrollbar.top;
    handle_key(&key(KeyCode::PageDown), &shared, &mut textarea, &mut model);
    let _ = model.fullscreen_mut().viewport(118, 34);
    let after = model.fullscreen_mut().viewport(118, 34).scrollbar.top;
    assert_ne!(before, after, "D4: PageDown keeps travelling after the hop");
}

/// 全链：裸 `/jump`（菜单 submitBare 提交）→ 输入态浮层 → 数字解析 →
/// Enter 本地跳转（零 TuiAction）→ 视口/页头落目标回合。
#[test]
fn d5_bare_jump_chain_menu_submit_opens_list_and_enters_locally() {
    let mut model = big_short_session_model();
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let _ = model.fullscreen_mut().viewport(118, 34);

    model.apply(&control(
        kind::COMMANDS,
        json!({ "version": 1, "commands": [
            { "name": "jump", "description": "打开回合跳转列表", "submitBare": true },
        ] }),
    ));
    for ch in "/jump".chars() {
        handle_key(&key(KeyCode::Char(ch)), &shared, &mut textarea, &mut model);
    }
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "menu Enter emits exactly command-submit");
    assert_eq!(actions[0].r#type, "command-submit");
    assert_eq!(actions[0].line.as_deref(), Some("/jump"));

    model.apply(&control(kind::JUMP_PICKER, json!({})));
    let picker = model.jump_picker().expect("bare picker opens");
    assert_eq!(picker.rows.len(), 6, "rows cover all turns");
    let start = picker.rows[picker.cursor].turn;
    handle_jump_picker_key(&key(KeyCode::Down), &mut model);
    let expected = (start + 1).min(6);
    assert_eq!(
        model.jump_picker().map(|p| p.rows[p.cursor].turn),
        Some(expected),
        "Down previews the next turn"
    );
    handle_jump_picker_key(&key(KeyCode::Enter), &mut model);
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "D5: Enter is a local jump — zero TuiAction"
    );
    let _ = model.fullscreen_mut().viewport(118, 34);
    let viewport = model.fullscreen_mut().viewport(118, 34);
    let top = viewport
        .rows
        .iter()
        .find(|line| !line.to_string().trim().is_empty())
        .map(|l| l.to_string())
        .unwrap_or_default();
    assert!(
        top.contains(&format!("第 {expected} 个问题锚")),
        "D5: Enter lands turn {expected} content at top: {top}"
    );
    assert_eq!(model.fullscreen().active_turn_number(), Some(expected));
}

#[test]
fn jump_picker_ignores_legacy_target_payload() {
    use dsh_build_tui::fullscreen::TurnOutcome;
    use dsh_build_tui::jump_picker::{JumpKey, JumpPicker, JumpRow};
    let rows = vec![JumpRow {
        turn: 1,
        label: "one".into(),
        outcome: TurnOutcome::Success,
    }];
    let mut picker = JumpPicker::open(rows, None);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(picker.cursor, 0);
    assert_eq!(picker.handle_key(&enter), JumpKey::Confirm(1));
    assert!(!format!("{picker:?}").contains("input"));
}

#[test]
fn jump_command_result_text_remains_host_owned() {
    let mut model = multi_turn_model();
    model.apply(&control(kind::JUMP_PICKER, json!({})));
    assert!(model.jump_picker_open());
    model.apply(&control(
        "command_result",
        json!({ "text": "受限", "outcome": "warning" }),
    ));
    let line = model.command_hint_line().expect("warning passes through");
    assert!(line.to_string().contains("受限"), "{line:?}");
    model.apply(&control(
        "command_result",
        json!({ "text": "已切换到 Fullscreen", "outcome": "success" }),
    ));
    let line = model
        .command_hint_line()
        .expect("unrelated success remains visible");
    assert!(line.to_string().contains("已切换到 Fullscreen"), "{line:?}");
}

#[test]
fn rail_chevrons_jump_prev_next_and_clear_preview() {
    let mut model = multi_turn_model();
    enable_rail(&mut model);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 10)));
    assert!(model.fullscreen_mut().jump_to_turn_number(2));
    let view = model.fullscreen_mut().viewport(80, 10);
    let rail = view.rail.clone().expect("rail");
    assert_eq!(rail.active, Some(2));
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rail.x + 1,
        row: rail.down_y,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.fullscreen_mut().handle_mouse(down));
    let _ = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(model.fullscreen().active_turn_number(), Some(3));

    let view = model.fullscreen_mut().viewport(80, 10);
    let rail = view.rail.clone().expect("rail");
    let up = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rail.x,
        row: rail.up_y,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.fullscreen_mut().handle_mouse(up));
    let _ = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(model.fullscreen().active_turn_number(), Some(2));

    // Disabled chevron at the first turn is consumed but never jumps.
    assert!(model.fullscreen_mut().jump_to_turn_number(1));
    let view = model.fullscreen_mut().viewport(80, 10);
    let rail = view.rail.clone().expect("rail");
    assert!(rail.up_target.is_none(), "first turn has no up target");
    let up_disabled = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rail.x + 1,
        row: rail.up_y,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.fullscreen_mut().handle_mouse(up_disabled));
    let _ = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(model.fullscreen().active_turn_number(), Some(1));
}

/// rework FT02: not just the Viewer/jump arms — EVERY selection modal opens
/// through the same invariant and drops rail hover, so closing it cannot
/// resurrect a stale preview card without a new mouse move.
#[test]
fn picker_modals_clear_rail_hover_and_closing_never_resurrects_it() {
    let mut model = multi_turn_model();
    enable_rail(&mut model);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 10)));
    let hover_turn_two = |model: &mut TimelineModel| {
        let view = model.fullscreen_mut().viewport(80, 10);
        let rail = view.rail.as_ref().expect("rail");
        let tick_idx = rail.ticks.iter().position(|turn| *turn == 2).unwrap();
        let moved = MouseEvent {
            kind: MouseEventKind::Moved,
            column: rail.x,
            row: rail.ticks_y + tick_idx as u16,
            modifiers: KeyModifiers::NONE,
        };
        assert!(model.fullscreen_mut().handle_mouse(moved));
        assert_eq!(
            model.fullscreen().rail_hover(),
            Some(dsh_build_tui::fullscreen::TimelineRailHit::Tick(2))
        );
        assert_eq!(model.fullscreen().hover_preview(), Some("第 2 个问题"));
    };

    // Family 1: /display config picker (previously did not clear hover).
    hover_turn_two(&mut model);
    model.apply(&control(
        kind::DISPLAY_PICKER,
        json!({
            "catalog": { "groups": [{
                "id": "core", "label": "核心",
                "items": [
                    { "id": "user", "label": "用户", "locked": true },
                    { "id": "tools", "label": "工具" },
                ],
            }]},
            "current": { "preset": "default", "items": { "user": true, "tools": true } },
            "scopes": ["user"],
        }),
    ));
    assert!(model.config_picker_open());
    assert_eq!(
        model.fullscreen().rail_hover(),
        None,
        "display picker clears hover"
    );
    assert_eq!(model.fullscreen().hover_preview(), None);
    handle_config_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.config_picker_open());
    let _ = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(
        model.fullscreen().rail_hover(),
        None,
        "closing /display cannot resurrect the stale card"
    );

    // Family 2: /settings overlay (a different picker family/owner).
    hover_turn_two(&mut model);
    model.apply(&control(
        kind::SETTINGS_PICKER,
        json!({
            "fields": [
                { "id": "thinkingCollapsed", "label": "思考折叠", "kind": "bool", "value": true },
            ],
            "scopes": ["user"],
        }),
    ));
    assert!(model.settings_picker_open());
    assert_eq!(
        model.fullscreen().rail_hover(),
        None,
        "settings picker clears hover"
    );
    handle_settings_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.settings_picker_open());
    let _ = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(
        model.fullscreen().rail_hover(),
        None,
        "closing /settings cannot resurrect the stale card"
    );
    assert_eq!(model.fullscreen().hover_preview(), None);

    // Viewer family: the detached read-only Viewer is also an opaque modal.
    hover_turn_two(&mut model);
    model.fullscreen_mut().open_text_viewer("详情", "正文");
    assert_eq!(model.fullscreen().rail_hover(), None, "Viewer clears hover");
    model.fullscreen_mut().close_viewer();
    let _ = model.fullscreen_mut().viewport(80, 10);
    assert_eq!(
        model.fullscreen().rail_hover(),
        None,
        "closing the Viewer cannot resurrect the stale card"
    );
}

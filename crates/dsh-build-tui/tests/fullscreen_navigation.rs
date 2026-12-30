//! Phase 2 acceptance: focus/navigation, fold, viewer, mouse and
//! blocking/completion precedence.

#[path = "support/reading.rs"]
mod reading;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, FullscreenNodeKind};
use dsh_build_tui::tui::{TimelineModel, handle_key, handle_paste, handle_question_key};
use ratatui::layout::Rect;
use reading::Gesture;
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn history() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "question" })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "answer", "thinking": "reason\nmore" }),
    ));
    model.apply(&ev(
        3,
        "tool_call",
        json!({ "name": "read", "callId": "c1", "view": { "card": "read", "title": "read file" } }),
    ));
    model.apply(&ev(4, "tool_result", json!({ "callId": "c1", "view": { "card": "read", "title": "read file", "output": "one\ntwo\nthree" } })));
    model
}

#[test]
fn tab_focus_and_navigation_keys_do_not_edit_composer() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("draft");
    let mut model = history();
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    let at_end = model.fullscreen().selected_id();
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_ne!(model.fullscreen().selected_id(), at_end);
    handle_key(&key(KeyCode::PageUp), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::PageDown), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "draft",
        "timeline keys never edit hidden draft"
    );
    handle_key(&key(KeyCode::End), &shared, &mut textarea, &mut model);
    assert!(model.fullscreen().follow());
    handle_key(&key(KeyCode::Char('G')), &shared, &mut textarea, &mut model);
    assert!(model.fullscreen().follow());
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
}

#[test]
fn paste_and_modified_enter_only_mutate_the_active_composer() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = history();
    model.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "commands": [{ "name": "minimal", "description": "switch" }] }),
        )
        .with_control(true),
    );

    handle_paste("/mi", &mut textarea, &mut model);
    assert_eq!(textarea.text(), "/mi");
    assert!(model.menu_open(), "Composer paste refreshes completion");
    handle_paste("-hidden", &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "/mi-hidden",
        "paste keeps editing the Composer while completion is open"
    );
    assert!(
        model.menu_open(),
        "paste refreshes the open completion menu"
    );
    // This fixture is running. Move focus into the open menu before dismissing it.
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);

    textarea.set_text("composer draft");
    handle_key(
        &KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "");
    assert_eq!(
        shared.sink.lock().unwrap().drain()[0].text.as_deref(),
        Some("composer draft")
    );

    textarea.set_text("hidden draft");
    textarea.set_cursor(textarea.text().chars().count());
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    // 规则④（取代本段旧断言「Timeline 粘贴丢弃」）：Timeline 焦点
    // 粘贴放行——回流 Composer，内容完整入草稿。
    handle_paste(" pasted", &mut textarea, &mut model);
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "paste reflows the focus to the composer"
    );
    assert_eq!(textarea.text(), "hidden draft pasted");

    // 回 Timeline 后打开 Viewer：Viewer 之上的粘贴/修改 Enter 仍不触草稿、
    // 不提交（Viewer Esc 永不取消的同一只读合同）。
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(model.fullscreen().viewer().is_some());
    handle_paste(" viewer", &mut textarea, &mut model);
    handle_key(
        &KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "hidden draft pasted");
    assert!(shared.sink.lock().unwrap().drain().is_empty());

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    model.apply(
        &ev(
            u32::MAX,
            "question",
            json!({ "revision":1,"phase":"blocking","requestId": "paste-q", "questions": [{ "id": "x", "question": "Continue?" }] }),
        )
        .with_control(true),
    );
    handle_paste(" blocked", &mut textarea, &mut model);
    handle_key(
        &KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "hidden draft pasted");
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn e_ctrl_e_enter_and_escape_drive_fold_and_read_only_viewer() {
    let mut model = history();
    model.fullscreen_mut().toggle_focus();
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().move_selection(-1); // thinking or assistant depending grouping
    while model
        .fullscreen()
        .selected_id()
        .and_then(|id| model.fullscreen().nodes().iter().find(|n| n.id == id))
        .map(|n| n.kind)
        != Some(FullscreenNodeKind::Thinking)
    {
        model.fullscreen_mut().move_selection(-1);
    }
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .find(|n| Some(n.id) == model.fullscreen().selected_id())
            .unwrap()
            .collapsed
    );
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('e'))));
    assert!(
        !model
            .fullscreen()
            .nodes()
            .iter()
            .find(|n| Some(n.id) == model.fullscreen().selected_id())
            .unwrap()
            .collapsed
    );
    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL))
    );
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .filter(|n| n.kind == FullscreenNodeKind::Thinking)
            .all(|n| n.collapsed)
    );
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    assert!(model.fullscreen().viewer().is_some());
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::PageDown)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Esc)));
    assert!(model.fullscreen().viewer().is_none());
}

#[test]
fn arrows_ctrl_e_and_group_enter_follow_the_phase2_fold_contract() {
    let mut model = history();
    model.fullscreen_mut().toggle_focus();
    while model
        .fullscreen()
        .selected_id()
        .and_then(|id| model.fullscreen().nodes().iter().find(|node| node.id == id))
        .map(|node| node.kind)
        != Some(FullscreenNodeKind::Thinking)
    {
        model.fullscreen_mut().move_selection(-1);
    }
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::Thinking)
            .all(|node| !node.collapsed)
    );
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Left)));
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::Thinking)
            .all(|node| node.collapsed)
    );

    let tool_before = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Tool)
        .map(|node| node.collapsed)
        .unwrap();
    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL,))
    );
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::Thinking)
            .all(|node| !node.collapsed),
        "Ctrl+E toggles all Thinking regardless of current node kind"
    );
    assert_eq!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .find(|node| node.kind == FullscreenNodeKind::Tool)
            .map(|node| node.collapsed),
        Some(tool_before),
        "Ctrl+E must not bulk-toggle Tool rows"
    );

    let mut grouped = TimelineModel::new();
    for index in 0..3 {
        let call_id = format!("read-{index}");
        grouped.apply(&ev(
            index * 2 + 1,
            "tool_call",
            json!({ "name": "read", "callId": call_id, "view": { "card": "read", "title": format!("Read {index}") } }),
        ));
        grouped.apply(&ev(
            index * 2 + 2,
            "tool_result",
            json!({ "name": "read", "callId": call_id, "isError": false, "view": { "card": "read", "title": format!("Read {index}"), "path": format!("file-{index}") } }),
        ));
    }
    let member_ids = grouped
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Tool)
        .map(|node| node.id)
        .collect::<Vec<_>>();
    grouped.fullscreen_mut().toggle_focus();
    assert!(grouped.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    assert!(grouped.fullscreen().viewer().is_none());
    assert!(
        grouped
            .fullscreen()
            .nodes()
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::Tool)
            .all(|node| node.collapsed),
        "expanding a group exposes member rows without expanding every Tool body"
    );
    let expanded = grouped.fullscreen_mut().viewport(80, 20);
    for member_id in &member_ids {
        assert!(
            expanded.row_node_ids.contains(&Some(*member_id)),
            "each expanded group member is projected as its own selectable row"
        );
    }
    assert!(grouped.fullscreen_mut().handle_key(&key(KeyCode::Down)));
    assert_eq!(
        grouped.fullscreen().selected_id(),
        member_ids.first().copied()
    );
    assert!(grouped.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    let viewer = grouped
        .fullscreen()
        .viewer()
        .expect("ordinary member opens its own Viewer");
    assert_eq!(viewer.node_id, member_ids[0]);
    assert_eq!(viewer.title, "Read 0");
}

#[test]
fn command_completion_and_blocking_question_precede_fullscreen_navigation() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = history();
    model.fullscreen_mut().toggle_focus();
    model.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "commands": [{ "name": "minimal", "description": "switch" }] }),
        )
        .with_control(true),
    );
    textarea.set_text("/m");
    model.update_command_menu(textarea.text());
    let focus_before = model.fullscreen_focus();
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(
        model.fullscreen_focus(),
        focus_before,
        "completion consumes Tab before focus switching"
    );
    assert_eq!(textarea.text(), "/minimal");

    model.apply(
        &ev(
            u32::MAX,
            "question",
            json!({ "revision":1,"phase":"blocking","requestId": "q", "questions": [{ "id": "x", "question": "Continue?" }] }),
        )
        .with_control(true),
    );
    let selected = model.fullscreen().selected_id();
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(
        model.fullscreen().selected_id(),
        selected,
        "blocking surface owns input before Timeline"
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(model.has_pending_questions());
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    handle_key(&key(KeyCode::Char('y')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "/minimal");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    handle_key(
        &KeyEvent::new_with_kind(
            KeyCode::Enter,
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Release,
        ),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        shared
            .sink
            .lock()
            .unwrap()
            .drain()
            .iter()
            .any(|action| action.r#type == "question-answer")
    );
}

#[test]
fn fullscreen_blocking_surface_shows_the_current_multi_item_question() {
    let mut model = history();
    model.apply(
        &ev(
            u32::MAX,
            "question",
            json!({
                "revision":1,"phase":"blocking","requestId": "multi",
                "questions": [
                    { "id": "first", "question": "First?", "options": [{ "label": "yes" }] },
                    { "id": "second", "header": "Current", "question": "Second?", "detail": "important detail", "options": [{ "label": "continue", "description": "safe path" }] }
                ]
            }),
        )
        .with_control(true),
    );
    let actions = handle_question_key(&key(KeyCode::Char('1')), &mut model);
    assert!(actions.is_empty(), "the request still has a second item");
    let visible = model
        .blocking_lines()
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(visible.contains("Second?") && visible.contains("continue"));
    assert!(
        !visible.contains("First?"),
        "answered prefix displaced current item: {visible}"
    );
}

#[test]
fn mouse_wheel_exits_follow_and_click_selects_visible_node() {
    let mut model = history();
    for seq in 10..40 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("history row {seq}") }),
        ));
    }
    let view = model.fullscreen_mut().viewport(60, 10);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 60, 10)));
    assert!(view.row_node_ids.iter().any(Option::is_some));
    assert!(model.fullscreen_mut().handle_mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 2,
        row: 3,
        modifiers: KeyModifiers::NONE
    }));
    assert!(!model.fullscreen().follow());
    let scrolled = model.fullscreen_mut().viewport(60, 10);
    assert!(scrolled.scrollbar.top < view.scrollbar.top);
    assert_ne!(scrolled.row_node_ids, view.row_node_ids);
    let clickable = scrolled
        .row_node_ids
        .iter()
        .position(Option::is_some)
        .unwrap() as u16;
    assert!(Gesture::default().click(
        model.fullscreen_mut(),
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 2,
            row: clickable,
            modifiers: KeyModifiers::NONE
        }
    ));
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Timeline);

    let mut disclosure = history();
    let view = disclosure.fullscreen_mut().viewport(60, 10);
    disclosure
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 60, 10)));
    let (row, tool_id) = view
        .row_node_ids
        .iter()
        .enumerate()
        .filter_map(|(row, id)| id.map(|id| (row, id)))
        .find(|(_, id)| {
            disclosure
                .fullscreen()
                .nodes()
                .iter()
                .any(|node| node.id == *id && node.kind == FullscreenNodeKind::Tool)
        })
        .expect("visible Tool disclosure");
    let before = disclosure
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == tool_id)
        .unwrap()
        .collapsed;
    assert!(Gesture::default().click(
        disclosure.fullscreen_mut(),
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 0,
            row: row as u16,
            modifiers: KeyModifiers::NONE,
        }
    ));
    assert_eq!(
        disclosure
            .fullscreen()
            .nodes()
            .iter()
            .find(|node| node.id == tool_id)
            .map(|node| node.collapsed),
        Some(!before),
        "clicking the disclosure toggles the fold"
    );
}

#[test]
fn mouse_respects_blocking_viewer_completion_and_rendered_timeline_rect() {
    let scroll_up = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 2,
        row: 4,
        modifiers: KeyModifiers::NONE,
    };

    let mut blocked = history();
    blocked.fullscreen_mut().viewport(60, 10);
    blocked
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 3, 60, 10)));
    let selected = blocked.fullscreen().selected_id();
    blocked.apply(
        &ev(
            u32::MAX,
            "question",
            json!({ "revision":1,"phase":"blocking","requestId": "q", "questions": [{ "id": "x", "question": "Continue?" }] }),
        )
        .with_control(true),
    );
    assert!(blocked.handle_fullscreen_mouse(scroll_up));
    assert_eq!(blocked.fullscreen().selected_id(), selected);
    assert!(
        blocked.fullscreen().follow(),
        "blocking mouse cannot scroll Timeline"
    );

    let mut approval = history();
    approval.fullscreen_mut().viewport(60, 10);
    approval
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 3, 60, 10)));
    approval.apply(&ev(
        20,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-approval" }),
    ).with_control(true));
    assert!(approval.handle_fullscreen_mouse(scroll_up));
    assert!(approval.fullscreen().follow());

    let mut completion = history();
    completion.fullscreen_mut().viewport(60, 10);
    completion
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 3, 60, 10)));
    completion.apply(
        &ev(
            u32::MAX,
            "commands",
            json!({ "commands": [{ "name": "minimal", "description": "switch" }] }),
        )
        .with_control(true),
    );
    completion.update_command_menu("/m");
    assert!(completion.handle_fullscreen_mouse(scroll_up));
    assert!(completion.fullscreen().follow());

    let mut viewer = history();
    viewer.fullscreen_mut().viewport(60, 10);
    viewer
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 3, 60, 10)));
    viewer.fullscreen_mut().open_viewer();
    let selected = viewer.fullscreen().selected_id();
    assert!(viewer.handle_fullscreen_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        ..scroll_up
    }));
    assert_eq!(viewer.fullscreen().selected_id(), selected);
    assert_eq!(
        viewer.fullscreen().viewer().map(|item| item.scroll()),
        Some(3)
    );

    let mut geometry = history();
    geometry.fullscreen_mut().viewport(60, 10);
    geometry
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 3, 60, 10)));
    let selected = geometry.fullscreen().selected_id();
    assert!(!geometry.fullscreen_mut().handle_mouse(MouseEvent {
        row: 2,
        ..scroll_up
    }));
    assert_eq!(geometry.fullscreen().selected_id(), selected);
}

#[test]
fn shifted_uppercase_g_reaches_end_in_timeline_and_viewer() {
    // crossterm's default/legacy parse path reports an uppercase key together
    // with `SHIFT`, so a `Char('G')` arm guarded by `modifiers.is_empty()`
    // would be a dead key on a real terminal. Cover both G handlers.
    let shift_g = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);

    // Timeline: Shift+G returns to the end and re-enters follow.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = history();
    model.fullscreen_mut().toggle_focus();
    model.fullscreen_mut().move_selection(-2);
    assert!(!model.fullscreen().follow());
    handle_key(&shift_g, &shared, &mut textarea, &mut model);
    assert!(
        model.fullscreen().follow(),
        "Shift+G must jump to the end in Timeline"
    );

    // Viewer: Shift+G clamps the persistent scroll to the tail.
    let mut viewer = TimelineModel::new();
    let body = (0..40)
        .map(|i| format!("row-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    viewer.apply(&ev(1, "assistant_message", json!({ "content": body })));
    viewer.fullscreen_mut().toggle_focus();
    viewer.fullscreen_mut().jump_end();
    viewer.fullscreen_mut().open_viewer();
    assert!(viewer.fullscreen_mut().handle_key(&shift_g));
    let rows = viewer.fullscreen_mut().viewer_lines(40, 6);
    let tail = viewer.fullscreen().viewer().expect("viewer").scroll();
    assert!(tail > 0, "Shift+G must scroll the Viewer toward its tail");
    assert!(
        rows.iter().any(|row| row.to_string().contains("row-39")),
        "the tail window must be reachable"
    );
}

#[test]
fn selected_row_has_a_distinct_background_and_unselected_rows_do_not() {
    // UX-optimization regression: the selected Timeline row must carry the
    // SELECTION_BG fill so ↑/↓ movement is clearly visible on dark
    // terminals; non-selected rows must stay transparent. The highlight only
    // applies while the Timeline owns focus. Asserted on the rendered Line
    // styles (deterministic; PTY captures cannot carry 24-bit colors through
    // this tmux environment).
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "q1" })));
    model.apply(&ev(2, "assistant_message", json!({ "content": "a1" })));
    model.fullscreen_mut().toggle_focus(); // Composer -> Timeline
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let selected = model.fullscreen().selected_id();
    assert!(selected.is_some(), "a selection exists");
    let selected = selected.unwrap();
    let mut selected_rows = 0usize;
    for (row, line) in viewport.rows.iter().enumerate() {
        let text = line.to_string();
        if text.trim().is_empty() {
            continue;
        }
        let bg = line.style.bg;
        let on_selected = viewport.row_node_ids.get(row) == Some(&Some(selected));
        if on_selected {
            selected_rows += 1;
            assert_eq!(
                bg,
                Some(dsh_build_tui::theme::selection_row_bg()),
                "selected row {row} must carry SELECTION_BG: {text}"
            );
        } else {
            assert_eq!(bg, None, "unselected row {row} has a background: {text}");
        }
    }
    assert!(
        selected_rows >= 1,
        "at least one selected row is highlighted"
    );
}

#[test]
fn timeline_focus_paints_a_selection_bar_in_the_left_gutter() {
    // （20261101T071556）：时间线焦点不能只靠 24-bit 底色 —— 真实
    // 终端里该填充可能被整档丢弃（NO_COLOR/无色深），选中行必须有与颜色
    // 无关的可见提示。Grok `glyphs::selection_bar` 放独占一列的行首槽，
    // 不进正文复制、不碰右侧回合/滚动导航槽。
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "q1" })));
    model.apply(&ev(2, "assistant_message", json!({ "content": "a1" })));
    // Composer 焦点：选中保留但不画提示（既有合同）。
    let viewport = model.fullscreen_mut().viewport(80, 20);
    assert!(
        viewport
            .rows
            .iter()
            .all(|line| !line.to_string().starts_with(['▎', '▍'])),
        "Composer focus paints no selection bar"
    );
    model.fullscreen_mut().toggle_focus();
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let selected = model.fullscreen().selected_id().expect("a selection");
    let mut marked = 0usize;
    for (row, line) in viewport.rows.iter().enumerate() {
        let text = line.to_string();
        if text.trim().is_empty() {
            continue;
        }
        let on_selected = viewport.row_node_ids.get(row) == Some(&Some(selected));
        let is_user = viewport
            .row_node_ids
            .get(row)
            .copied()
            .flatten()
            .and_then(|id| model.fullscreen().nodes().iter().find(|n| n.id == id))
            .is_some_and(|node| node.kind == FullscreenNodeKind::User);
        if on_selected {
            assert!(
                text.starts_with(['▎', '▍']),
                "selected row {row} carries the selection bar: {text}"
            );
            marked += 1;
        } else {
            assert!(
                !text.starts_with(['▎', '▍']),
                "unselected row {row} has no bar: {text}"
            );
        }
        let after_gutter = text
            .strip_prefix(['▎', '▍'])
            .or_else(|| text.strip_prefix(' '))
            .unwrap_or(&text);
        let body_part = if is_user {
            after_gutter
                .strip_prefix("▎ ")
                .or_else(|| after_gutter.strip_prefix("▍ "))
                .unwrap_or(after_gutter)
        } else {
            after_gutter
        };
        assert!(
            !body_part.contains(['▎', '▍']),
            "the bar lives in the left gutter (and user accent edge), never inside the body: {text}"
        );
    }
    assert!(marked >= 1, "at least one selected row is marked");
    // 复制走源文本，不能混入吸附/装饰 glyph。
    if let Some(copied) = model.fullscreen().copy_text() {
        assert!(
            !copied.contains(['▎', '▍']),
            "copy text never carries the gutter"
        );
    }
}

#[test]
fn composer_focus_does_not_highlight_the_timeline_selection() {
    // feedback: in Composer mode the Timeline selection is
    // kept but must not be drawn as a blue highlight (it reads as a stray
    // selection the user is not navigating). Switching back to Timeline
    // restores the highlight.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "q1" })));
    model.apply(&ev(2, "assistant_message", json!({ "content": "a1" })));
    // Default focus is Composer: no highlighted rows.
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let highlighted = viewport
        .rows
        .iter()
        .filter(|line| line.style.bg == Some(dsh_build_tui::theme::selection_row_bg()))
        .count();
    assert_eq!(
        highlighted, 0,
        "Composer focus must not highlight the timeline"
    );

    // Back to Timeline: the selection is highlighted again.
    model.fullscreen_mut().toggle_focus();
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let highlighted = viewport
        .rows
        .iter()
        .filter(|line| line.style.bg == Some(dsh_build_tui::theme::selection_row_bg()))
        .count();
    assert!(
        highlighted >= 1,
        "Timeline focus must highlight the selection"
    );
}
